use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use voxflow_types::{AppContextProfile, VoxError, VoxResult};

use crate::corpus::{load_corpus_manifest, save_corpus_manifest, EvalClipManifestEntry};
use crate::crypto_util::{
    ensure_dir_with_mode, next_temp_suffix, read_eval_audio_16k_mono,
    resolve_default_eval_set_dir, sha256_file, sha256_hex, unix_now_ms, write_bytes_atomic,
    write_lossless_16k_flac_or_wav,
};

/// Pipeline-attributed bad-case error taxonomy tags for structured user feedback triage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackErrorTag {
    VadCutoff,
    MicNoiseGain,
    Hallucination,
    Homophone,
    TechTerm,
    ZhEnCodeSwitch,
    AccentWhisper,
    SelfCorrectionMissed,
    PolishOverEdit,
    PunctuationItn,
    WrongToneProfile,
}

fn default_true() -> bool {
    true
}

/// Request payload for saving a non-secure dictation utterance into `<eval_set_dir>/user_cases/<case_id>/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveEvalCaseRequest {
    #[serde(default)]
    pub eval_set_dir: Option<PathBuf>,
    #[serde(default)]
    pub case_id: Option<String>,
    pub is_secure_field: bool,
    #[serde(default = "default_true")]
    pub include_app_context: bool,
    #[serde(default)]
    pub dsp_pcm_16k: Vec<f32>,
    #[serde(default)]
    pub dsp_audio_path: Option<PathBuf>,
    #[serde(default)]
    pub raw_mic_pcm_16k: Option<Vec<f32>>,
    #[serde(default)]
    pub raw_mic_audio_path: Option<PathBuf>,
    pub raw_transcript: String,
    pub polished_output: String,
    pub expected_exact: String,
    #[serde(default)]
    pub error_tags: Vec<FeedbackErrorTag>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub context_profile: AppContextProfile,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub window_title: String,
    #[serde(default)]
    pub cursor_before: String,
    #[serde(default)]
    pub cursor_after: String,
    #[serde(default)]
    pub selected_text: Option<String>,
    #[serde(default)]
    pub screen_context: Option<String>,
    #[serde(default)]
    pub hotwords: Vec<String>,
    #[serde(default)]
    pub asr_model_id: String,
    #[serde(default)]
    pub slm_model_id: Option<String>,
    #[serde(default)]
    pub asr_latency_ms: Option<f64>,
    #[serde(default)]
    pub polish_latency_ms: Option<f64>,
}

/// Sanitized on-disk `case.json` stored inside `<eval_set_dir>/user_cases/<case_id>/case.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedEvalCaseMetadata {
    pub schema_version: u32,
    pub case_id: String,
    pub created_unix_ms: u64,
    pub is_secure_field: bool,
    pub include_app_context: bool,
    pub dsp_audio_file: String,
    pub dsp_audio_sha256: String,
    pub raw_mic_audio_file: Option<String>,
    pub raw_mic_audio_sha256: Option<String>,
    pub duration_ms: u64,
    pub lang: String,
    pub context_profile: AppContextProfile,
    pub app_name: String,
    pub app_id: String,
    pub window_title: String,
    pub cursor_before: String,
    pub cursor_after: String,
    pub selected_text: Option<String>,
    pub screen_context: Option<String>,
    pub hotwords: Vec<String>,
    pub raw_transcript: String,
    pub polished_output: String,
    pub expected_exact: String,
    pub error_tags: Vec<FeedbackErrorTag>,
    pub notes: String,
    pub asr_model_id: String,
    pub slm_model_id: Option<String>,
    pub asr_latency_ms: Option<f64>,
    pub polish_latency_ms: Option<f64>,
}

/// Receipt returned by [`save_feedback_case`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedEvalCaseReceipt {
    pub case_id: String,
    pub case_dir: PathBuf,
    pub dsp_audio_path: PathBuf,
    pub raw_mic_audio_path: Option<PathBuf>,
    pub case_json_path: PathBuf,
    pub manifest_path: PathBuf,
    pub metadata: SavedEvalCaseMetadata,
}

/// Receipt returned by [`upload_case_to_hf_dataset`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfUploadReceipt {
    pub repo_id: String,
    pub case_id: String,
    pub remote_path: String,
    pub dataset_url: String,
}

