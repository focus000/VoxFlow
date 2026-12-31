use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use voxflow_types::{AppContextProfile, VoxError, VoxResult};

use crate::crypto_util::{
    ensure_dir_with_mode, sha256_file, transcode_bytes_to_canonical_16k_wav, write_bytes_atomic,
};
use crate::magpie::execute_http_request;
use crate::scoring::is_cjk_or_east_asian_scalar;

const DEFAULT_HF_DATASETS_SERVER: &str = "https://datasets-server.huggingface.co";
const DEFAULT_HF_HUB_BASE: &str = "https://huggingface.co";

/// Stratified 9-slice, 235-clip open-source evaluation corpus specification (`vf-eval-235`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenCorpusSlice {
    ZhEnCodeswitch,
    EnDictationE2e,
    ZhNoisyMeeting,
    ZhCleanAishell,
    EnTechHotwords,
    EnCleanNoisy,
    EnDisfluency,
    ZhHantTw,
    YueCantonese,
}

impl OpenCorpusSlice {
    /// Complete ordered list of all 9 open-source corpus slices (`235` clips total).
    pub const ALL: [Self; 9] = [
        Self::ZhEnCodeswitch,
        Self::EnDictationE2e,
        Self::ZhNoisyMeeting,
        Self::ZhCleanAishell,
        Self::EnTechHotwords,
        Self::EnCleanNoisy,
        Self::EnDisfluency,
        Self::ZhHantTw,
        Self::YueCantonese,
    ];

    /// Stable CLI/manifest slice slug.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::ZhEnCodeswitch => "zh_en_codeswitch",
            Self::EnDictationE2e => "en_dictation_e2e",
            Self::ZhNoisyMeeting => "zh_noisy_meeting",
            Self::ZhCleanAishell => "zh_clean_aishell",
            Self::EnTechHotwords => "en_tech_hotwords",
            Self::EnCleanNoisy => "en_clean_noisy",
            Self::EnDisfluency => "en_disfluency",
            Self::ZhHantTw => "zh_hant_tw",
            Self::YueCantonese => "yue_cantonese",
        }
    }

    /// Parses a CLI slice slug.
    pub fn from_slug(raw: &str) -> VoxResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "zh_en_codeswitch" | "ascend" | "codeswitch" => Ok(Self::ZhEnCodeswitch),
            "en_dictation_e2e" | "voicearena" | "dictation" => Ok(Self::EnDictationE2e),
            "zh_noisy_meeting" | "wenetspeech" => Ok(Self::ZhNoisyMeeting),
            "zh_clean_aishell" | "aishell" | "aishell1" => Ok(Self::ZhCleanAishell),
            "en_tech_hotwords" | "earnings22" | "hotwords" => Ok(Self::EnTechHotwords),
            "en_clean_noisy" | "voxpopuli" | "librispeech" => Ok(Self::EnCleanNoisy),
            "en_disfluency" | "disfluency" => Ok(Self::EnDisfluency),
            "zh_hant_tw" | "zh_tw" | "common_voice_tw" => Ok(Self::ZhHantTw),
            "yue_cantonese" | "yue" | "cantonese" => Ok(Self::YueCantonese),
            other => Err(VoxError::InvalidValue {
                field: "OpenCorpusSlice",
                reason: format!("unknown corpus slice slug '{other}'"),
            }),
        }
    }

    /// Default clip quota in `vf-eval-235` (`sum = 235`).
    pub const fn default_clip_count(self) -> usize {
        match self {
            Self::ZhEnCodeswitch => 35,
            Self::EnDictationE2e => 35,
            Self::ZhNoisyMeeting => 30,
            Self::ZhCleanAishell => 25,
            Self::EnTechHotwords => 25,
            Self::EnCleanNoisy => 25,
            Self::EnDisfluency => 25,
            Self::ZhHantTw => 20,
            Self::YueCantonese => 15,
        }
    }

    /// True when the upstream dataset license permits commercial CI redistribution/benchmarking (`sum = 170`).
    pub const fn commercial_ok(self) -> bool {
        !matches!(self, Self::EnDictationE2e | Self::ZhNoisyMeeting)
    }

    /// Upstream HuggingFace dataset identifier(s) backing this slice.
    pub const fn primary_dataset_id(self) -> &'static str {
        match self {
            Self::ZhEnCodeswitch => "CAiRE/ASCEND",
            Self::EnDictationE2e => "VoiceArena/Dictation_Dataset",
            Self::ZhNoisyMeeting => "TwinkStart/WenetSpeech",
            Self::ZhCleanAishell => "hf-audio/open-asr-leaderboard-multilingual-datasets",
            Self::EnTechHotwords => "argmaxinc/contextual-earnings22",
            Self::EnCleanNoisy => "ArtificialAnalysis/VoxPopuli-Cleaned-AA+openslr/librispeech_asr",
            Self::EnDisfluency => "nyralabs/disfluency_speech_english",
            Self::ZhHantTw => "JacobLinCool/common_voice_16_1_zh_TW_clean",
            Self::YueCantonese => "hon9kon9ize/yue_asr_eval_dataset",
        }
    }
}