fn sanitize_case_id(raw: Option<&str>, created_ms: u64, transcript: &str) -> VoxResult<String> {
    if let Some(explicit) = raw.map(str::trim).filter(|s| !s.is_empty()) {
        if explicit.contains("..") || explicit.contains('/') || explicit.contains('\\') {
            return Err(VoxError::InvalidValue {
                field: "case_id",
                reason: format!("case_id '{explicit}' contains forbidden path separators"),
            });
        }
        let cleaned: String = explicit
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_'))
            .collect();
        if cleaned.is_empty() {
            return Err(VoxError::InvalidValue {
                field: "case_id",
                reason: "case_id must contain ASCII alphanumeric characters".to_owned(),
            });
        }
        return Ok(cleaned);
    }
    let short_hash = &sha256_hex(format!("{created_ms}:{transcript}").as_bytes())[..8];
    Ok(format!("case-{created_ms}-{short_hash}"))
}

/// Scrubs `$HOME` directory prefixes and bearer/API secret tokens from user-facing metadata strings.
pub fn scrub_sensitive_paths_and_tokens(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut scrubbed = input.to_owned();
    if let Some(home) = env::var_os("HOME").filter(|s| !s.is_empty()) {
        let home_str = home.to_string_lossy();
        if home_str.len() > 1 {
            scrubbed = scrubbed.replace(home_str.as_ref(), "~");
        }
    }
    if let Ok(magpie_key) = env::var("VOXFLOW_MAGPIE_KEY") {
        let k = magpie_key.trim();
        if !k.is_empty() {
            scrubbed = scrubbed.replace(k, "[REDACTED_TOKEN]");
        }
    }

    let mut tokens_out = Vec::new();
    let mut redact_next_bearer = false;
    for tok in scrubbed.split_whitespace() {
        if redact_next_bearer {
            tokens_out.push("[REDACTED_TOKEN]".to_owned());
            redact_next_bearer = false;
            continue;
        }
        let trimmed_punct = tok.trim_matches(|c: char| {
            matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}')
        });
        if trimmed_punct.eq_ignore_ascii_case("bearer") {
            tokens_out.push(tok.to_owned());
            redact_next_bearer = true;
            continue;
        }
        if is_secret_token_shape(trimmed_punct) {
            tokens_out.push(tok.replace(trimmed_punct, "[REDACTED_TOKEN]"));
        } else {
            tokens_out.push(tok.to_owned());
        }
    }
    if !input.contains('\n') {
        tokens_out.join(" ")
    } else {
        redact_multiline_tokens(&scrubbed)
    }
}

fn redact_multiline_tokens(text: &str) -> String {
    text.lines()
        .map(scrub_line_tokens)
        .collect::<Vec<_>>()
        .join("\n")
}

fn scrub_line_tokens(line: &str) -> String {
    let mut out = Vec::new();
    let mut redact_next = false;
    for tok in line.split_whitespace() {
        if redact_next {
            out.push("[REDACTED_TOKEN]".to_owned());
            redact_next = false;
            continue;
        }
        let clean = tok.trim_matches(|c: char| {
            matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}')
        });
        if clean.eq_ignore_ascii_case("bearer") {
            out.push(tok.to_owned());
            redact_next = true;
        } else if is_secret_token_shape(clean) {
            out.push(tok.replace(clean, "[REDACTED_TOKEN]"));
        } else {
            out.push(tok.to_owned());
        }
    }
    out.join(" ")
}

fn is_secret_token_shape(candidate: &str) -> bool {
    const SECRET_PREFIXES: &[&str] = &[
        "sk-",
        "hf_",
        "ghp_",
        "gho_",
        "github_pat_",
        "magpie-",
        "xoxb-",
        "xoxp-",
    ];
    SECRET_PREFIXES
        .iter()
        .any(|p| candidate.starts_with(p) && candidate.len() > p.len() + 3)
}