/// Filtering and quota controls for [`hydrate_open_corpus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchCorpusOptions {
    #[serde(default)]
    pub slices_filter: Vec<OpenCorpusSlice>,
    #[serde(default)]
    pub max_clips_per_slice: Option<usize>,
    #[serde(default)]
    pub commercial_only: bool,
}

/// Unified JSONL manifest record shared by hydrated open-source clips and saved user feedback cases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalClipManifestEntry {
    pub clip_id: String,
    pub slice: String,
    pub source: String,
    pub license: String,
    pub commercial_ok: bool,
    pub audio_relpath: String,
    pub audio_sha256: String,
    pub duration_ms: u64,
    pub lang: String,
    pub context_profile: AppContextProfile,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub hotwords: Vec<String>,
    #[serde(default)]
    pub raw_verbatim_ref: Option<String>,
    pub dictation_polished_ref: String,
    #[serde(default)]
    pub audio_needs_conditioning: bool,
}

/// Summary receipt returned by [`hydrate_open_corpus`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HydrateCorpusReport {
    pub dest_dir: PathBuf,
    pub manifest_path: PathBuf,
    pub total_clips: usize,
    pub downloaded_clips: usize,
    pub reused_cached_clips: usize,
    pub slices_hydrated: Vec<String>,
}

/// Maps a `VoiceArena/Dictation_Dataset` `domain` string to [`AppContextProfile`].
pub fn map_voice_arena_domain_to_profile(domain: &str) -> AppContextProfile {
    match domain.trim().to_ascii_lowercase().as_str() {
        "code" => AppContextProfile::CodeIde {
            language_hint: None,
        },
        "terminal" | "cli" => AppContextProfile::TerminalCli,
        "email" => AppContextProfile::Email,
        "work_chat" | "personal_messaging" | "chat" | "messaging" => {
            AppContextProfile::ChatMessaging
        }
        _ => AppContextProfile::ProseDocument,
    }
}