/// Saves a non-secure dictation evaluation case to `<eval_set_dir>/user_cases/<case_id>/` with lossless
/// `16 kHz` `.flac` (or `.wav` fallback), redacted `case.json`, and updated `manifest.jsonl`.
pub fn save_feedback_case(req: &SaveEvalCaseRequest) -> VoxResult<SavedEvalCaseReceipt> {
    if req.is_secure_field {
        return Err(VoxError::InvalidValue {
            field: "is_secure_field",
            reason: "secure/password field utterances are blocked from feedback save and export"
                .to_owned(),
        });
    }

    let dsp_samples = if !req.dsp_pcm_16k.is_empty() {
        req.dsp_pcm_16k.clone()
    } else if let Some(ref p) = req.dsp_audio_path {
        read_eval_audio_16k_mono(p)?
    } else {
        return Err(VoxError::InvalidValue {
            field: "dsp_pcm_16k",
            reason: "either dsp_pcm_16k or dsp_audio_path must contain non-empty 16 kHz audio"
                .to_owned(),
        });
    };
    if dsp_samples.is_empty() {
        return Err(VoxError::InvalidValue {
            field: "dsp_pcm_16k",
            reason: "dsp audio samples must not be empty".to_owned(),
        });
    }

    let raw_samples = if let Some(ref s) = req.raw_mic_pcm_16k {
        (!s.is_empty()).then(|| s.clone())
    } else if let Some(ref p) = req.raw_mic_audio_path {
        Some(read_eval_audio_16k_mono(p)?)
    } else {
        None
    };

    let created_unix_ms = unix_now_ms();
    let case_id = sanitize_case_id(
        req.case_id.as_deref(),
        created_unix_ms,
        &req.expected_exact,
    )?;

    let eval_root = req
        .eval_set_dir
        .clone()
        .unwrap_or_else(resolve_default_eval_set_dir);
    let user_cases_dir = eval_root.join("user_cases");
    let case_dir = user_cases_dir.join(&case_id);
    ensure_dir_with_mode(&case_dir, true)?;

    let dsp_audio_path =
        write_lossless_16k_flac_or_wav(&dsp_samples, &case_dir, "dsp_in_16k", true)?;
    let dsp_audio_file = dsp_audio_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dsp_in_16k.flac")
        .to_owned();
    let (_, dsp_audio_sha256) = sha256_file(&dsp_audio_path)?;

    let (raw_mic_audio_path, raw_mic_audio_file, raw_mic_audio_sha256) =
        if let Some(ref raw_pcm) = raw_samples {
            let p = write_lossless_16k_flac_or_wav(raw_pcm, &case_dir, "raw_mic_16k", true)?;
            let fname = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("raw_mic_16k.flac")
                .to_owned();
            let (_, sha) = sha256_file(&p)?;
            (Some(p), Some(fname), Some(sha))
        } else {
            (None, None, None)
        };

    let duration_ms = ((dsp_samples.len() as u64) * 1_000) / 16_000;
    let lang = if req.lang.trim().is_empty() {
        "zh-CN".to_owned()
    } else {
        req.lang.trim().to_owned()
    };

    let (
        context_profile,
        app_name,
        app_id,
        window_title,
        cursor_before,
        cursor_after,
        selected_text,
        screen_context,
    ) = if req.include_app_context {
        let prof = match &req.context_profile {
            AppContextProfile::SelectedTextCommand { selected_text } => {
                AppContextProfile::SelectedTextCommand {
                    selected_text: scrub_sensitive_paths_and_tokens(selected_text),
                }
            }
            other => other.clone(),
        };
        (
            prof,
            scrub_sensitive_paths_and_tokens(&req.app_name),
            scrub_sensitive_paths_and_tokens(&req.app_id),
            scrub_sensitive_paths_and_tokens(&req.window_title),
            scrub_sensitive_paths_and_tokens(&req.cursor_before),
            scrub_sensitive_paths_and_tokens(&req.cursor_after),
            req.selected_text
                .as_deref()
                .map(scrub_sensitive_paths_and_tokens),
            req.screen_context
                .as_deref()
                .map(scrub_sensitive_paths_and_tokens),
        )
    } else {
        let prof = match &req.context_profile {
            AppContextProfile::SelectedTextCommand { .. } => {
                AppContextProfile::SelectedTextCommand {
                    selected_text: String::new(),
                }
            }
            other => other.clone(),
        };
        (
            prof,
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            None,
            None,
        )
    };

    let metadata = SavedEvalCaseMetadata {
        schema_version: 1,
        case_id: case_id.clone(),
        created_unix_ms,
        is_secure_field: false,
        include_app_context: req.include_app_context,
        dsp_audio_file: dsp_audio_file.clone(),
        dsp_audio_sha256: dsp_audio_sha256.clone(),
        raw_mic_audio_file,
        raw_mic_audio_sha256,
        duration_ms,
        lang: lang.clone(),
        context_profile: context_profile.clone(),
        app_name: app_name.clone(),
        app_id: app_id.clone(),
        window_title,
        cursor_before,
        cursor_after,
        selected_text,
        screen_context,
        hotwords: req
            .hotwords
            .iter()
            .map(|h| scrub_sensitive_paths_and_tokens(h))
            .collect(),
        raw_transcript: scrub_sensitive_paths_and_tokens(&req.raw_transcript),
        polished_output: scrub_sensitive_paths_and_tokens(&req.polished_output),
        expected_exact: scrub_sensitive_paths_and_tokens(&req.expected_exact),
        error_tags: req.error_tags.clone(),
        notes: scrub_sensitive_paths_and_tokens(&req.notes),
        asr_model_id: scrub_sensitive_paths_and_tokens(&req.asr_model_id),
        slm_model_id: req
            .slm_model_id
            .as_deref()
            .map(scrub_sensitive_paths_and_tokens),
        asr_latency_ms: req.asr_latency_ms,
        polish_latency_ms: req.polish_latency_ms,
    };

    let case_json_path = case_dir.join("case.json");
    let mut case_bytes = serde_json::to_vec_pretty(&metadata).map_err(|err| VoxError::InvalidValue {
        field: "case_json",
        reason: err.to_string(),
    })?;
    case_bytes.push(b'\n');
    write_bytes_atomic(&case_json_path, &case_bytes, true)?;

    let mut manifest_entries = load_corpus_manifest(&user_cases_dir).unwrap_or_default();
    manifest_entries.retain(|e| e.clip_id != case_id);
    manifest_entries.push(EvalClipManifestEntry {
        clip_id: case_id.clone(),
        slice: "user_feedback".to_owned(),
        source: "local_user_case".to_owned(),
        license: "private".to_owned(),
        commercial_ok: false,
        audio_relpath: format!("{case_id}/{dsp_audio_file}"),
        audio_sha256: dsp_audio_sha256,
        duration_ms,
        lang,
        context_profile,
        app_name,
        app_id,
        hotwords: metadata.hotwords.clone(),
        raw_verbatim_ref: (!metadata.raw_transcript.is_empty())
            .then(|| metadata.raw_transcript.clone()),
        dictation_polished_ref: metadata.expected_exact.clone(),
        audio_needs_conditioning: false,
    });
    let manifest_path = save_corpus_manifest(&user_cases_dir, &manifest_entries, true)?;

    Ok(SavedEvalCaseReceipt {
        case_id,
        case_dir,
        dsp_audio_path,
        raw_mic_audio_path,
        case_json_path,
        manifest_path,
        metadata,
    })
}