/// Removes AISHELL-style word-segmentation spaces between CJK characters while keeping Latin word spacing.
pub fn strip_cjk_interword_spaces(input: &str) -> String {
    let chars: Vec<char> = input.trim().chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            let prev = out.chars().next_back();
            let mut next_idx = i + 1;
            while next_idx < chars.len() && chars[next_idx].is_whitespace() {
                next_idx += 1;
            }
            let next = chars.get(next_idx).copied();
            let adjacent_cjk = prev.is_some_and(is_cjk_or_east_asian_scalar)
                || next.is_some_and(is_cjk_or_east_asian_scalar);
            if !adjacent_cjk && prev.is_some() && next.is_some() {
                out.push(' ');
            }
            i = next_idx;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Cleans bracketed acoustic event tags (`[laughter]`, `[breath]`, `[um]`) in disfluency verbatim transcripts.
pub fn clean_disfluency_verbatim(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '[' {
            let mut tag = String::new();
            for tc in chars.by_ref() {
                if tc == ']' {
                    break;
                }
                tag.push(tc);
            }
            let low = tag.trim().to_ascii_lowercase();
            if matches!(low.as_str(), "um" | "uh" | "er" | "ah" | "hmm") {
                out.push(' ');
                out.push_str(&low);
                out.push(' ');
            }
        } else if c == '*' {
            continue;
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn hf_datasets_server_base() -> String {
    env::var("VOXFLOW_HF_DATASETS_SERVER_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_HF_DATASETS_SERVER.to_owned())
}

fn hf_hub_base() -> String {
    env::var("VOXFLOW_HF_HUB_BASE_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_HF_HUB_BASE.to_owned())
}

fn url_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use core::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn resolve_hf_auth_token_for_url(url: &str) -> Option<String> {
    if !url.starts_with("https://huggingface.co/")
        && !url.starts_with("https://datasets-server.huggingface.co/")
    {
        return None;
    }
    for var in ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"] {
        if let Ok(val) = env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    let mut candidates = Vec::new();
    if let Ok(hf_home) = env::var("HF_HOME") {
        let p = PathBuf::from(hf_home.trim()).join("token");
        candidates.push(p);
    }
    if let Ok(home) = env::var("HOME") {
        candidates.push(PathBuf::from(home).join(".cache/huggingface/token"));
    }
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(&path) {
            let tok = raw.trim();
            if !tok.is_empty() {
                return Some(tok.to_owned());
            }
        }
    }
    None
}

fn fetch_json_url(url: &str) -> VoxResult<serde_json::Value> {
    let auth_hdr = resolve_hf_auth_token_for_url(url).map(|t| format!("Bearer {t}"));
    let mut last_err = None;
    for attempt in 0..4_u64 {
        let mut hdrs = Vec::new();
        if let Some(ref bearer) = auth_hdr {
            hdrs.push(("Authorization", bearer.as_str()));
        }
        match execute_http_request("GET", url, &hdrs, None, 45_000) {
            Ok(resp) if (200..300).contains(&resp.status_code) => {
                return serde_json::from_slice(&resp.body).map_err(|err| VoxError::Inference {
                    stage: "hf_fetch_json",
                    detail: format!("invalid JSON from '{url}': {err}"),
                });
            }
            Ok(resp) => {
                let is_429 = resp.status_code == 429;
                let retryable = is_429 || resp.status_code >= 500;
                let err = VoxError::Inference {
                    stage: "hf_fetch_json",
                    detail: format!(
                        "GET {url} returned HTTP {}",
                        resp.status_code
                    ),
                };
                if !retryable {
                    return Err(err);
                }
                last_err = Some(err);
                let wait_ms = if is_429 {
                    5_000 * (attempt + 1)
                } else {
                    600 * (attempt + 1)
                };
                std::thread::sleep(std::time::Duration::from_millis(wait_ms));
            }
            Err(err) => {
                last_err = Some(err);
                std::thread::sleep(std::time::Duration::from_millis(800 * (attempt + 1)));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| VoxError::Inference {
        stage: "hf_fetch_json",
        detail: format!("GET {url} failed after 4 attempts"),
    }))
}

fn fetch_raw_bytes(url: &str) -> VoxResult<Vec<u8>> {
    let auth_hdr = resolve_hf_auth_token_for_url(url).map(|t| format!("Bearer {t}"));
    let mut last_err = None;
    for attempt in 0..4_u64 {
        let mut hdrs = vec![("Accept", "*/*")];
        if let Some(ref bearer) = auth_hdr {
            hdrs.push(("Authorization", bearer.as_str()));
        }
        match execute_http_request("GET", url, &hdrs, None, 60_000) {
            Ok(resp) if (200..300).contains(&resp.status_code) => return Ok(resp.body),
            Ok(resp) => {
                let is_429 = resp.status_code == 429;
                let retryable = is_429 || resp.status_code >= 500;
                let err = VoxError::Inference {
                    stage: "hf_fetch_audio",
                    detail: format!("GET {url} returned HTTP {}", resp.status_code),
                };
                if !retryable {
                    return Err(err);
                }
                last_err = Some(err);
                let wait_ms = if is_429 {
                    5_000 * (attempt + 1)
                } else {
                    600 * (attempt + 1)
                };
                std::thread::sleep(std::time::Duration::from_millis(wait_ms));
            }
            Err(err) => {
                last_err = Some(err);
                std::thread::sleep(std::time::Duration::from_millis(800 * (attempt + 1)));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| VoxError::Inference {
        stage: "hf_fetch_audio",
        detail: format!("GET {url} failed after 4 attempts"),
    }))
}

fn fetch_hf_rows(
    dataset: &str,
    config: &str,
    split: &str,
    where_clause: Option<&str>,
    offset: usize,
    length: usize,
) -> VoxResult<Vec<serde_json::Value>> {
    const HF_ROWS_PAGE_SIZE: usize = 10;
    if length == 0 {
        return Ok(Vec::new());
    }
    let base = hf_datasets_server_base();
    let endpoint = if where_clause.is_some() {
        "filter"
    } else {
        "rows"
    };
    let mut collected = Vec::with_capacity(length);
    let mut cur_offset = offset;
    while collected.len() < length {
        let ask = (length - collected.len()).min(HF_ROWS_PAGE_SIZE);
        let mut url = format!(
            "{base}/{endpoint}?dataset={}&config={}&split={}&offset={cur_offset}&length={ask}",
            url_encode_component(dataset),
            url_encode_component(config),
            url_encode_component(split),
        );
        if let Some(w) = where_clause {
            url.push_str(&format!("&where={}", url_encode_component(w)));
        }
        let root = fetch_json_url(&url)?;
        let rows = root
            .get("rows")
            .and_then(|v| v.as_array())
            .ok_or_else(|| VoxError::Inference {
                stage: "hf_rows_schema",
                detail: format!("missing 'rows' array in response from '{url}'"),
            })?;
        let batch: Vec<serde_json::Value> =
            rows.iter().filter_map(|item| item.get("row").cloned()).collect();
        if batch.is_empty() {
            break;
        }
        let got = rows.len();
        collected.extend(batch);
        if got < ask {
            break;
        }
        cur_offset += got;
    }
    Ok(collected)
}

fn extract_row_string(row: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for &k in keys {
        if let Some(s) = row
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_owned());
        }
    }
    None
}

fn extract_row_string_list(row: &serde_json::Value, keys: &[&str]) -> Vec<String> {
    for &k in keys {
        if let Some(arr) = row.get(k).and_then(|v| v.as_array()) {
            let out: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if !out.is_empty() {
                return out;
            }
        }
        if let Some(raw) = row.get(k).and_then(|v| v.as_str()) {
            let out: Vec<String> = raw
                .split([',', '\n', ';'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if !out.is_empty() {
                return out;
            }
        }
    }
    Vec::new()
}

fn extract_row_audio_src(row: &serde_json::Value) -> Option<(String, Option<String>)> {
    let audio = row.get("audio")?;
    let obj = if let Some(arr) = audio.as_array() {
        arr.first()?
    } else {
        audio
    };
    let src = obj.get("src").and_then(|v| v.as_str())?.trim().to_owned();
    if src.is_empty() {
        return None;
    }
    let mime = obj
        .get("type")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let ext = if let Some(m) = mime.as_deref() {
        if m.contains("flac") {
            Some("flac".to_owned())
        } else if m.contains("opus") {
            Some("opus".to_owned())
        } else if m.contains("ogg") {
            Some("ogg".to_owned())
        } else if m.contains("wav") {
            Some("wav".to_owned())
        } else {
            None
        }
    } else {
        src.rsplit('.').next().map(str::to_ascii_lowercase)
    };
    Some((src, ext))
}

#[derive(Debug)]
struct PendingClipSpec {
    clip_id: String,
    slice: OpenCorpusSlice,
    source: String,
    license: String,
    commercial_ok: bool,
    audio_url: String,
    ext_hint: Option<String>,
    lang: String,
    context_profile: AppContextProfile,
    hotwords: Vec<String>,
    raw_verbatim_ref: Option<String>,
    dictation_polished_ref: String,
}

fn collect_slice_specs(slice: OpenCorpusSlice, quota: usize) -> VoxResult<Vec<PendingClipSpec>> {
    if quota == 0 {
        return Ok(Vec::new());
    }
    let mut specs = Vec::with_capacity(quota);
    match slice {
        OpenCorpusSlice::ZhEnCodeswitch => {
            let rows = fetch_hf_rows(
                "CAiRE/ASCEND",
                "main",
                "test",
                Some("\"language\"='mixed'"),
                0,
                quota,
            )?;
            for (idx, row) in rows.into_iter().take(quota).enumerate() {
                let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                    continue;
                };
                let Some(tx) = extract_row_string(&row, &["transcription", "text"]) else {
                    continue;
                };
                specs.push(PendingClipSpec {
                    clip_id: format!("ascend-mixed-{:04}", idx + 1),
                    slice,
                    source: "CAiRE/ASCEND".to_owned(),
                    license: "CC-BY-SA-4.0".to_owned(),
                    commercial_ok: true,
                    audio_url,
                    ext_hint,
                    lang: "zh-CN".to_owned(),
                    context_profile: AppContextProfile::ChatMessaging,
                    hotwords: Vec::new(),
                    raw_verbatim_ref: Some(tx.clone()),
                    dictation_polished_ref: tx,
                });
            }
        }
        OpenCorpusSlice::EnDictationE2e => {
            let mut rows = fetch_hf_rows(
                "VoiceArena/Dictation_Dataset",
                "default",
                "test",
                None,
                0,
                100,
            )?;
            if quota > 20 {
                if let Ok(mut tail) = fetch_hf_rows(
                    "VoiceArena/Dictation_Dataset",
                    "default",
                    "test",
                    None,
                    100,
                    60,
                ) {
                    rows.append(&mut tail);
                }
            }

            let domains = [
                "code",
                "personal_messaging",
                "work_chat",
                "ai_prompt",
                "docs_notes",
                "email",
                "long_form",
            ];
            let mut buckets: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
            for row in rows {
                let dom = extract_row_string(&row, &["domain"]).unwrap_or_else(|| "other".to_owned());
                buckets.entry(dom).or_default().push(row);
            }

            let mut selected = Vec::with_capacity(quota);
            let mut round = 0_usize;
            while selected.len() < quota {
                let mut progressed = false;
                for &dom in &domains {
                    if selected.len() >= quota {
                        break;
                    }
                    if let Some(list) = buckets.get(dom) {
                        if let Some(r) = list.get(round) {
                            selected.push(r.clone());
                            progressed = true;
                        }
                    }
                }
                if !progressed {
                    for (dom, list) in &buckets {
                        if !domains.contains(&dom.as_str()) {
                            if let Some(r) = list.get(round) {
                                selected.push(r.clone());
                                progressed = true;
                            }
                        }
                    }
                }
                if !progressed {
                    break;
                }
                round += 1;
            }

            for (idx, row) in selected.into_iter().take(quota).enumerate() {
                let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                    continue;
                };
                let Some(intended) =
                    extract_row_string(&row, &["intended_text", "polished_text", "text"])
                else {
                    continue;
                };
                let spoken = extract_row_string(&row, &["spoken_text", "verbatim_text"]);
                let domain = extract_row_string(&row, &["domain"]).unwrap_or_default();
                specs.push(PendingClipSpec {
                    clip_id: format!("voicearena-dict-{:04}", idx + 1),
                    slice,
                    source: "VoiceArena/Dictation_Dataset".to_owned(),
                    license: "CC-BY-NC-4.0".to_owned(),
                    commercial_ok: false,
                    audio_url,
                    ext_hint,
                    lang: "en-US".to_owned(),
                    context_profile: map_voice_arena_domain_to_profile(&domain),
                    hotwords: Vec::new(),
                    raw_verbatim_ref: spoken,
                    dictation_polished_ref: intended,
                });
            }
        }
        OpenCorpusSlice::ZhNoisyMeeting => {
            let net_quota = quota.div_ceil(2);
            let meet_quota = quota.saturating_sub(net_quota);
            let net_rows = fetch_hf_rows(
                "TwinkStart/WenetSpeech",
                "default",
                "test_net",
                None,
                0,
                net_quota,
            )?;
            let meet_rows = if meet_quota > 0 {
                fetch_hf_rows(
                    "TwinkStart/WenetSpeech",
                    "default",
                    "test_meeting",
                    None,
                    0,
                    meet_quota,
                )?
            } else {
                Vec::new()
            };
            for (idx, row) in net_rows.into_iter().chain(meet_rows).take(quota).enumerate() {
                let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                    continue;
                };
                let Some(raw_tx) = extract_row_string(&row, &["text", "sentence", "transcript"]) else {
                    continue;
                };
                let clean = strip_cjk_interword_spaces(&raw_tx);
                specs.push(PendingClipSpec {
                    clip_id: format!("wenetspeech-{:04}", idx + 1),
                    slice,
                    source: "TwinkStart/WenetSpeech".to_owned(),
                    license: "CC-BY-4.0-NC".to_owned(),
                    commercial_ok: false,
                    audio_url,
                    ext_hint,
                    lang: "zh-CN".to_owned(),
                    context_profile: AppContextProfile::ProseDocument,
                    hotwords: Vec::new(),
                    raw_verbatim_ref: Some(clean.clone()),
                    dictation_polished_ref: clean,
                });
            }
        }
        OpenCorpusSlice::ZhCleanAishell => {
            let rows = fetch_hf_rows(
                "hf-audio/open-asr-leaderboard-multilingual-datasets",
                "aishell1_zh",
                "test",
                None,
                0,
                quota,
            )?;
            for (idx, row) in rows.into_iter().take(quota).enumerate() {
                let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                    continue;
                };
                let Some(raw_tx) = extract_row_string(&row, &["text", "sentence", "transcript"]) else {
                    continue;
                };
                let clean = strip_cjk_interword_spaces(&raw_tx);
                specs.push(PendingClipSpec {
                    clip_id: format!("aishell1-zh-{:04}", idx + 1),
                    slice,
                    source: "hf-audio/open-asr-leaderboard-multilingual-datasets:aishell1_zh"
                        .to_owned(),
                    license: "Apache-2.0".to_owned(),
                    commercial_ok: true,
                    audio_url,
                    ext_hint,
                    lang: "zh-CN".to_owned(),
                    context_profile: AppContextProfile::ProseDocument,
                    hotwords: Vec::new(),
                    raw_verbatim_ref: Some(clean.clone()),
                    dictation_polished_ref: clean,
                });
            }
        }
        OpenCorpusSlice::EnTechHotwords => {
            let rows = fetch_hf_rows(
                "argmaxinc/contextual-earnings22",
                "default",
                "dev",
                None,
                0,
                quota,
            )?;
            for (idx, row) in rows.into_iter().take(quota).enumerate() {
                let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                    continue;
                };
                let verbatim = extract_row_string(&row, &["text"]);
                let Some(polished) = extract_row_string(&row, &["norm_text", "text"]) else {
                    continue;
                };
                let hotwords = extract_row_string_list(&row, &["keywords", "dictionary"]);
                specs.push(PendingClipSpec {
                    clip_id: format!("earnings22-ctx-{:04}", idx + 1),
                    slice,
                    source: "argmaxinc/contextual-earnings22".to_owned(),
                    license: "CC-BY-SA-4.0".to_owned(),
                    commercial_ok: true,
                    audio_url,
                    ext_hint,
                    lang: "en-US".to_owned(),
                    context_profile: AppContextProfile::Email,
                    hotwords,
                    raw_verbatim_ref: verbatim,
                    dictation_polished_ref: polished,
                });
            }
        }
        OpenCorpusSlice::EnCleanNoisy => {
            let vp_quota = ((quota * 3) / 5).max(1).min(quota);
            let ls_quota = quota.saturating_sub(vp_quota);

            let hub = hf_hub_base();
            let jsonl_url = format!(
                "{hub}/datasets/ArtificialAnalysis/VoxPopuli-Cleaned-AA/resolve/main/voxpopuli_cleaned_aa_v1.jsonl"
            );
            if let Ok(raw_jsonl) = fetch_raw_bytes(&jsonl_url) {
                let text_jsonl = String::from_utf8_lossy(&raw_jsonl);
                for (idx, line) in text_jsonl
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .take(vp_quota)
                    .enumerate()
                {
                    let Ok(obj) = serde_json::from_str::<serde_json::Value>(line) else {
                        continue;
                    };
                    let Some(fname) =
                        extract_row_string(&obj, &["file_name", "audio_filepath", "file"])
                    else {
                        continue;
                    };
                    let Some(tx) = extract_row_string(
                        &obj,
                        &["text", "transcript", "ground_truth", "reference", "norm_text"],
                    ) else {
                        continue;
                    };
                    let clean_rel = fname.trim_start_matches('/').trim_start_matches("audio/");
                    let audio_url = format!(
                        "{hub}/datasets/ArtificialAnalysis/VoxPopuli-Cleaned-AA/resolve/main/audio/{clean_rel}"
                    );
                    specs.push(PendingClipSpec {
                        clip_id: format!("voxpopuli-aa-{:04}", idx + 1),
                        slice,
                        source: "ArtificialAnalysis/VoxPopuli-Cleaned-AA".to_owned(),
                        license: "Apache-2.0".to_owned(),
                        commercial_ok: true,
                        audio_url,
                        ext_hint: Some("wav".to_owned()),
                        lang: "en-US".to_owned(),
                        context_profile: AppContextProfile::ProseDocument,
                        hotwords: Vec::new(),
                        raw_verbatim_ref: Some(tx.clone()),
                        dictation_polished_ref: tx,
                    });
                }
            } else if let Ok(rows) = fetch_hf_rows(
                "ArtificialAnalysis/VoxPopuli-Cleaned-AA",
                "default",
                "test",
                None,
                0,
                vp_quota,
            ) {
                for (idx, row) in rows.into_iter().take(vp_quota).enumerate() {
                    let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                        continue;
                    };
                    let Some(tx) =
                        extract_row_string(&row, &["text", "transcript", "ground_truth"])
                    else {
                        continue;
                    };
                    specs.push(PendingClipSpec {
                        clip_id: format!("voxpopuli-aa-{:04}", idx + 1),
                        slice,
                        source: "ArtificialAnalysis/VoxPopuli-Cleaned-AA".to_owned(),
                        license: "Apache-2.0".to_owned(),
                        commercial_ok: true,
                        audio_url,
                        ext_hint,
                        lang: "en-US".to_owned(),
                        context_profile: AppContextProfile::ProseDocument,
                        hotwords: Vec::new(),
                        raw_verbatim_ref: Some(tx.clone()),
                        dictation_polished_ref: tx,
                    });
                }
            }

            if ls_quota > 0 {
                let ls_rows = fetch_hf_rows(
                    "openslr/librispeech_asr",
                    "other",
                    "test",
                    None,
                    0,
                    ls_quota,
                )?;
                for (idx, row) in ls_rows.into_iter().take(ls_quota).enumerate() {
                    let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                        continue;
                    };
                    let Some(tx) = extract_row_string(&row, &["text"]) else {
                        continue;
                    };
                    specs.push(PendingClipSpec {
                        clip_id: format!("librispeech-other-{:04}", idx + 1),
                        slice,
                        source: "openslr/librispeech_asr:other".to_owned(),
                        license: "CC-BY-4.0".to_owned(),
                        commercial_ok: true,
                        audio_url,
                        ext_hint,
                        lang: "en-US".to_owned(),
                        context_profile: AppContextProfile::ProseDocument,
                        hotwords: Vec::new(),
                        raw_verbatim_ref: Some(tx.clone()),
                        dictation_polished_ref: tx,
                    });
                }
            }
        }
        OpenCorpusSlice::EnDisfluency => {
            let rows = fetch_hf_rows(
                "nyralabs/disfluency_speech_english",
                "default",
                "test",
                None,
                0,
                quota,
            )?;
            for (idx, row) in rows.into_iter().take(quota).enumerate() {
                let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                    continue;
                };
                let Some(intended) =
                    extract_row_string(&row, &["intended_transcript", "intended_text", "text"])
                else {
                    continue;
                };
                let verbatim = extract_row_string(&row, &["verbatim_transcript", "spoken_text"])
                    .map(|v| clean_disfluency_verbatim(&v));
                specs.push(PendingClipSpec {
                    clip_id: format!("disfluency-en-{:04}", idx + 1),
                    slice,
                    source: "nyralabs/disfluency_speech_english".to_owned(),
                    license: "Apache-2.0".to_owned(),
                    commercial_ok: true,
                    audio_url,
                    ext_hint,
                    lang: "en-US".to_owned(),
                    context_profile: AppContextProfile::ProseDocument,
                    hotwords: Vec::new(),
                    raw_verbatim_ref: verbatim,
                    dictation_polished_ref: intended,
                });
            }
        }
        OpenCorpusSlice::ZhHantTw => {
            let rows = fetch_hf_rows(
                "JacobLinCool/common_voice_16_1_zh_TW_clean",
                "default",
                "test",
                None,
                0,
                quota,
            )?;
            for (idx, row) in rows.into_iter().take(quota).enumerate() {
                let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                    continue;
                };
                let Some(raw_tx) = extract_row_string(&row, &["sentence", "text"]) else {
                    continue;
                };
                let clean = strip_cjk_interword_spaces(&raw_tx);
                specs.push(PendingClipSpec {
                    clip_id: format!("cv16-zhtw-{:04}", idx + 1),
                    slice,
                    source: "JacobLinCool/common_voice_16_1_zh_TW_clean".to_owned(),
                    license: "CC0-1.0".to_owned(),
                    commercial_ok: true,
                    audio_url,
                    ext_hint,
                    lang: "zh-TW".to_owned(),
                    context_profile: AppContextProfile::ProseDocument,
                    hotwords: Vec::new(),
                    raw_verbatim_ref: Some(clean.clone()),
                    dictation_polished_ref: clean,
                });
            }
        }
        OpenCorpusSlice::YueCantonese => {
            let rows = fetch_hf_rows(
                "hon9kon9ize/yue_asr_eval_dataset",
                "default",
                "train",
                None,
                0,
                quota,
            )?;
            for (idx, row) in rows.into_iter().take(quota).enumerate() {
                let Some((audio_url, ext_hint)) = extract_row_audio_src(&row) else {
                    continue;
                };
                let Some(raw_tx) =
                    extract_row_string(&row, &["sentence", "text", "transcription"])
                else {
                    continue;
                };
                let clean = strip_cjk_interword_spaces(&raw_tx);
                specs.push(PendingClipSpec {
                    clip_id: format!("yue-cv17-{:04}", idx + 1),
                    slice,
                    source: "hon9kon9ize/yue_asr_eval_dataset".to_owned(),
                    license: "CC0-1.0".to_owned(),
                    commercial_ok: true,
                    audio_url,
                    ext_hint,
                    lang: "zh-HK".to_owned(),
                    context_profile: AppContextProfile::ChatMessaging,
                    hotwords: Vec::new(),
                    raw_verbatim_ref: Some(clean.clone()),
                    dictation_polished_ref: clean,
                });
            }
        }
    }
    Ok(specs)
}

/// Reads all [`EvalClipManifestEntry`] rows from `<corpus_dir>/manifest.jsonl`.
pub fn load_corpus_manifest(corpus_dir: &Path) -> VoxResult<Vec<EvalClipManifestEntry>> {
    let manifest_path = corpus_dir.join("manifest.jsonl");
    if !manifest_path.is_file() {
        return Err(VoxError::ModelLoad {
            model_id: manifest_path.display().to_string(),
            detail: "corpus manifest.jsonl does not exist".to_owned(),
        });
    }
    let raw = fs::read_to_string(&manifest_path).map_err(|err| VoxError::ModelLoad {
        model_id: manifest_path.display().to_string(),
        detail: format!("failed reading manifest.jsonl: {err}"),
    })?;
    let mut entries = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let entry: EvalClipManifestEntry =
            serde_json::from_str(trimmed).map_err(|err| VoxError::InvalidValue {
                field: "manifest.jsonl",
                reason: format!("line {} invalid JSON: {err}", idx + 1),
            })?;
        entries.push(entry);
    }
    Ok(entries)
}

/// Atomically writes `entries` as `<corpus_dir>/manifest.jsonl`.
pub fn save_corpus_manifest(
    corpus_dir: &Path,
    entries: &[EvalClipManifestEntry],
    private_0600: bool,
) -> VoxResult<PathBuf> {
    ensure_dir_with_mode(corpus_dir, private_0600)?;
    let manifest_path = corpus_dir.join("manifest.jsonl");
    let mut buf = Vec::with_capacity(entries.len() * 256);
    for entry in entries {
        let line = serde_json::to_string(entry).map_err(|err| VoxError::InvalidValue {
            field: "manifest.jsonl",
            reason: err.to_string(),
        })?;
        buf.extend_from_slice(line.as_bytes());
        buf.push(b'\n');
    }
    write_bytes_atomic(&manifest_path, &buf, private_0600)?;
    Ok(manifest_path)
}