/// Lists all saved user feedback cases in `<eval_set_dir>/user_cases/`.
pub fn list_saved_feedback_cases(eval_set_dir: Option<&Path>) -> VoxResult<Vec<SavedEvalCaseMetadata>> {
    let root = eval_set_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(resolve_default_eval_set_dir);
    let user_cases_dir = root.join("user_cases");
    if !user_cases_dir.is_dir() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(&user_cases_dir).map_err(|err| VoxError::InvalidValue {
        field: "user_cases_dir",
        reason: format!("failed reading '{}': {err}", user_cases_dir.display()),
    })?;
    let mut cases = Vec::new();
    for entry in entries.flatten() {
        let case_json = entry.path().join("case.json");
        if !case_json.is_file() {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&case_json) {
            if let Ok(meta) = serde_json::from_str::<SavedEvalCaseMetadata>(&raw) {
                if !meta.is_secure_field {
                    cases.push(meta);
                }
            }
        }
    }
    cases.sort_by(|a, b| b.created_unix_ms.cmp(&a.created_unix_ms));
    Ok(cases)
}

fn resolve_hf_cli_binary() -> VoxResult<PathBuf> {
    if let Some(override_bin) = env::var_os("VOXFLOW_HF_BIN").filter(|s| !s.is_empty()) {
        let p = PathBuf::from(override_bin);
        if p.is_file() {
            return Ok(p);
        }
        return Err(VoxError::InvalidValue {
            field: "VOXFLOW_HF_BIN",
            reason: format!("configured VOXFLOW_HF_BIN '{}' does not exist", p.display()),
        });
    }

    let mut candidates = vec![
        PathBuf::from("/opt/homebrew/bin/hf"),
        PathBuf::from("/usr/local/bin/hf"),
    ];
    if let Some(home) = env::var_os("HOME").filter(|s| !s.is_empty()) {
        candidates.push(PathBuf::from(home).join(".local").join("bin").join("hf"));
    }
    for cand in candidates {
        if cand.is_file() {
            return Ok(cand);
        }
    }
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let full = dir.join("hf");
            if full.is_file() {
                return Ok(full);
            }
        }
    }

    Err(VoxError::InvalidValue {
        field: "hf_cli",
        reason: "HuggingFace CLI ('hf') not found in VOXFLOW_HF_BIN, /opt/homebrew/bin/hf, /usr/local/bin/hf, ~/.local/bin/hf, or PATH".to_owned(),
    })
}