/// Hydrates the stratified 9-dataset (`vf-eval-235`) open-source speech corpus into `dest_dir`,
/// transcoding `.flac`/`.ogg`/`.opus` clips to canonical `16 kHz` `PCM16` `.wav` and skipping
/// already-verified WAVs by SHA-256.
pub fn hydrate_open_corpus(
    dest_dir: &Path,
    options: &FetchCorpusOptions,
) -> VoxResult<HydrateCorpusReport> {
    let wav_dir = dest_dir.join("wav16k");
    ensure_dir_with_mode(&wav_dir, false)?;

    let existing_map: HashMap<String, EvalClipManifestEntry> = load_corpus_manifest(dest_dir)
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.clip_id.clone(), e))
        .collect();

    let active_slices: Vec<OpenCorpusSlice> = if options.slices_filter.is_empty() {
        OpenCorpusSlice::ALL.to_vec()
    } else {
        options.slices_filter.clone()
    };

    let mut final_entries = Vec::new();
    let mut downloaded_clips = 0_usize;
    let mut reused_cached_clips = 0_usize;
    let mut slices_hydrated = Vec::new();

    for slice in active_slices {
        if options.commercial_only && !slice.commercial_ok() {
            continue;
        }
        let default_q = slice.default_clip_count();
        let quota = options
            .max_clips_per_slice
            .map_or(default_q, |cap| cap.min(default_q));
        if quota == 0 {
            continue;
        }
        slices_hydrated.push(slice.slug().to_owned());

        let mut verified_slice_entries: Vec<EvalClipManifestEntry> = existing_map
            .values()
            .filter(|e| e.slice == slice.slug())
            .filter(|cached| {
                let existing_wav = dest_dir.join(&cached.audio_relpath);
                existing_wav.is_file()
                    && sha256_file(&existing_wav)
                        .map(|(_, actual)| actual == cached.audio_sha256)
                        .unwrap_or(false)
            })
            .cloned()
            .collect();
        verified_slice_entries.sort_by(|a, b| a.clip_id.cmp(&b.clip_id));
        if verified_slice_entries.len() >= quota {
            verified_slice_entries.truncate(quota);
            reused_cached_clips += verified_slice_entries.len();
            final_entries.extend(verified_slice_entries);
            continue;
        }

        let specs = collect_slice_specs(slice, quota)?;
        for spec in specs {
            if let Some(cached) = existing_map.get(&spec.clip_id) {
                let existing_wav = dest_dir.join(&cached.audio_relpath);
                if existing_wav.is_file() {
                    if let Ok((_, actual_sha)) = sha256_file(&existing_wav) {
                        if actual_sha == cached.audio_sha256 {
                            final_entries.push(cached.clone());
                            reused_cached_clips += 1;
                            continue;
                        }
                    }
                }
            }

            let raw_audio = fetch_raw_bytes(&spec.audio_url)?;
            let relpath = format!("wav16k/{}.wav", spec.clip_id);
            let dst_wav = dest_dir.join(&relpath);
            let samples = transcode_bytes_to_canonical_16k_wav(
                &raw_audio,
                spec.ext_hint.as_deref(),
                &dst_wav,
            )?;
            let (_, wav_sha) = sha256_file(&dst_wav)?;
            let duration_ms = ((samples.len() as u64) * 1_000) / 16_000;

            final_entries.push(EvalClipManifestEntry {
                clip_id: spec.clip_id,
                slice: spec.slice.slug().to_owned(),
                source: spec.source,
                license: spec.license,
                commercial_ok: spec.commercial_ok,
                audio_relpath: relpath,
                audio_sha256: wav_sha,
                duration_ms,
                lang: spec.lang,
                context_profile: spec.context_profile,
                app_name: String::new(),
                app_id: String::new(),
                hotwords: spec.hotwords,
                raw_verbatim_ref: spec.raw_verbatim_ref,
                dictation_polished_ref: spec.dictation_polished_ref,
                audio_needs_conditioning: true,
            });
            downloaded_clips += 1;
        }
        let _ = save_corpus_manifest(dest_dir, &final_entries, false);
    }

    let manifest_path = save_corpus_manifest(dest_dir, &final_entries, false)?;
    Ok(HydrateCorpusReport {
        dest_dir: dest_dir.to_path_buf(),
        manifest_path,
        total_clips: final_entries.len(),
        downloaded_clips,
        reused_cached_clips,
        slices_hydrated,
    })
}