fn configure_hf_cli_env(cmd: &mut Command) {
    let keep = env::var("VOXFLOW_KEEP_HF_HOME")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if keep {
        return;
    }
    let home_token_exists = env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join(".cache").join("huggingface").join("token").is_file())
        .unwrap_or(false);
    let custom_hf_home_has_token = env::var_os("HF_HOME")
        .filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join("token").is_file())
        .unwrap_or(false);

    // When HF_HOME points to a model cache volume (such as /Volumes/data/huggingface) without a token,
    // `hf` ignores ~/.cache/huggingface/token unless HF_HOME is unset.
    if home_token_exists || !custom_hf_home_has_token {
        cmd.env_remove("HF_HOME");
    }
}

fn parse_hf_whoami_username(stdout: &str) -> Option<String> {
    let trimmed = stdout.trim();
    if trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(u) = val
                .get("user")
                .or_else(|| val.get("name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(u.to_owned());
            }
        }
    }
    for line in trimmed.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("user=") {
            let u = rest.split_whitespace().next().unwrap_or("").trim();
            if !u.is_empty() {
                return Some(u.to_owned());
            }
        }
        if let Some(rest) = l.strip_prefix("username:") {
            let u = rest.trim();
            if !u.is_empty() {
                return Some(u.to_owned());
            }
        }
    }
    let single = trimmed.split_whitespace().next().unwrap_or("");
    (!single.is_empty() && single.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .then(|| single.to_owned())
}

/// Uploads a saved feedback case directory (`<case_dir>/case.json` + audio) to a private HuggingFace
/// Dataset repository (`<username>/voxflow-eval-vault` by default) via the local `hf` CLI.
pub fn upload_case_to_hf_dataset(
    case_dir: &Path,
    repo_override: Option<&str>,
) -> VoxResult<HfUploadReceipt> {
    let case_json_path = case_dir.join("case.json");
    let raw_json = fs::read_to_string(&case_json_path).map_err(|err| VoxError::InvalidValue {
        field: "case_dir",
        reason: format!("failed reading '{}': {err}", case_json_path.display()),
    })?;
    let meta: SavedEvalCaseMetadata =
        serde_json::from_str(&raw_json).map_err(|err| VoxError::InvalidValue {
            field: "case.json",
            reason: format!("invalid case.json in '{}': {err}", case_dir.display()),
        })?;
    if meta.is_secure_field {
        return Err(VoxError::InvalidValue {
            field: "is_secure_field",
            reason: "refusing to upload case marked is_secure_field=true".to_owned(),
        });
    }

    let hf_bin = resolve_hf_cli_binary()?;
    let repo_id = if let Some(explicit) = repo_override.map(str::trim).filter(|s| !s.is_empty()) {
        if !explicit.contains('/') {
            return Err(VoxError::InvalidValue {
                field: "repo_override",
                reason: format!("HuggingFace dataset repo '{explicit}' must be '<owner>/<repo>'"),
            });
        }
        explicit.to_owned()
    } else {
        let mut whoami_cmd = Command::new(&hf_bin);
        configure_hf_cli_env(&mut whoami_cmd);
        let out = whoami_cmd
            .args(["auth", "whoami"])
            .output()
            .map_err(|err| VoxError::Inference {
                stage: "hf_whoami",
                detail: format!("failed executing '{} auth whoami': {err}", hf_bin.display()),
            })?;
        if !out.status.success() {
            return Err(VoxError::Inference {
                stage: "hf_whoami",
                detail: format!(
                    "'hf auth whoami' exited {}: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            });
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let username = parse_hf_whoami_username(&stdout).ok_or_else(|| VoxError::Inference {
            stage: "hf_whoami",
            detail: format!("unable to parse username from 'hf auth whoami' output: '{}'", stdout.trim()),
        })?;
        format!("{username}/voxflow-eval-vault")
    };

    let stage_root = env::temp_dir().join(format!("vf-hf-stage-{}", next_temp_suffix()));
    let staged_case_dir = stage_root.join("cases").join(&meta.case_id);
    ensure_dir_with_mode(&staged_case_dir, true)?;

    let copy_result = (|| -> VoxResult<()> {
        let dsp_src = case_dir.join(&meta.dsp_audio_file);
        if !dsp_src.is_file() {
            return Err(VoxError::InvalidValue {
                field: "dsp_audio_file",
                reason: format!("missing audio file '{}'", dsp_src.display()),
            });
        }
        fs::copy(&dsp_src, staged_case_dir.join(&meta.dsp_audio_file)).map_err(|err| {
            VoxError::InvalidValue {
                field: "hf_stage_copy",
                reason: err.to_string(),
            }
        })?;
        if let Some(ref raw_file) = meta.raw_mic_audio_file {
            let raw_src = case_dir.join(raw_file);
            if raw_src.is_file() {
                let _ = fs::copy(&raw_src, staged_case_dir.join(raw_file));
            }
        }
        fs::copy(&case_json_path, staged_case_dir.join("case.json")).map_err(|err| {
            VoxError::InvalidValue {
                field: "hf_stage_copy",
                reason: err.to_string(),
            }
        })?;

        let viewer_row = serde_json::json!({
            "file_name": meta.dsp_audio_file,
            "case_id": meta.case_id,
            "duration_ms": meta.duration_ms,
            "lang": meta.lang,
            "raw_transcript": meta.raw_transcript,
            "polished_output": meta.polished_output,
            "expected_exact": meta.expected_exact,
            "error_tags": meta.error_tags,
            "asr_model_id": meta.asr_model_id,
            "slm_model_id": meta.slm_model_id,
            "notes": meta.notes,
        });
        let mut meta_jsonl = serde_json::to_vec(&viewer_row).unwrap_or_default();
        meta_jsonl.push(b'\n');
        write_bytes_atomic(&staged_case_dir.join("metadata.jsonl"), &meta_jsonl, true)?;
        Ok(())
    })();

    if let Err(err) = copy_result {
        let _ = fs::remove_dir_all(&stage_root);
        return Err(err);
    }

    let remote_path = format!("cases/{}", meta.case_id);
    let commit_msg = format!("Add VoxFlow eval case {}", meta.case_id);
    let mut upload_cmd = Command::new(&hf_bin);
    configure_hf_cli_env(&mut upload_cmd);
    let upload_res = upload_cmd
        .arg("upload")
        .arg(&repo_id)
        .arg(&staged_case_dir)
        .arg(&remote_path)
        .args(["--type", "dataset", "--private", "--commit-message", &commit_msg])
        .output();
    let _ = fs::remove_dir_all(&stage_root);

    let out = upload_res.map_err(|err| VoxError::Inference {
        stage: "hf_upload",
        detail: format!("failed spawning 'hf upload': {err}"),
    })?;
    if !out.status.success() {
        return Err(VoxError::Inference {
            stage: "hf_upload",
            detail: format!(
                "'hf upload' exited {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        });
    }

    Ok(HfUploadReceipt {
        dataset_url: format!("https://huggingface.co/datasets/{repo_id}"),
        repo_id,
        case_id: meta.case_id,
        remote_path,
    })
}
