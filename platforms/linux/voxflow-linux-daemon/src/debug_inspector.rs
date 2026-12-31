use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use voxflow_asr::{NcnnSileroVad, NcnnSlmRewriter, NcnnSpeechEngine};
use voxflow_audio::{
    compute_rms, encode_wav_bytes, read_wav_16khz_mono, VoxtConditioningChain, WavSampleFormat,
};
use voxflow_core::{
    AppContextProfile, Decibels, HardwareCapabilities, LexiconEntry, Millis, PolishBackend,
    PolishRequest, PolishResult, PolishTierUsed, RawTranscript, RuntimeProfile, SampleRateHz,
    SessionId, SpeechEngine, VadEngine, VoxError, VoxResult,
};
use voxflow_dict::UserLexicon;
use voxflow_eval::{
    build_pareto_chart, load_workbench_config, render_pareto_html, render_pareto_svg,
    run_corpus_eval_matrix, run_utterance_eval_matrix, save_feedback_case,
    score_pipeline_utterance, upload_case_to_hf_dataset, write_bytes_atomic, ChartCloudSeed,
    ChartLocalSeed, ChartYMetric, CorpusEvalReport, CorpusEvalRequest, EvalAsrTarget,
    EvalMatrixCellResult, EvalPolishTarget, FeedbackErrorTag, HfUploadReceipt,
    MagpieGatewayConfig, ParetoBenchmarkChart, SaveEvalCaseRequest, SavedEvalCaseReceipt,
    UtteranceEvalReport, UtteranceEvalRequest,
};
use voxflow_hw::{auto_profile, discover_models_dir, ModelBundlePaths, ENV_MODELS_DIR};
use voxflow_polish::{
    apply_inverse_text_normalization, enforce_chinese_script, format_structure_and_punctuation,
    profile_to_slm_tag, prune_fillers_and_stutters, resolve_self_corrections,
    restore_universal_technical_casing, strip_meta_commentary, synthesize_code_and_cli_tokens,
    FastPolishEngine, SafetyValidator, Tier3SlmRewriter,
};
use voxflow_types::{
    AsrModelSelection, AudioCaptureSourceKind, BeanStreamDebugStats, LexiconSource,
    PipelineOverrideConfig, QwenBackendSelection, QwenPolishMode,
};

use crate::ipc::{
    resolve_debug_capture_dir, resolve_default_pareto_chart_paths, resolve_lexicon_path,
    resolve_linux_eval_set_dir, resolve_voxflow_data_dir, resolve_voxflow_state_dir,
    BeanStatusSummary, IpcContextPayload,
};

/// Maximum number of non-secure utterances retained on disk in `debug-captures`.
pub const MAX_DEBUG_CAPTURES: usize = 20;

/// Canonical upstream `ncnn` modelzoo mirror base URL for optional quantized bundles.
pub const DEFAULT_NCNN_MODELZOO_BASE_URL: &str = "https://mirrors.sdu.edu.cn/ncnn_modelzoo";

/// Environment variable overriding [`DEFAULT_NCNN_MODELZOO_BASE_URL`].
pub const ENV_MODELZOO_BASE_URL: &str = "VOXFLOW_MODELZOO_BASE_URL";

const MAX_CAPTURE_SAMPLES_16K: usize = 16_000 * 180;
static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Validates that `selection` names an ASR model engine available on Linux (`ncnn`).
pub fn validate_linux_asr_model(selection: AsrModelSelection) -> VoxResult<AsrModelSelection> {
    match selection {
        AsrModelSelection::Auto
        | AsrModelSelection::NcnnSenseVoiceInt8
        | AsrModelSelection::NcnnZipformerBilingual
        | AsrModelSelection::NcnnQwen3Asr0_6bInt8
        | AsrModelSelection::NcnnQwen3Asr1_7bInt8 => Ok(selection),
        AsrModelSelection::CoreMlSenseVoiceAne | AsrModelSelection::AppleOnDeviceSpeech => {
            Err(VoxError::InvalidValue {
                field: "asr_model",
                reason: format!(
                    "ASR model '{}' is not supported on Linux; expected auto, ncnn-sense-voice-int8, ncnn-zipformer-bilingual, ncnn-qwen3-asr-0.6b-int8, or ncnn-qwen3-asr-1.7b-int8",
                    selection.as_slug()
                ),
            })
        }
    }
}

/// Validates that `selection` names a neural Qwen SLM execution backend available on Linux (`ncnn`).
pub fn validate_linux_qwen_backend(
    selection: QwenBackendSelection,
) -> VoxResult<QwenBackendSelection> {
    match selection {
        QwenBackendSelection::Auto
        | QwenBackendSelection::NcnnQwenInt8
        | QwenBackendSelection::NcnnQwen35_2bInt8
        | QwenBackendSelection::NcnnQwen35_4bInt8 => Ok(selection),
        QwenBackendSelection::CoreMlQwenAne | QwenBackendSelection::CoreMlQwen3_4bAne => {
            Err(VoxError::InvalidValue {
                field: "qwen_backend",
                reason: "CoreML ANE Qwen backend is not available on Linux".to_owned(),
            })
        }
    }
}

/// Advances [`QwenPolishMode`] to the next option in the tray/inspector quick-cycle ring.
pub const fn cycle_qwen_polish_mode(current: QwenPolishMode) -> QwenPolishMode {
    match current {
        QwenPolishMode::Auto => QwenPolishMode::ForceOn,
        QwenPolishMode::ForceOn => QwenPolishMode::OffDeterministicOnly,
        QwenPolishMode::OffDeterministicOnly => QwenPolishMode::BypassRaw,
        QwenPolishMode::BypassRaw => QwenPolishMode::Auto,
    }
}

const LINUX_INSTALLED_ASR_MODELS: [AsrModelSelection; 4] = [
    AsrModelSelection::NcnnSenseVoiceInt8,
    AsrModelSelection::NcnnZipformerBilingual,
    AsrModelSelection::NcnnQwen3Asr0_6bInt8,
    AsrModelSelection::NcnnQwen3Asr1_7bInt8,
];

const LINUX_QWEN_BACKEND_AUTO_PRIORITY: [QwenBackendSelection; 3] = [
    QwenBackendSelection::NcnnQwen35_2bInt8,
    QwenBackendSelection::NcnnQwen35_4bInt8,
    QwenBackendSelection::NcnnQwenInt8,
];

const LINUX_INSTALLED_QWEN_BACKENDS: [QwenBackendSelection; 3] = [
    QwenBackendSelection::NcnnQwenInt8,
    QwenBackendSelection::NcnnQwen35_2bInt8,
    QwenBackendSelection::NcnnQwen35_4bInt8,
];

/// Returns the relative sentinel file path under `models_root` for a Linux `ncnn` ASR model.
pub const fn linux_asr_sentinel_relpath(selection: AsrModelSelection) -> Option<&'static str> {
    match selection {
        AsrModelSelection::NcnnSenseVoiceInt8 => Some("sense-voice-int8/model.ncnn.bin"),
        AsrModelSelection::NcnnZipformerBilingual => {
            Some("streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin")
        }
        AsrModelSelection::NcnnQwen3Asr0_6bInt8 => {
            Some("qwen3-asr-0.6b-int8/qwen3_asr_decoder.ncnn.bin")
        }
        AsrModelSelection::NcnnQwen3Asr1_7bInt8 => {
            Some("qwen3-asr-1.7b-int8/qwen3_asr_decoder.ncnn.bin")
        }
        AsrModelSelection::Auto
        | AsrModelSelection::CoreMlSenseVoiceAne
        | AsrModelSelection::AppleOnDeviceSpeech => None,
    }
}

/// Returns the relative sentinel file path under `models_root` for a Linux `ncnn` Qwen SLM backend.
pub const fn linux_qwen_backend_sentinel_relpath(
    backend: QwenBackendSelection,
) -> Option<&'static str> {
    match backend {
        QwenBackendSelection::NcnnQwenInt8 => Some("qwen3-0.6b-int8/qwen3_decoder.ncnn.bin"),
        QwenBackendSelection::NcnnQwen35_2bInt8 => {
            Some("qwen3.5-2b-int8/qwen3.5_2b_decoder.ncnn.bin")
        }
        QwenBackendSelection::NcnnQwen35_4bInt8 => {
            Some("qwen3.5-4b-int8/qwen3.5_4b_decoder.ncnn.bin")
        }
        QwenBackendSelection::Auto
        | QwenBackendSelection::CoreMlQwenAne
        | QwenBackendSelection::CoreMlQwen3_4bAne => None,
    }
}

/// Returns `true` when the requested Linux `ncnn` ASR model bundle sentinel file exists under `models_root`.
pub fn is_linux_asr_model_installed(models_root: &Path, selection: AsrModelSelection) -> bool {
    match selection {
        AsrModelSelection::Auto => {
            is_linux_asr_model_installed(models_root, AsrModelSelection::NcnnSenseVoiceInt8)
                || is_linux_asr_model_installed(
                    models_root,
                    AsrModelSelection::NcnnZipformerBilingual,
                )
        }
        other => linux_asr_sentinel_relpath(other)
            .is_some_and(|rel| models_root.join(rel).is_file()),
    }
}

/// Returns `true` when the requested Linux `ncnn` Qwen SLM bundle sentinel file exists under `models_root`.
pub fn is_linux_qwen_backend_installed(
    models_root: &Path,
    backend: QwenBackendSelection,
) -> bool {
    match backend {
        QwenBackendSelection::Auto => preferred_auto_linux_qwen_backend(models_root).is_some(),
        other => linux_qwen_backend_sentinel_relpath(other)
            .is_some_and(|rel| models_root.join(rel).is_file()),
    }
}

/// Selects the latency-accuracy Pareto-optimal installed local `ncnn` Qwen SLM on Linux (`2B` > `4B` > `0.6B`).
pub fn preferred_auto_linux_qwen_backend(models_root: &Path) -> Option<QwenBackendSelection> {
    LINUX_QWEN_BACKEND_AUTO_PRIORITY
        .into_iter()
        .find(|&cand| is_linux_qwen_backend_installed(models_root, cand))
}

/// Lists all installed Linux `ncnn` ASR model slugs detected under `models_root`.
pub fn detect_installed_linux_asr_models(models_root: &Path) -> Vec<String> {
    LINUX_INSTALLED_ASR_MODELS
        .into_iter()
        .filter(|&sel| is_linux_asr_model_installed(models_root, sel))
        .map(|sel| sel.as_slug().to_owned())
        .collect()
}

/// Lists all installed Linux `ncnn` Qwen SLM backend slugs detected under `models_root`.
pub fn detect_installed_linux_qwen_backends(models_root: &Path) -> Vec<String> {
    LINUX_INSTALLED_QWEN_BACKENDS
        .into_iter()
        .filter(|&b| is_linux_qwen_backend_installed(models_root, b))
        .map(|b| b.as_slug().to_owned())
        .collect()
}

/// Builds a C99 bitmask `(1 << tag)` of installed Linux `ncnn` ASR models under `models_root`.
pub fn installed_linux_asr_bitmask(models_root: &Path) -> u32 {
    let mut mask = 0_u32;
    for sel in LINUX_INSTALLED_ASR_MODELS {
        if is_linux_asr_model_installed(models_root, sel) {
            mask |= 1_u32 << sel.discriminant_u32();
        }
    }
    mask
}

/// Builds a C99 bitmask `(1 << tag)` of installed Linux `ncnn` Qwen SLM backends under `models_root`.
pub fn installed_linux_qwen_bitmask(models_root: &Path) -> u32 {
    let mut mask = 0_u32;
    for backend in LINUX_INSTALLED_QWEN_BACKENDS {
        if is_linux_qwen_backend_installed(models_root, backend) {
            mask |= 1_u32 << backend.discriminant_u32();
        }
    }
    mask
}

fn ensure_private_dir(dir: &Path) -> VoxResult<()> {
    fs::create_dir_all(dir).map_err(|e| VoxError::ContextUnavailable {
        detail: format!("failed creating debug state dir '{}': {e}", dir.display()),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_bytes_atomic_private(target: &Path, bytes: &[u8]) -> VoxResult<()> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            ensure_private_dir(parent)?;
        }
    }
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("voxflow-state");
    let tmp_name = format!(".{file_name}.tmp.{pid}.{seq}");
    let tmp_path = target.with_file_name(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp_path, target)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(VoxError::ContextUnavailable {
            detail: format!("failed atomic write to '{}': {err}", target.display()),
        });
    }
    Ok(())
}

/// Loads persisted [`PipelineOverrideConfig`] from `path`, normalizing unsupported platform tags to `Auto`.
pub fn load_pipeline_overrides(path: &Path) -> PipelineOverrideConfig {
    let Ok(bytes) = fs::read(path) else {
        return PipelineOverrideConfig::default();
    };
    let Ok(mut cfg) = serde_json::from_slice::<PipelineOverrideConfig>(&bytes) else {
        return PipelineOverrideConfig::default();
    };
    if validate_linux_asr_model(cfg.asr_model).is_err() {
        cfg.asr_model = AsrModelSelection::Auto;
    }
    if validate_linux_qwen_backend(cfg.qwen_backend).is_err() {
        cfg.qwen_backend = QwenBackendSelection::Auto;
    }
    cfg
}

/// Atomically persists [`PipelineOverrideConfig`] to `path` with `0600` permissions.
pub fn save_pipeline_overrides_atomic(
    path: &Path,
    config: &PipelineOverrideConfig,
) -> VoxResult<()> {
    validate_linux_asr_model(config.asr_model)?;
    validate_linux_qwen_backend(config.qwen_backend)?;
    let mut json = serde_json::to_vec_pretty(config).map_err(|e| VoxError::InvalidValue {
        field: "pipeline_overrides_json",
        reason: e.to_string(),
    })?;
    json.push(b'\n');
    write_bytes_atomic_private(path, &json)
}

/// Single persisted non-secure utterance record in `debug_index.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugCaptureRecord {
    pub utterance_id: u64,
    pub captured_unix_ms: u64,
    pub source: AudioCaptureSourceKind,
    pub wav_filename: String,
    pub wav_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_bean_wav_filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_bean_wav_path: Option<String>,
    pub app_id: String,
    pub context_profile: AppContextProfile,
    pub rms_dbfs: f32,
    pub duration_ms: u64,
    pub asr_model: AsrModelSelection,
    pub qwen_mode: QwenPolishMode,
    #[serde(default)]
    pub qwen_backend: QwenBackendSelection,
    pub polish_tier: PolishTierUsed,
    pub raw_transcript: String,
    pub polished_transcript: String,
    pub asr_latency_ms: u64,
    pub polish_latency_ms: u64,
    pub latency_ms: u64,
    #[serde(default)]
    pub expected_transcript: String,
    #[serde(default)]
    pub error_tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_case_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hf_dataset_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_chart_html_path: Option<String>,
    #[serde(default)]
    pub eval_cells: Vec<EvalMatrixCellResult>,
}

/// Structured live or offline `--debug-status` telemetry payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugStatusSummary {
    pub version: String,
    pub socket_path: String,
    pub daemon_running: bool,
    pub overrides_path: String,
    pub capture_dir: String,
    pub overrides: PipelineOverrideConfig,
    pub qwen_model_installed: bool,
    #[serde(default)]
    pub installed_asr_models: Vec<String>,
    #[serde(default)]
    pub installed_qwen_backends: Vec<String>,
    pub session_state: String,
    pub live_rms_dbfs: f32,
    pub secure_field_active: bool,
    pub audio_backend: String,
    pub hud_backend: String,
    pub capabilities: HardwareCapabilities,
    pub profile: RuntimeProfile,
    pub bean: BeanStatusSummary,
    #[serde(default)]
    pub bean_debug_stats: BeanStreamDebugStats,
    pub recent_captures: Vec<DebugCaptureRecord>,
}

/// Sealed non-secure utterance produced only when Password Shield was inactive throughout the session.
#[derive(Debug, Clone)]
pub struct CompletedDebugUtterance {
    source: AudioCaptureSourceKind,
    app_id: String,
    context_profile: AppContextProfile,
    samples_16k: Vec<f32>,
    asr_model: AsrModelSelection,
    qwen_mode: QwenPolishMode,
    qwen_backend: QwenBackendSelection,
    polish_tier: PolishTierUsed,
    raw_transcript: String,
    polished_transcript: String,
    asr_latency_ms: u64,
    polish_latency_ms: u64,
}

#[derive(Debug, Clone)]
enum TapLifecycle {
    Disarmed,
    ShieldedSecure,
    Capturing {
        source: AudioCaptureSourceKind,
        app_id: String,
        context_profile: AppContextProfile,
        samples_16k: Vec<f32>,
    },
    AsrSealed {
        source: AudioCaptureSourceKind,
        app_id: String,
        context_profile: AppContextProfile,
        samples_16k: Vec<f32>,
        asr_model: AsrModelSelection,
        raw_transcript: String,
        asr_latency_ms: u64,
    },
    ReadyToPersist(CompletedDebugUtterance),
}

/// Domain statechart tapping conditioned `16 kHz` ASR audio and transcripts while enforcing Password Shield.
#[derive(Debug)]
pub struct UtteranceCaptureTap {
    phase: TapLifecycle,
}

impl Default for UtteranceCaptureTap {
    fn default() -> Self {
        Self::new()
    }
}

impl UtteranceCaptureTap {
    pub const fn new() -> Self {
        Self {
            phase: TapLifecycle::Disarmed,
        }
    }

    pub fn arm_session(
        &mut self,
        source: AudioCaptureSourceKind,
        app_id: String,
        context_profile: AppContextProfile,
        is_secure_field: bool,
    ) {
        if is_secure_field {
            self.phase = TapLifecycle::ShieldedSecure;
        } else {
            let resolved_app = if app_id.trim().is_empty() {
                "unknown".to_owned()
            } else {
                app_id
            };
            self.phase = TapLifecycle::Capturing {
                source,
                app_id: resolved_app,
                context_profile,
                samples_16k: Vec::with_capacity(16_000 * 8),
            };
        }
    }

    /// Updates the audio source tag on an active non-secure capture (for example when Anker Bean BLE takes ownership).
    pub fn set_source(&mut self, new_source: AudioCaptureSourceKind) {
        match &mut self.phase {
            TapLifecycle::Capturing { source, .. } | TapLifecycle::AsrSealed { source, .. } => {
                *source = new_source;
            }
            TapLifecycle::ReadyToPersist(done) => {
                done.source = new_source;
            }
            TapLifecycle::Disarmed | TapLifecycle::ShieldedSecure => {}
        }
    }

    /// Returns `true` when the active session is locked under Password Shield.
    pub const fn is_shielded(&self) -> bool {
        matches!(self.phase, TapLifecycle::ShieldedSecure)
    }

    /// Clears in-progress PCM samples on stream reset without disarming the session metadata.
    pub fn on_stream_reset(&mut self) {
        if let TapLifecycle::Capturing { samples_16k, .. } = &mut self.phase {
            samples_16k.clear();
        }
    }

    /// Drops any buffered audio and resets the tap without persisting to disk.
    pub fn disarm(&mut self) {
        self.phase = TapLifecycle::Disarmed;
    }

    /// Appends `pcm_f32` resampled to `16 kHz` when actively capturing a non-secure session.
    pub fn push_pcm(&mut self, pcm_f32: &[f32], sample_rate: SampleRateHz) {
        let TapLifecycle::Capturing { samples_16k, .. } = &mut self.phase else {
            return;
        };
        if pcm_f32.is_empty() || samples_16k.len() >= MAX_CAPTURE_SAMPLES_16K {
            return;
        }
        let rem = MAX_CAPTURE_SAMPLES_16K - samples_16k.len();
        if sample_rate == SampleRateHz::PCM_16KHZ {
            let take = pcm_f32.len().min(rem);
            samples_16k.extend_from_slice(&pcm_f32[..take]);
        } else {
            let resampled = resample_to_16k_mono(pcm_f32, sample_rate);
            let take = resampled.len().min(rem);
            samples_16k.extend_from_slice(&resampled[..take]);
        }
    }

    /// Seals the ASR stage output and decode latency for the current non-secure utterance.
    pub fn seal_asr(
        &mut self,
        asr_model: AsrModelSelection,
        raw_transcript: String,
        asr_latency_ms: u64,
    ) {
        let prev = std::mem::replace(&mut self.phase, TapLifecycle::Disarmed);
        self.phase = match prev {
            TapLifecycle::ShieldedSecure => TapLifecycle::ShieldedSecure,
            TapLifecycle::Capturing {
                source,
                app_id,
                context_profile,
                samples_16k,
            } => {
                if samples_16k.is_empty() {
                    TapLifecycle::Disarmed
                } else {
                    TapLifecycle::AsrSealed {
                        source,
                        app_id,
                        context_profile,
                        samples_16k,
                        asr_model,
                        raw_transcript,
                        asr_latency_ms,
                    }
                }
            }
            other => other,
        };
    }

    /// Seals the polish stage output, immediately engaging Password Shield if `is_secure_field` is true.
    pub fn seal_polish(
        &mut self,
        is_secure_field: bool,
        qwen_mode: QwenPolishMode,
        result: &PolishResult,
    ) {
        self.seal_polish_with_backend(
            is_secure_field,
            qwen_mode,
            QwenBackendSelection::Auto,
            result,
        );
    }

    /// Seals the polish stage output with the active [`QwenBackendSelection`], engaging Password Shield if `is_secure_field` is true.
    pub fn seal_polish_with_backend(
        &mut self,
        is_secure_field: bool,
        qwen_mode: QwenPolishMode,
        qwen_backend: QwenBackendSelection,
        result: &PolishResult,
    ) {
        if is_secure_field {
            self.phase = TapLifecycle::ShieldedSecure;
            return;
        }
        let prev = std::mem::replace(&mut self.phase, TapLifecycle::Disarmed);
        self.phase = match prev {
            TapLifecycle::ShieldedSecure => TapLifecycle::ShieldedSecure,
            TapLifecycle::AsrSealed {
                source,
                app_id,
                context_profile,
                samples_16k,
                asr_model,
                raw_transcript,
                asr_latency_ms,
            } => TapLifecycle::ReadyToPersist(CompletedDebugUtterance {
                source,
                app_id,
                context_profile,
                samples_16k,
                asr_model,
                qwen_mode,
                qwen_backend,
                polish_tier: result.tier_used,
                raw_transcript,
                polished_transcript: result.polished_text.clone(),
                asr_latency_ms,
                polish_latency_ms: result.latency.as_u64(),
            }),
            other => other,
        };
    }

    /// Extracts a completed non-secure utterance once capture and polish have settled.
    pub fn take_completed(
        &mut self,
        active_qwen_mode: QwenPolishMode,
    ) -> Option<CompletedDebugUtterance> {
        self.take_completed_with_backend(active_qwen_mode, QwenBackendSelection::Auto)
    }

    /// Extracts a completed non-secure utterance recording `active_qwen_mode` and `active_qwen_backend`.
    pub fn take_completed_with_backend(
        &mut self,
        active_qwen_mode: QwenPolishMode,
        active_qwen_backend: QwenBackendSelection,
    ) -> Option<CompletedDebugUtterance> {
        let prev = std::mem::replace(&mut self.phase, TapLifecycle::Disarmed);
        match prev {
            TapLifecycle::ReadyToPersist(done) => Some(done),
            TapLifecycle::AsrSealed {
                source,
                app_id,
                context_profile,
                samples_16k,
                asr_model,
                raw_transcript,
                asr_latency_ms,
            } => Some(CompletedDebugUtterance {
                source,
                app_id,
                context_profile,
                samples_16k,
                asr_model,
                qwen_mode: active_qwen_mode,
                qwen_backend: active_qwen_backend,
                polish_tier: PolishTierUsed::BypassPassthrough,
                raw_transcript,
                polished_transcript: String::new(),
                asr_latency_ms,
                polish_latency_ms: 0,
            }),
            TapLifecycle::ShieldedSecure => None,
            TapLifecycle::Disarmed => None,
            capturing @ TapLifecycle::Capturing { .. } => {
                self.phase = capturing;
                None
            }
        }
    }
}

fn resample_to_16k_mono(pcm: &[f32], src_rate: SampleRateHz) -> Vec<f32> {
    if pcm.is_empty() {
        return Vec::new();
    }
    let src_hz = src_rate.as_u32();
    if src_hz == 16_000 {
        return pcm.to_vec();
    }
    let ratio = 16_000.0_f64 / f64::from(src_hz);
    let out_len = ((pcm.len() as f64) * ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = (i as f64) / ratio;
        let idx0 = (src_pos as usize).min(pcm.len() - 1);
        let idx1 = (idx0 + 1).min(pcm.len() - 1);
        let frac = (src_pos - idx0 as f64) as f32;
        out.push(pcm[idx0] * (1.0 - frac) + pcm[idx1] * frac);
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedDebugIndex {
    #[serde(default = "default_next_utterance_id")]
    next_utterance_id: u64,
    #[serde(default)]
    records: Vec<DebugCaptureRecord>,
}

const fn default_next_utterance_id() -> u64 {
    1
}

impl Default for PersistedDebugIndex {
    fn default() -> Self {
        Self {
            next_utterance_id: 1,
            records: Vec::new(),
        }
    }
}

/// Bounded 20-utterance `16 kHz` PCM16 `.wav` + `debug_index.json` ring store.
#[derive(Debug)]
pub struct DebugCaptureStore {
    capture_dir: PathBuf,
    index_path: PathBuf,
    next_utterance_id: u64,
    records: Vec<DebugCaptureRecord>,
    revision: u64,
}

impl DebugCaptureStore {
    /// Opens or initializes the bounded debug capture ring inside `capture_dir`.
    pub fn open(capture_dir: PathBuf) -> Self {
        let index_path = capture_dir.join("debug_index.json");
        let loaded = fs::read(&index_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<PersistedDebugIndex>(&b).ok())
            .unwrap_or_default();

        let max_seen = loaded
            .records
            .iter()
            .map(|r| r.utterance_id)
            .max()
            .unwrap_or(0);
        let next_utterance_id = loaded.next_utterance_id.max(max_seen.saturating_add(1)).max(1);

        let mut store = Self {
            capture_dir,
            index_path,
            next_utterance_id,
            records: loaded.records,
            revision: 1,
        };
        if store.records.len() > MAX_DEBUG_CAPTURES {
            store.evict_overflow();
            let _ = store.save_index_atomic();
        }
        store
    }

    pub fn capture_dir(&self) -> &Path {
        &self.capture_dir
    }

    pub fn records(&self) -> &[DebugCaptureRecord] {
        &self.records
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Writes `16 kHz` PCM16 `.wav` (`utt-<id>-bean.wav` or `utt-<id>-mic.wav`), evicts beyond 20, and updates `debug_index.json`.
    pub fn record_completed(
        &mut self,
        done: CompletedDebugUtterance,
    ) -> VoxResult<DebugCaptureRecord> {
        self.record_completed_with_raw_bean(done, &[])
    }

    /// Writes conditioned `.wav` plus optional unconditioned Anker Bean raw Opus `.wav` (`utt-<id>-bean-raw.wav`).
    pub fn record_completed_with_raw_bean(
        &mut self,
        done: CompletedDebugUtterance,
        raw_bean_pcm_16k: &[f32],
    ) -> VoxResult<DebugCaptureRecord> {
        ensure_private_dir(&self.capture_dir)?;

        let id = self.next_utterance_id;
        self.next_utterance_id = self.next_utterance_id.saturating_add(1);

        let suffix = match done.source {
            AudioCaptureSourceKind::AnkerBeanBle => "bean",
            AudioCaptureSourceKind::LocalMicrophone => "mic",
            AudioCaptureSourceKind::ReplayWav => "mic",
        };
        let pipeline_filename = format!("utt-{id}-{suffix}.wav");
        let pipeline_full_path = self.capture_dir.join(&pipeline_filename);

        let wav_bytes = encode_wav_bytes(
            &done.samples_16k,
            SampleRateHz::PCM_16KHZ,
            1,
            WavSampleFormat::Pcm16Le,
        )?;
        write_bytes_atomic_private(&pipeline_full_path, &wav_bytes)?;

        let (raw_bean_wav_filename, raw_bean_wav_path) =
            if done.source == AudioCaptureSourceKind::AnkerBeanBle && !raw_bean_pcm_16k.is_empty() {
                let raw_name = format!("utt-{id}-bean-raw.wav");
                let raw_full = self.capture_dir.join(&raw_name);
                let raw_bytes = encode_wav_bytes(
                    raw_bean_pcm_16k,
                    SampleRateHz::PCM_16KHZ,
                    1,
                    WavSampleFormat::Pcm16Le,
                )?;
                write_bytes_atomic_private(&raw_full, &raw_bytes)?;
                (Some(raw_name), Some(raw_full.display().to_string()))
            } else {
                (None, None)
            };

        let rms_dbfs = Decibels::from_rms(compute_rms(&done.samples_16k)).as_f32();
        let duration_ms = (done.samples_16k.len() as u64).saturating_mul(1_000) / 16_000;
        let captured_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let latency_ms = done.asr_latency_ms.saturating_add(done.polish_latency_ms);

        let record = DebugCaptureRecord {
            utterance_id: id,
            captured_unix_ms,
            source: done.source,
            wav_filename: pipeline_filename,
            wav_path: pipeline_full_path.display().to_string(),
            raw_bean_wav_filename,
            raw_bean_wav_path,
            app_id: done.app_id,
            context_profile: done.context_profile,
            rms_dbfs,
            duration_ms,
            asr_model: done.asr_model,
            qwen_mode: done.qwen_mode,
            qwen_backend: done.qwen_backend,
            polish_tier: done.polish_tier,
            raw_transcript: done.raw_transcript,
            polished_transcript: done.polished_transcript,
            asr_latency_ms: done.asr_latency_ms,
            polish_latency_ms: done.polish_latency_ms,
            latency_ms,
            expected_transcript: String::new(),
            error_tags: Vec::new(),
            saved_case_dir: None,
            hf_dataset_url: None,
            last_chart_html_path: None,
            eval_cells: Vec::new(),
        };

        self.records.insert(0, record.clone());
        self.evict_overflow();
        self.reconcile_orphan_wavs();
        self.save_index_atomic()?;
        self.revision = self.revision.saturating_add(1);
        Ok(record)
    }

    /// Reloads `debug_index.json` from disk after an external CLI update and increments `revision`.
    pub fn reload_from_disk(&mut self) {
        if let Ok(bytes) = fs::read(&self.index_path) {
            if let Ok(loaded) = serde_json::from_slice::<PersistedDebugIndex>(&bytes) {
                let max_seen = loaded
                    .records
                    .iter()
                    .map(|r| r.utterance_id)
                    .max()
                    .unwrap_or(0);
                self.next_utterance_id =
                    loaded.next_utterance_id.max(max_seen.saturating_add(1)).max(1);
                self.records = loaded.records;
                self.revision = self.revision.saturating_add(1);
            }
        }
    }

    /// Looks up a persisted [`DebugCaptureRecord`] by `utterance_id`.
    pub fn find_record(&self, utterance_id: u64) -> Option<&DebugCaptureRecord> {
        self.records.iter().find(|r| r.utterance_id == utterance_id)
    }

    /// Matches a `.wav` path against `wav_path` or `raw_bean_wav_path` in the capture ring.
    pub fn find_utterance_id_for_wav(&self, wav_path: &Path) -> Option<u64> {
        let cand_canon = fs::canonicalize(wav_path).ok();
        let cand_str = wav_path.display().to_string();
        for rec in &self.records {
            if rec.wav_path == cand_str
                || rec.raw_bean_wav_path.as_deref() == Some(cand_str.as_str())
            {
                return Some(rec.utterance_id);
            }
            if let Some(ref c) = cand_canon {
                if fs::canonicalize(&rec.wav_path).ok().as_ref() == Some(c) {
                    return Some(rec.utterance_id);
                }
                if let Some(ref raw_p) = rec.raw_bean_wav_path {
                    if fs::canonicalize(raw_p).ok().as_ref() == Some(c) {
                        return Some(rec.utterance_id);
                    }
                }
            }
        }
        None
    }

    /// Persists multi-model evaluation cells, optional ground-truth reference, and Pareto chart path onto `utterance_id`.
    pub fn update_eval_results(
        &mut self,
        utterance_id: u64,
        expected_transcript: Option<&str>,
        chart_html_path: Option<&Path>,
        eval_cells: Vec<EvalMatrixCellResult>,
    ) -> VoxResult<Option<DebugCaptureRecord>> {
        let Some(rec) = self
            .records
            .iter_mut()
            .find(|r| r.utterance_id == utterance_id)
        else {
            return Ok(None);
        };
        if let Some(exp) = expected_transcript {
            rec.expected_transcript = exp.trim().to_owned();
        }
        if let Some(html) = chart_html_path {
            rec.last_chart_html_path = Some(html.display().to_string());
        }
        rec.eval_cells = eval_cells;
        let updated = rec.clone();
        self.save_index_atomic()?;
        self.revision = self.revision.saturating_add(1);
        Ok(Some(updated))
    }

    /// Persists feedback triage metadata (`expected_transcript`, `error_tags`, `saved_case_dir`, `hf_dataset_url`) onto `utterance_id`.
    pub fn update_feedback_metadata(
        &mut self,
        utterance_id: u64,
        expected_transcript: Option<&str>,
        error_tags: Option<Vec<String>>,
        saved_case_dir: Option<String>,
        hf_dataset_url: Option<String>,
    ) -> VoxResult<Option<DebugCaptureRecord>> {
        let Some(rec) = self
            .records
            .iter_mut()
            .find(|r| r.utterance_id == utterance_id)
        else {
            return Ok(None);
        };
        if let Some(exp) = expected_transcript {
            let trimmed = exp.trim();
            rec.expected_transcript = trimmed.to_owned();
            if !trimmed.is_empty() {
                for cell in &mut rec.eval_cells {
                    cell.metrics = Some(score_pipeline_utterance(
                        &cell.raw_transcript,
                        &cell.polished_transcript,
                        trimmed,
                        None,
                    ));
                }
            }
        }
        if let Some(tags) = error_tags {
            rec.error_tags = tags;
        }
        if let Some(dir) = saved_case_dir {
            rec.saved_case_dir = Some(dir);
        }
        if let Some(url) = hf_dataset_url {
            rec.hf_dataset_url = Some(url);
        }
        let updated = rec.clone();
        self.save_index_atomic()?;
        self.revision = self.revision.saturating_add(1);
        Ok(Some(updated))
    }

    /// Deletes all captured `.wav` files and resets `debug_index.json` to an empty ring.
    pub fn clear_all(&mut self) -> VoxResult<()> {
        for rec in self.records.drain(..) {
            let _ = fs::remove_file(&rec.wav_path);
            if let Some(ref raw_path) = rec.raw_bean_wav_path {
                let _ = fs::remove_file(raw_path);
            }
            let pipeline_candidate = self
                .capture_dir
                .join(format!("utt-{}-bean.wav", rec.utterance_id));
            let _ = fs::remove_file(pipeline_candidate);
        }
        self.reconcile_orphan_wavs();
        if self.capture_dir.is_dir() {
            self.save_index_atomic()?;
        }
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    fn evict_overflow(&mut self) {
        while self.records.len() > MAX_DEBUG_CAPTURES {
            if let Some(evicted) = self.records.pop() {
                let _ = fs::remove_file(&evicted.wav_path);
                let fallback = self.capture_dir.join(&evicted.wav_filename);
                let _ = fs::remove_file(fallback);
                if let Some(ref raw_path) = evicted.raw_bean_wav_path {
                    let _ = fs::remove_file(raw_path);
                }
                let bean_pipe = self
                    .capture_dir
                    .join(format!("utt-{}-bean.wav", evicted.utterance_id));
                let _ = fs::remove_file(bean_pipe);
            }
        }
    }

    fn reconcile_orphan_wavs(&self) {
        let Ok(entries) = fs::read_dir(&self.capture_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str.starts_with("utt-") && name_str.ends_with(".wav") {
                let referenced = self.records.iter().any(|r| {
                    r.wav_filename == name_str
                        || r.raw_bean_wav_filename.as_deref() == Some(name_str)
                        || format!("utt-{}-bean.wav", r.utterance_id) == name_str
                });
                if !referenced {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    fn save_index_atomic(&self) -> VoxResult<()> {
        let persisted = PersistedDebugIndex {
            next_utterance_id: self.next_utterance_id,
            records: self.records.clone(),
        };
        let mut json = serde_json::to_vec_pretty(&persisted).map_err(|e| VoxError::InvalidValue {
            field: "debug_index_json",
            reason: e.to_string(),
        })?;
        json.push(b'\n');
        write_bytes_atomic_private(&self.index_path, &json)
    }
}

/// Builds an [`NcnnSpeechEngine`] matching the requested [`AsrModelSelection`].
pub fn build_ncnn_speech_for_selection(
    profile: RuntimeProfile,
    bundles: &ModelBundlePaths,
    selection: AsrModelSelection,
) -> VoxResult<NcnnSpeechEngine> {
    let valid = validate_linux_asr_model(selection)?;
    match valid {
        AsrModelSelection::Auto => NcnnSpeechEngine::from_bundle(profile, bundles),
        AsrModelSelection::NcnnSenseVoiceInt8 => {
            NcnnSpeechEngine::sense_voice_only(profile, bundles)
        }
        AsrModelSelection::NcnnZipformerBilingual => {
            NcnnSpeechEngine::zipformer_only(profile, bundles)
        }
        AsrModelSelection::NcnnQwen3Asr0_6bInt8 | AsrModelSelection::NcnnQwen3Asr1_7bInt8 => {
            if !is_linux_asr_model_installed(&bundles.models_root, valid) {
                let subdir = valid.ncnn_bundle_subdir().unwrap_or(valid.as_slug());
                return Err(VoxError::ModelLoad {
                    model_id: subdir.to_owned(),
                    detail: format!(
                        "optional ASR bundle '{subdir}' is not installed under '{}'; run: voxflow-linux-daemon --download-model {subdir}",
                        bundles.models_root.display()
                    ),
                });
            }
            let mut eng = NcnnSpeechEngine::from_bundle(profile, bundles)?;
            eng.set_model_selection(valid)?;
            Ok(eng)
        }
        AsrModelSelection::CoreMlSenseVoiceAne | AsrModelSelection::AppleOnDeviceSpeech => {
            unreachable!("validated Linux ASR selection")
        }
    }
}

/// Live runtime controller owning the active `ncnn` speech engine and hotword state.
pub struct LinuxSpeechController {
    profile: RuntimeProfile,
    bundles: ModelBundlePaths,
    active_model: AsrModelSelection,
    engine: NcnnSpeechEngine,
    hotwords: Vec<LexiconEntry>,
}

impl LinuxSpeechController {
    pub fn new(
        profile: RuntimeProfile,
        bundles: ModelBundlePaths,
        initial_model: AsrModelSelection,
    ) -> VoxResult<Self> {
        let valid = validate_linux_asr_model(initial_model).unwrap_or(AsrModelSelection::Auto);
        let (engine, active_model) =
            match build_ncnn_speech_for_selection(profile.clone(), &bundles, valid) {
                Ok(eng) => (eng, valid),
                Err(_) if valid != AsrModelSelection::Auto => (
                    build_ncnn_speech_for_selection(
                        profile.clone(),
                        &bundles,
                        AsrModelSelection::Auto,
                    )?,
                    AsrModelSelection::Auto,
                ),
                Err(err) => return Err(err),
            };
        Ok(Self {
            profile,
            bundles,
            active_model,
            engine,
            hotwords: Vec::new(),
        })
    }

    pub const fn active_model(&self) -> AsrModelSelection {
        self.active_model
    }

    /// Hot-swaps the underlying `ncnn` recognizer and re-applies active user hotwords.
    pub fn set_asr_model(&mut self, selection: AsrModelSelection) -> VoxResult<AsrModelSelection> {
        let valid = validate_linux_asr_model(selection)?;
        if self.active_model == valid {
            return Ok(valid);
        }
        let mut next_engine =
            build_ncnn_speech_for_selection(self.profile.clone(), &self.bundles, valid)?;
        if !self.hotwords.is_empty() {
            next_engine.set_hotwords(&self.hotwords)?;
        }
        self.engine = next_engine;
        self.active_model = valid;
        Ok(valid)
    }
}

/// [`SpeechEngine`] adapter enabling live ASR model switching and Password-Shield-gated WAV capture.
pub struct ConfigurableLinuxSpeechEngine {
    controller: Arc<Mutex<LinuxSpeechController>>,
    tap: Arc<Mutex<UtteranceCaptureTap>>,
}

impl ConfigurableLinuxSpeechEngine {
    pub fn new(
        controller: Arc<Mutex<LinuxSpeechController>>,
        tap: Arc<Mutex<UtteranceCaptureTap>>,
    ) -> Self {
        Self { controller, tap }
    }
}

impl SpeechEngine for ConfigurableLinuxSpeechEngine {
    fn set_hotwords(&mut self, entries: &[LexiconEntry]) -> VoxResult<()> {
        let mut ctrl = self
            .controller
            .lock()
            .expect("speech controller mutex poisoned");
        ctrl.hotwords = entries.to_vec();
        ctrl.engine.set_hotwords(entries)
    }

    fn reset_stream(&mut self) -> VoxResult<()> {
        if let Ok(mut tap) = self.tap.lock() {
            tap.on_stream_reset();
        }
        let mut ctrl = self
            .controller
            .lock()
            .expect("speech controller mutex poisoned");
        ctrl.engine.reset_stream()
    }

    fn push_audio(
        &mut self,
        pcm_f32: &[f32],
        sample_rate: SampleRateHz,
    ) -> VoxResult<Option<RawTranscript>> {
        if let Ok(mut tap) = self.tap.lock() {
            tap.push_pcm(pcm_f32, sample_rate);
        }
        let mut ctrl = self
            .controller
            .lock()
            .expect("speech controller mutex poisoned");
        ctrl.engine.push_audio(pcm_f32, sample_rate)
    }

    fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
        let t0 = Instant::now();
        let (transcript, active_model) = {
            let mut ctrl = self
                .controller
                .lock()
                .expect("speech controller mutex poisoned");
            let model = ctrl.active_model;
            let tx = ctrl.engine.finish_utterance()?;
            (tx, model)
        };
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        if let Ok(mut tap) = self.tap.lock() {
            tap.seal_asr(active_model, transcript.text.clone(), elapsed_ms);
        }
        Ok(transcript)
    }
}

fn build_ncnn_slm_rewriter(model_dir: PathBuf, profile: &RuntimeProfile) -> Arc<NcnnSlmRewriter> {
    fn make_with_opt<T: Default>(
        ctor: fn(PathBuf, T) -> NcnnSlmRewriter,
        configure: impl FnOnce(&mut T),
        dir: PathBuf,
    ) -> NcnnSlmRewriter {
        let mut opt = T::default();
        configure(&mut opt);
        ctor(dir, opt)
    }
    Arc::new(make_with_opt(
        NcnnSlmRewriter::new,
        |opt| {
            opt.num_threads = profile.batch_threads.max(1);
            opt.use_vulkan_compute = false;
            opt.use_int8_inference = profile.use_int8_inference;
            opt.use_mapped_model_loading = profile.use_mapped_model_loading;
        },
        model_dir,
    ))
}

struct PriorityChainSlmRewriter {
    candidates: Vec<Arc<NcnnSlmRewriter>>,
}

impl Tier3SlmRewriter for PriorityChainSlmRewriter {
    fn rewrite_selection(
        &self,
        selected_text: &str,
        spoken_instruction: &str,
        locale: &str,
        budget_ms: u64,
    ) -> Option<String> {
        for cand in &self.candidates {
            if let Some(out) =
                cand.rewrite_selection(selected_text, spoken_instruction, locale, budget_ms)
            {
                return Some(out);
            }
        }
        None
    }

    fn polish_dictation(
        &self,
        profile_tag: u32,
        raw_transcript: &str,
        locale: &str,
        budget_ms: u64,
    ) -> Option<String> {
        for cand in &self.candidates {
            if let Some(out) = cand.polish_dictation(profile_tag, raw_transcript, locale, budget_ms)
            {
                return Some(out);
            }
        }
        None
    }
}

/// Live runtime controller owning the active `ncnn` Qwen SLM backend (`0.6B`, `3.5-2B`, `3.5-4B`, or `Auto`) and `FastPolishEngine`.
pub struct LinuxPolishController {
    profile: Option<RuntimeProfile>,
    models_root: Option<PathBuf>,
    requested_backend: QwenBackendSelection,
    resolved_backend: Option<QwenBackendSelection>,
    bound_disk_mask: u32,
    auto_engine: FastPolishEngine,
    deterministic_engine: FastPolishEngine,
    slm_rewriter: Option<Arc<dyn Tier3SlmRewriter>>,
    cached_rewriters: HashMap<QwenBackendSelection, Arc<NcnnSlmRewriter>>,
    custom_hook_pinned: bool,
}

impl LinuxPolishController {
    /// Initializes a Linux polish controller bound to `models_root` and `initial_backend`.
    pub fn new(
        profile: RuntimeProfile,
        models_root: PathBuf,
        initial_backend: QwenBackendSelection,
    ) -> Self {
        let valid = validate_linux_qwen_backend(initial_backend).unwrap_or(QwenBackendSelection::Auto);
        let mut ctrl = Self {
            profile: Some(profile),
            models_root: Some(models_root),
            requested_backend: valid,
            resolved_backend: None,
            bound_disk_mask: u32::MAX,
            auto_engine: FastPolishEngine::new(),
            deterministic_engine: FastPolishEngine::new(),
            slm_rewriter: None,
            cached_rewriters: HashMap::new(),
            custom_hook_pinned: false,
        };
        ctrl.rebind_for_current_disk_state(true);
        ctrl
    }

    fn with_custom_hook(slm_rewriter: Option<Arc<dyn Tier3SlmRewriter>>) -> Self {
        let auto_engine = match &slm_rewriter {
            Some(hook) => FastPolishEngine::with_slm_hook(Arc::clone(hook)),
            None => FastPolishEngine::new(),
        };
        let resolved_backend = slm_rewriter.as_ref().map(|_| QwenBackendSelection::NcnnQwenInt8);
        Self {
            profile: None,
            models_root: None,
            requested_backend: QwenBackendSelection::Auto,
            resolved_backend,
            bound_disk_mask: 0,
            auto_engine,
            deterministic_engine: FastPolishEngine::new(),
            slm_rewriter,
            cached_rewriters: HashMap::new(),
            custom_hook_pinned: true,
        }
    }

    pub const fn requested_backend(&self) -> QwenBackendSelection {
        self.requested_backend
    }

    pub const fn resolved_backend(&self) -> Option<QwenBackendSelection> {
        self.resolved_backend
    }

    pub fn has_qwen_model(&mut self) -> bool {
        self.rebind_for_current_disk_state(false);
        self.slm_rewriter.is_some()
    }

    /// Dynamically switches the active Linux `ncnn` Qwen SLM backend and rebinds `FastPolishEngine`.
    pub fn set_qwen_backend(
        &mut self,
        selection: QwenBackendSelection,
    ) -> VoxResult<QwenBackendSelection> {
        let valid = validate_linux_qwen_backend(selection)?;
        self.requested_backend = valid;
        self.rebind_for_current_disk_state(true);
        Ok(valid)
    }

    fn get_or_create_rewriter(
        &mut self,
        backend: QwenBackendSelection,
    ) -> Option<Arc<NcnnSlmRewriter>> {
        if let Some(existing) = self.cached_rewriters.get(&backend) {
            return Some(Arc::clone(existing));
        }
        let subdir = backend.ncnn_bundle_subdir()?;
        let root = self.models_root.as_ref()?;
        let profile = self.profile.as_ref()?;
        let created = build_ncnn_slm_rewriter(root.join(subdir), profile);
        self.cached_rewriters.insert(backend, Arc::clone(&created));
        Some(created)
    }

    fn rebind_for_current_disk_state(&mut self, force: bool) {
        if self.custom_hook_pinned {
            return;
        }
        let Some(root) = self.models_root.clone() else {
            return;
        };
        let disk_mask = installed_linux_qwen_bitmask(&root);
        if !force && disk_mask == self.bound_disk_mask {
            return;
        }
        self.bound_disk_mask = disk_mask;

        match self.requested_backend {
            QwenBackendSelection::Auto => {
                let installed: Vec<QwenBackendSelection> = LINUX_QWEN_BACKEND_AUTO_PRIORITY
                    .into_iter()
                    .filter(|&cand| is_linux_qwen_backend_installed(&root, cand))
                    .collect();
                self.resolved_backend = installed.first().copied();
                let mut chain = Vec::with_capacity(installed.len());
                for cand in installed {
                    if let Some(rw) = self.get_or_create_rewriter(cand) {
                        chain.push(rw);
                    }
                }
                if chain.is_empty() {
                    self.slm_rewriter = None;
                    self.auto_engine = FastPolishEngine::new();
                } else if chain.len() == 1 {
                    let single: Arc<dyn Tier3SlmRewriter> =
                        chain.into_iter().next().expect("len == 1");
                    self.auto_engine = FastPolishEngine::with_slm_hook(Arc::clone(&single));
                    self.slm_rewriter = Some(single);
                } else {
                    let chained: Arc<dyn Tier3SlmRewriter> =
                        Arc::new(PriorityChainSlmRewriter { candidates: chain });
                    self.auto_engine = FastPolishEngine::with_slm_hook(Arc::clone(&chained));
                    self.slm_rewriter = Some(chained);
                }
            }
            explicit => {
                if is_linux_qwen_backend_installed(&root, explicit) {
                    if let Some(rw) = self.get_or_create_rewriter(explicit) {
                        let hook: Arc<dyn Tier3SlmRewriter> = rw;
                        self.resolved_backend = Some(explicit);
                        self.auto_engine = FastPolishEngine::with_slm_hook(Arc::clone(&hook));
                        self.slm_rewriter = Some(hook);
                        return;
                    }
                }
                self.resolved_backend = None;
                self.slm_rewriter = None;
                self.auto_engine = FastPolishEngine::new();
            }
        }
    }
}

/// [`PolishBackend`] wrapper supporting live switching across `QwenPolishMode` and `QwenBackendSelection`.
#[derive(Clone)]
pub struct ConfigurableLinuxPolishBackend {
    mode: Arc<Mutex<QwenPolishMode>>,
    controller: Arc<Mutex<LinuxPolishController>>,
    tap: Option<Arc<Mutex<UtteranceCaptureTap>>>,
}

impl ConfigurableLinuxPolishBackend {
    /// Builds a configurable Linux polish backend auto-picking `2B` > `4B` > `0.6B` under `models_root`.
    pub fn from_profile_and_bundle(
        profile: &RuntimeProfile,
        bundles: &ModelBundlePaths,
        mode: Arc<Mutex<QwenPolishMode>>,
        tap: Option<Arc<Mutex<UtteranceCaptureTap>>>,
    ) -> Self {
        Self::from_profile_bundle_and_backend(
            profile,
            bundles,
            mode,
            QwenBackendSelection::Auto,
            tap,
        )
    }

    /// Builds a configurable Linux polish backend initialized with `initial_backend`.
    pub fn from_profile_bundle_and_backend(
        profile: &RuntimeProfile,
        bundles: &ModelBundlePaths,
        mode: Arc<Mutex<QwenPolishMode>>,
        initial_backend: QwenBackendSelection,
        tap: Option<Arc<Mutex<UtteranceCaptureTap>>>,
    ) -> Self {
        let ctrl = LinuxPolishController::new(
            profile.clone(),
            bundles.models_root.clone(),
            initial_backend,
        );
        Self {
            mode,
            controller: Arc::new(Mutex::new(ctrl)),
            tap,
        }
    }

    /// Builds a configurable Linux polish backend with an explicit [`Tier3SlmRewriter`] hook.
    pub fn with_slm_rewriter(
        mode: Arc<Mutex<QwenPolishMode>>,
        slm_rewriter: Option<Arc<dyn Tier3SlmRewriter>>,
        tap: Option<Arc<Mutex<UtteranceCaptureTap>>>,
    ) -> Self {
        Self {
            mode,
            controller: Arc::new(Mutex::new(LinuxPolishController::with_custom_hook(
                slm_rewriter,
            ))),
            tap,
        }
    }

    pub fn has_qwen_model(&self) -> bool {
        self.controller
            .lock()
            .expect("polish controller mutex poisoned")
            .has_qwen_model()
    }

    pub fn mode(&self) -> QwenPolishMode {
        *self.mode.lock().expect("qwen mode mutex poisoned")
    }

    pub fn set_mode(&self, next: QwenPolishMode) {
        *self.mode.lock().expect("qwen mode mutex poisoned") = next;
    }

    pub fn qwen_backend(&self) -> QwenBackendSelection {
        self.controller
            .lock()
            .expect("polish controller mutex poisoned")
            .requested_backend()
    }

    pub fn resolved_qwen_backend(&self) -> Option<QwenBackendSelection> {
        let mut ctrl = self
            .controller
            .lock()
            .expect("polish controller mutex poisoned");
        ctrl.rebind_for_current_disk_state(false);
        ctrl.resolved_backend()
    }

    pub fn set_qwen_backend(
        &self,
        selection: QwenBackendSelection,
    ) -> VoxResult<QwenBackendSelection> {
        self.controller
            .lock()
            .expect("polish controller mutex poisoned")
            .set_qwen_backend(selection)
    }

    fn snapshot_engines(
        &self,
    ) -> (
        QwenBackendSelection,
        Option<QwenBackendSelection>,
        FastPolishEngine,
        FastPolishEngine,
        Option<Arc<dyn Tier3SlmRewriter>>,
    ) {
        let mut ctrl = self
            .controller
            .lock()
            .expect("polish controller mutex poisoned");
        ctrl.rebind_for_current_disk_state(false);
        (
            ctrl.requested_backend,
            ctrl.resolved_backend,
            ctrl.auto_engine.clone(),
            ctrl.deterministic_engine.clone(),
            ctrl.slm_rewriter.clone(),
        )
    }

    fn polish_force_on(
        request: &PolishRequest,
        resolved_backend: Option<QwenBackendSelection>,
        auto_engine: &FastPolishEngine,
        deterministic_engine: &FastPolishEngine,
        slm_rewriter: Option<&dyn Tier3SlmRewriter>,
    ) -> VoxResult<PolishResult> {
        if request.surrounding.is_secure_field {
            return deterministic_engine.polish(request);
        }
        let Some(slm) = slm_rewriter else {
            return deterministic_engine.polish(request);
        };
        if matches!(
            request.profile,
            AppContextProfile::SelectedTextCommand { .. }
        ) {
            return auto_engine.polish(request);
        }

        let start = Instant::now();
        let clean_surrounding = voxflow_ctx::sanitize_surrounding_context(&request.surrounding);
        let script_variant = voxflow_ctx::infer_chinese_script(
            &clean_surrounding.locale,
            clean_surrounding.chinese_script,
        );

        let mut lexicon = UserLexicon::from_entries(request.lexicon.clone());
        for screen_name in &clean_surrounding.screen_names {
            if !screen_name.trim().is_empty() {
                lexicon.upsert_entry(LexiconEntry {
                    canonical: screen_name.trim().to_owned(),
                    aliases: Vec::new(),
                    phonetic_keys: Vec::new(),
                    pinyin_key: None,
                    boost_score: 1.75,
                    observation_count: 1,
                    source: LexiconSource::ActiveScreenEphemeral,
                });
            }
        }

        let pruned = prune_fillers_and_stutters(&request.raw.text, &clean_surrounding.locale);
        let (lex_snapped, applied_lexicon_terms) = lexicon.apply_to_text(&pruned.text);

        let code_synthesized =
            synthesize_code_and_cli_tokens(&lex_snapped, &request.profile, &clean_surrounding);
        let itn_applied = apply_inverse_text_normalization(&code_synthesized);
        let backtracked = resolve_self_corrections(&itn_applied);

        let tech_restored =
            restore_universal_technical_casing(&backtracked.text, &request.profile);
        let script_locked = enforce_chinese_script(&tech_restored, script_variant);
        let formatted = format_structure_and_punctuation(
            &script_locked,
            &request.profile,
            &clean_surrounding,
        );

        let safe_fallback = enforce_chinese_script(&lex_snapped, script_variant);
        let fast_report = SafetyValidator::validate(
            request,
            &script_locked,
            &formatted,
            &safe_fallback,
            backtracked.resolved_any,
        );

        let mut approved_text = fast_report.approved_text;
        let mut resolved_any_backtrack = backtracked.resolved_any;
        let mut tier_used = if backtracked.resolved_any {
            PolishTierUsed::Tier2NeuralEditTagger
        } else {
            PolishTierUsed::Tier1DeterministicAst
        };

        if !lex_snapped.trim().is_empty() {
            let min_budget = if resolved_backend
                .is_some_and(QwenBackendSelection::supports_homophone_correction)
            {
                6_000
            } else {
                1_800
            };
            let slm_budget_ms = request.budget.as_u64().max(min_budget);
            if let Some(slm_raw) = slm.polish_dictation(
                profile_to_slm_tag(&request.profile),
                &lex_snapped,
                &clean_surrounding.locale,
                slm_budget_ms,
            ) {
                let slm_clean = strip_meta_commentary(&slm_raw);
                if !slm_clean.is_empty() {
                    let slm_tech =
                        restore_universal_technical_casing(&slm_clean, &request.profile);
                    let slm_locked = enforce_chinese_script(&slm_tech, script_variant);
                    let slm_formatted = format_structure_and_punctuation(
                        &slm_locked,
                        &request.profile,
                        &clean_surrounding,
                    );
                    let slm_report = SafetyValidator::validate(
                        request,
                        &script_locked,
                        &slm_formatted,
                        &approved_text,
                        true,
                    );
                    approved_text = slm_report.approved_text;
                    tier_used = PolishTierUsed::Tier3SpeculativeSlm;
                    resolved_any_backtrack = true;
                }
            }
        }

        let elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(PolishResult {
            polished_text: approved_text,
            tier_used,
            latency: Millis::new(elapsed_ms),
            applied_lexicon_terms,
            stripped_filler_count: pruned.stripped_count,
            resolved_backtrack: resolved_any_backtrack,
        })
    }
}

impl PolishBackend for ConfigurableLinuxPolishBackend {
    fn polish(&self, request: &PolishRequest) -> VoxResult<PolishResult> {
        let active_mode = self.mode();
        let (
            requested_backend,
            resolved_backend,
            auto_engine,
            deterministic_engine,
            slm_rewriter,
        ) = self.snapshot_engines();
        let recorded_backend = match requested_backend {
            QwenBackendSelection::Auto => resolved_backend.unwrap_or(QwenBackendSelection::Auto),
            explicit => explicit,
        };

        let result = match active_mode {
            QwenPolishMode::BypassRaw => PolishResult {
                polished_text: request.raw.text.trim().to_owned(),
                tier_used: PolishTierUsed::BypassPassthrough,
                latency: Millis::ZERO,
                applied_lexicon_terms: Vec::new(),
                stripped_filler_count: 0,
                resolved_backtrack: false,
            },
            QwenPolishMode::OffDeterministicOnly => deterministic_engine.polish(request)?,
            QwenPolishMode::ForceOn => Self::polish_force_on(
                request,
                resolved_backend,
                &auto_engine,
                &deterministic_engine,
                slm_rewriter.as_deref(),
            )?,
            QwenPolishMode::Auto => {
                if request.surrounding.is_secure_field {
                    deterministic_engine.polish(request)?
                } else {
                    auto_engine.polish(request)?
                }
            }
        };

        if let Some(ref tap_arc) = self.tap {
            if let Ok(mut tap) = tap_arc.lock() {
                tap.seal_polish_with_backend(
                    request.surrounding.is_secure_field,
                    active_mode,
                    recorded_backend,
                    &result,
                );
            }
        }
        Ok(result)
    }
}

/// Quantized `ncnn` model bundles downloadable via `--download-model` or the GTK3 Debug Inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DownloadableModelBundle {
    #[serde(rename = "silero-vad")]
    SileroVad,
    #[serde(rename = "sense-voice-int8")]
    SenseVoiceInt8,
    #[serde(rename = "qwen3-0.6b-int8")]
    Qwen3_0_6bInt8,
    #[serde(rename = "streaming-zipformer-small")]
    StreamingZipformerSmall,
    #[serde(rename = "qwen3-asr-0.6b-int8", alias = "qwen3-asr0-6b-int8")]
    Qwen3Asr0_6bInt8,
    #[serde(rename = "qwen3-asr-1.7b-int8", alias = "qwen3-asr1-7b-int8")]
    Qwen3Asr1_7bInt8,
    #[serde(rename = "qwen3.5-2b-int8", alias = "qwen35-2b-int8")]
    Qwen35_2bInt8,
    #[serde(rename = "qwen3.5-4b-int8", alias = "qwen35-4b-int8")]
    Qwen35_4bInt8,
}

const DEFAULT_SILERO_VAD_ARCHIVE_URL: &str =
    "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/sherpa-ncnn-silero-vad.tar.bz2";
const DEFAULT_SENSE_VOICE_ARCHIVE_URL: &str =
    "https://github.com/k2-fsa/sherpa-ncnn/releases/download/asr-models/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2";
const DEFAULT_ZIPFORMER_BASE_URL: &str =
    "https://huggingface.co/csukuangfj/sherpa-ncnn-streaming-zipformer-small-bilingual-zh-en-2023-02-16/resolve/main";

const SILERO_VAD_FILES: &[(&str, u64)] = &[
    ("silero.ncnn.param", 4_000),
    ("silero.ncnn.bin", 250_000),
];

const SENSE_VOICE_INT8_FILES: &[(&str, u64)] = &[
    ("model.ncnn.param", 100_000),
    ("model.ncnn.bin", 200_000_000),
    ("tokens.txt", 200_000),
];

const QWEN3_0_6B_FILES: &[(&str, u64)] = &[
    ("model.json", 1_000),
    ("vocab.txt", 1_400_000),
    ("merges.txt", 1_500_000),
    ("qwen3_embed_token.ncnn.param", 100),
    ("qwen3_embed_token.ncnn.bin", 300_000_000),
    ("qwen3_proj_out.ncnn.param", 100),
    ("qwen3_decoder.ncnn.param", 50_000),
    ("qwen3_decoder.ncnn.bin", 450_000_000),
];

const STREAMING_ZIPFORMER_SMALL_FILES: &[(&str, u64)] = &[
    ("encoder_jit_trace-pnnx.ncnn.param", 10_000),
    ("encoder_jit_trace-pnnx.ncnn.bin", 20_000_000),
    ("decoder_jit_trace-pnnx.ncnn.param", 100),
    ("decoder_jit_trace-pnnx.ncnn.bin", 100_000),
    ("joiner_jit_trace-pnnx.ncnn.param", 100),
    ("joiner_jit_trace-pnnx.ncnn.bin", 100_000),
    ("tokens.txt", 10_000),
];

const QWEN3_ASR_0_6B_FILES: &[(&str, u64)] = &[
    ("model.json", 1_000),
    ("vocab.txt", 1_400_000),
    ("merges.txt", 1_500_000),
    ("qwen3_asr_mel.ncnn.param", 100),
    ("qwen3_asr_mel.ncnn.bin", 40_000),
    ("qwen3_asr_audio_conv.ncnn.param", 500),
    ("qwen3_asr_audio_conv.ncnn.bin", 20_000_000),
    ("qwen3_asr_audio_encoder.ncnn.param", 10_000),
    ("qwen3_asr_audio_encoder.ncnn.bin", 300_000_000),
    ("qwen3_asr_text_embed.ncnn.param", 100),
    ("qwen3_asr_text_embed.ncnn.bin", 300_000_000),
    ("qwen3_asr_lm_head.ncnn.param", 100),
    ("qwen3_asr_decoder.ncnn.param", 50_000),
    ("qwen3_asr_decoder.ncnn.bin", 450_000_000),
];

const QWEN3_ASR_1_7B_FILES: &[(&str, u64)] = &[
    ("model.json", 1_000),
    ("vocab.txt", 1_400_000),
    ("merges.txt", 1_500_000),
    ("qwen3_asr_mel.ncnn.param", 100),
    ("qwen3_asr_mel.ncnn.bin", 40_000),
    ("qwen3_asr_audio_conv.ncnn.param", 500),
    ("qwen3_asr_audio_conv.ncnn.bin", 22_000_000),
    ("qwen3_asr_audio_encoder.ncnn.param", 15_000),
    ("qwen3_asr_audio_encoder.ncnn.bin", 550_000_000),
    ("qwen3_asr_text_embed.ncnn.param", 100),
    ("qwen3_asr_text_embed.ncnn.bin", 580_000_000),
    ("qwen3_asr_lm_head.ncnn.param", 100),
    ("qwen3_asr_decoder.ncnn.param", 50_000),
    ("qwen3_asr_decoder.ncnn.bin", 1_400_000_000),
];

const QWEN35_2B_FILES: &[(&str, u64)] = &[
    ("model.json", 1_000),
    ("vocab.txt", 2_800_000),
    ("merges.txt", 3_000_000),
    ("qwen3.5_2b_embed_token.ncnn.param", 100),
    ("qwen3.5_2b_embed_token.ncnn.bin", 950_000_000),
    ("qwen3.5_2b_proj_out.ncnn.param", 100),
    ("qwen3.5_2b_decoder.ncnn.param", 40_000),
    ("qwen3.5_2b_decoder.ncnn.bin", 1_350_000_000),
];

const QWEN35_4B_FILES: &[(&str, u64)] = &[
    ("model.json", 1_000),
    ("vocab.txt", 2_800_000),
    ("merges.txt", 3_000_000),
    ("qwen3.5_4b_embed_token.ncnn.param", 100),
    ("qwen3.5_4b_embed_token.ncnn.bin", 1_150_000_000),
    ("qwen3.5_4b_proj_out.ncnn.param", 100),
    ("qwen3.5_4b_decoder.ncnn.param", 50_000),
    ("qwen3.5_4b_decoder.ncnn.bin", 3_500_000_000),
];

impl DownloadableModelBundle {
    /// Stable CLI slug identifier for `--download-model`.
    pub const fn as_slug(self) -> &'static str {
        match self {
            Self::SileroVad => "silero-vad",
            Self::SenseVoiceInt8 => "sense-voice-int8",
            Self::Qwen3_0_6bInt8 => "qwen3-0.6b-int8",
            Self::StreamingZipformerSmall => "streaming-zipformer-small",
            Self::Qwen3Asr0_6bInt8 => "qwen3-asr-0.6b-int8",
            Self::Qwen3Asr1_7bInt8 => "qwen3-asr-1.7b-int8",
            Self::Qwen35_2bInt8 => "qwen3.5-2b-int8",
            Self::Qwen35_4bInt8 => "qwen3.5-4b-int8",
        }
    }

    /// Parses a CLI `--download-model` bundle identifier.
    pub fn from_slug(raw: &str) -> VoxResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "silero-vad" | "silero_vad" | "vad" => Ok(Self::SileroVad),
            "sense-voice-int8"
            | "ncnn-sense-voice-int8"
            | "sense_voice_int8"
            | "sense-voice" => Ok(Self::SenseVoiceInt8),
            "qwen3-0.6b-int8"
            | "ncnn-qwen3-0.6b-int8"
            | "qwen3_0.6b_int8"
            | "qwen3-0.6b" => Ok(Self::Qwen3_0_6bInt8),
            "streaming-zipformer-small"
            | "ncnn-zipformer-bilingual"
            | "streaming_zipformer_small"
            | "streaming-zipformer"
            | "zipformer" => Ok(Self::StreamingZipformerSmall),
            "qwen3-asr-0.6b-int8"
            | "ncnn-qwen3-asr-0.6b-int8"
            | "qwen3_asr_0.6b_int8"
            | "qwen3-asr-0.6b" => Ok(Self::Qwen3Asr0_6bInt8),
            "qwen3-asr-1.7b-int8"
            | "ncnn-qwen3-asr-1.7b-int8"
            | "qwen3_asr_1.7b_int8"
            | "qwen3-asr-1.7b" => Ok(Self::Qwen3Asr1_7bInt8),
            "qwen3.5-2b-int8"
            | "ncnn-qwen3.5-2b-int8"
            | "qwen3.5_2b_int8"
            | "qwen3.5-2b" => Ok(Self::Qwen35_2bInt8),
            "qwen3.5-4b-int8"
            | "ncnn-qwen3.5-4b-int8"
            | "qwen3.5_4b_int8"
            | "qwen3.5-4b" => Ok(Self::Qwen35_4bInt8),
            other => Err(VoxError::InvalidValue {
                field: "download_model",
                reason: format!(
                    "unknown downloadable model '{other}'; expected silero-vad, sense-voice-int8, qwen3-0.6b-int8, streaming-zipformer-small, qwen3-asr-0.6b-int8, qwen3-asr-1.7b-int8, qwen3.5-2b-int8, or qwen3.5-4b-int8"
                ),
            }),
        }
    }

    /// Local subdirectory name under `models/`.
    pub const fn target_subdir(self) -> &'static str {
        self.as_slug()
    }

    /// Upstream directory name under a per-file mirror root.
    pub const fn mirror_subdir(self) -> &'static str {
        match self {
            Self::SileroVad => "silero-vad",
            Self::SenseVoiceInt8 => "sense-voice-int8",
            Self::Qwen3_0_6bInt8 => "qwen3_0.6b_int8",
            Self::StreamingZipformerSmall => "streaming-zipformer-small",
            Self::Qwen3Asr0_6bInt8 => "qwen3_asr_0.6b_int8",
            Self::Qwen3Asr1_7bInt8 => "qwen3_asr_1.7b_int8",
            Self::Qwen35_2bInt8 => "qwen3.5_2b_int8",
            Self::Qwen35_4bInt8 => "qwen3.5_4b_int8",
        }
    }

    /// Required file manifest `(filename, minimum_bytes)` for this bundle.
    pub const fn files(self) -> &'static [(&'static str, u64)] {
        match self {
            Self::SileroVad => SILERO_VAD_FILES,
            Self::SenseVoiceInt8 => SENSE_VOICE_INT8_FILES,
            Self::Qwen3_0_6bInt8 => QWEN3_0_6B_FILES,
            Self::StreamingZipformerSmall => STREAMING_ZIPFORMER_SMALL_FILES,
            Self::Qwen3Asr0_6bInt8 => QWEN3_ASR_0_6B_FILES,
            Self::Qwen3Asr1_7bInt8 => QWEN3_ASR_1_7B_FILES,
            Self::Qwen35_2bInt8 => QWEN35_2B_FILES,
            Self::Qwen35_4bInt8 => QWEN35_4B_FILES,
        }
    }

    /// Returns `true` when this bundle is an ASR recognizer requiring `silero-vad` alongside it.
    pub const fn requires_silero_vad(self) -> bool {
        matches!(
            self,
            Self::SenseVoiceInt8
                | Self::StreamingZipformerSmall
                | Self::Qwen3Asr0_6bInt8
                | Self::Qwen3Asr1_7bInt8
        )
    }

    /// Bitmask slot (`VF_LINUX_PARETO_DL_BIT_*`) for GTK3 Debug Inspector background download buttons.
    pub const fn pareto_download_bit(self) -> u32 {
        match self {
            Self::Qwen3Asr0_6bInt8 => 1 << 0,
            Self::Qwen3Asr1_7bInt8 => 1 << 1,
            Self::Qwen35_2bInt8 => 1 << 2,
            Self::Qwen35_4bInt8 => 1 << 3,
            _ => 0,
        }
    }

    const fn upstream_tar_bz2_url(self) -> Option<&'static str> {
        match self {
            Self::SileroVad => Some(DEFAULT_SILERO_VAD_ARCHIVE_URL),
            Self::SenseVoiceInt8 => Some(DEFAULT_SENSE_VOICE_ARCHIVE_URL),
            _ => None,
        }
    }
}

/// Structured output returned by `--download-model`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDownloadReport {
    pub bundle: String,
    pub models_root: String,
    pub target_dir: String,
    pub mirror_url: String,
    pub already_installed: bool,
    pub files_verified: usize,
    pub total_bytes: u64,
}

fn is_dir_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe = dir.join(format!(".voxflow-write-probe.{}.{seq}", std::process::id()));
    match fs::File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Resolves the writable `models/` directory for `--download-model`, falling back to `$XDG_DATA_HOME/voxflow/models` when system `models/` is read-only.
pub fn resolve_writable_models_dir(explicit_models_dir: Option<&Path>) -> VoxResult<PathBuf> {
    if let Some(dir) = explicit_models_dir {
        if !dir.as_os_str().is_empty() {
            if is_dir_writable(dir) {
                return Ok(dir.to_path_buf());
            }
            return Err(VoxError::ContextUnavailable {
                detail: format!("explicit models directory '{}' is not writable", dir.display()),
            });
        }
    }

    if let Some(env_dir) = env::var_os(ENV_MODELS_DIR) {
        if !env_dir.is_empty() {
            let path = PathBuf::from(env_dir);
            if is_dir_writable(&path) {
                return Ok(path);
            }
            return Err(VoxError::ContextUnavailable {
                detail: format!(
                    "VOXFLOW_MODELS_DIR '{}' is not writable",
                    path.display()
                ),
            });
        }
    }

    let discovered_opt = discover_models_dir().ok();
    if let Some(ref discovered) = discovered_opt {
        if is_dir_writable(discovered) {
            return Ok(discovered.clone());
        }
    }

    let user_models = resolve_voxflow_data_dir().join("models");
    if !is_dir_writable(&user_models) {
        return Err(VoxError::ContextUnavailable {
            detail: format!(
                "unable to create writable user models directory '{}'",
                user_models.display()
            ),
        });
    }

    #[cfg(unix)]
    if let Some(ref ro_root) = discovered_opt {
        for base_subdir in [
            "silero-vad",
            "sense-voice-int8",
            "streaming-zipformer-small",
            "qwen3-0.6b-int8",
        ] {
            let src = ro_root.join(base_subdir);
            let dst = user_models.join(base_subdir);
            if src.exists() && !dst.exists() {
                let _ = std::os::unix::fs::symlink(&src, &dst);
            }
        }
    }

    Ok(user_models)
}

fn verify_bundle_file(path: &Path, file_name: &str, min_bytes: u64) -> VoxResult<u64> {
    let meta = fs::metadata(path).map_err(|e| VoxError::ModelLoad {
        model_id: file_name.to_owned(),
        detail: format!("missing file '{}': {e}", path.display()),
    })?;
    if !meta.is_file() {
        return Err(VoxError::ModelLoad {
            model_id: file_name.to_owned(),
            detail: format!("'{}' is not a regular file", path.display()),
        });
    }
    let size = meta.len();
    if size < min_bytes {
        return Err(VoxError::ModelLoad {
            model_id: file_name.to_owned(),
            detail: format!(
                "downloaded file '{}' too small ({size} bytes < minimum {min_bytes} bytes)",
                path.display()
            ),
        });
    }
    if file_name.ends_with(".ncnn.param") {
        let content = fs::read_to_string(path).map_err(|e| VoxError::ModelLoad {
            model_id: file_name.to_owned(),
            detail: format!("invalid UTF-8 in ncnn param '{}': {e}", path.display()),
        })?;
        let first_line = content.lines().next().unwrap_or("").trim();
        if first_line != "7767517" {
            return Err(VoxError::ModelLoad {
                model_id: file_name.to_owned(),
                detail: format!(
                    "invalid ncnn param magic in '{}' (expected 7767517, got '{first_line}')",
                    path.display()
                ),
            });
        }
    }
    Ok(size)
}

const REPAIRED_QWEN3_ASR_1_7B_DECODER_BYTES: u64 = 1_497_862_144;
const REPAIRED_QWEN3_ASR_1_7B_DECODER_TAIL16: [u8; 16] = [
    0x00, 0x00, 0x17, 0x40, 0x00, 0x00, 0x1A, 0x40, 0x00, 0x00, 0x18, 0x40, 0x00, 0x00, 0x0F, 0x40,
];

fn has_repaired_qwen3_asr_1_7b_decoder_tail(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if meta.len() != REPAIRED_QWEN3_ASR_1_7B_DECODER_BYTES {
        return false;
    }
    if file.seek(SeekFrom::End(-16)).is_err() {
        return false;
    }
    let mut tail = [0_u8; 16];
    file.read_exact(&mut tail).is_ok() && tail == REPAIRED_QWEN3_ASR_1_7B_DECODER_TAIL16
}

fn verify_existing_bundle_dir(
    bundle: DownloadableModelBundle,
    dir: &Path,
    files: &[(&str, u64)],
    enforce_min_bytes: bool,
) -> Option<u64> {
    if !dir.is_dir() {
        return None;
    }
    let mut total = 0_u64;
    for &(name, min_b) in files {
        let req_min = if enforce_min_bytes { min_b } else { 1 };
        let sz = verify_bundle_file(&dir.join(name), name, req_min).ok()?;
        total = total.saturating_add(sz);
    }
    if enforce_min_bytes
        && bundle == DownloadableModelBundle::Qwen3Asr1_7bInt8
        && !has_repaired_qwen3_asr_1_7b_decoder_tail(&dir.join("qwen3_asr_decoder.ncnn.bin"))
    {
        return None;
    }
    Some(total)
}

fn curl_download_checked(
    url: &str,
    part_path: &Path,
    file_name: &str,
    min_bytes: u64,
    bundle_slug: &str,
    quiet: bool,
) -> VoxResult<u64> {
    let _ = fs::remove_file(part_path);
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fL",
        "--retry",
        "5",
        "--retry-delay",
        "2",
        "--connect-timeout",
        "20",
    ]);
    if quiet {
        cmd.arg("-sS");
    } else {
        cmd.arg("-#");
    }
    cmd.arg("-o").arg(part_path).arg(url);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    if quiet {
        cmd.stderr(Stdio::piped());
    } else {
        cmd.stderr(Stdio::inherit());
    }

    let output = cmd.output().map_err(|e| VoxError::ContextUnavailable {
        detail: format!("failed invoking curl for '{url}': {e}"),
    })?;
    if !output.status.success() {
        let _ = fs::remove_file(part_path);
        let stderr_msg = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(VoxError::ModelLoad {
            model_id: bundle_slug.to_owned(),
            detail: if stderr_msg.is_empty() {
                format!("curl failed downloading '{url}' ({})", output.status)
            } else {
                format!(
                    "curl failed downloading '{url}' ({}): {stderr_msg}",
                    output.status
                )
            },
        });
    }

    match verify_bundle_file(part_path, file_name, min_bytes) {
        Ok(sz) => Ok(sz),
        Err(err) => {
            let _ = fs::remove_file(part_path);
            Err(err)
        }
    }
}

/// Downloads and atomically stages `bundle` from `mirror_base_url` into `models_root/<subdir>`.
pub fn download_optional_model_bundle_from_mirror(
    bundle: DownloadableModelBundle,
    models_root: &Path,
    mirror_base_url: &str,
    enforce_min_bytes: bool,
    quiet: bool,
) -> VoxResult<ModelDownloadReport> {
    if !is_dir_writable(models_root) {
        return Err(VoxError::ContextUnavailable {
            detail: format!(
                "target models root '{}' is not writable",
                models_root.display()
            ),
        });
    }

    let trimmed_base = mirror_base_url.trim().trim_end_matches('/');
    let using_default_upstream = trimmed_base == DEFAULT_NCNN_MODELZOO_BASE_URL;
    let bundle_mirror_url = if using_default_upstream {
        if let Some(archive_url) = bundle.upstream_tar_bz2_url() {
            archive_url.to_owned()
        } else if bundle == DownloadableModelBundle::StreamingZipformerSmall {
            DEFAULT_ZIPFORMER_BASE_URL.to_owned()
        } else {
            format!("{trimmed_base}/{}", bundle.mirror_subdir())
        }
    } else {
        format!("{trimmed_base}/{}", bundle.mirror_subdir())
    };
    let target_dir = models_root.join(bundle.target_subdir());
    let files = bundle.files();

    if let Some(existing_bytes) =
        verify_existing_bundle_dir(bundle, &target_dir, files, enforce_min_bytes)
    {
        return Ok(ModelDownloadReport {
            bundle: bundle.as_slug().to_owned(),
            models_root: models_root.display().to_string(),
            target_dir: target_dir.display().to_string(),
            mirror_url: bundle_mirror_url,
            already_installed: true,
            files_verified: files.len(),
            total_bytes: existing_bytes,
        });
    }

    let pid = std::process::id();
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let stage_dir = models_root.join(format!(
        ".{}.staging.{pid}.{seq}",
        bundle.target_subdir()
    ));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| VoxError::ContextUnavailable {
        detail: format!("failed creating staging dir '{}': {e}", stage_dir.display()),
    })?;

    let needs_1_7b_bf16_repair =
        enforce_min_bytes && bundle == DownloadableModelBundle::Qwen3Asr1_7bInt8;

    let download_res = (|| -> VoxResult<u64> {
        if using_default_upstream {
            if let Some(archive_url) = bundle.upstream_tar_bz2_url() {
                let archive_part = stage_dir.join(format!("bundle.tar.bz2.part.{pid}"));
                if !quiet {
                    eprintln!(
                        "[voxflow] downloading {} -> {}",
                        archive_url,
                        target_dir.display()
                    );
                }
                let min_archive_bytes = if enforce_min_bytes { 100_000 } else { 1 };
                let _ = curl_download_checked(
                    archive_url,
                    &archive_part,
                    "bundle.tar.bz2",
                    min_archive_bytes,
                    bundle.as_slug(),
                    quiet,
                )?;
                let tar_out = Command::new("tar")
                    .arg("-xjf")
                    .arg(&archive_part)
                    .arg("--strip-components=1")
                    .arg("-C")
                    .arg(&stage_dir)
                    .stdin(Stdio::null())
                    .output()
                    .map_err(|e| VoxError::ContextUnavailable {
                        detail: format!("failed invoking tar for '{archive_url}': {e}"),
                    })?;
                let _ = fs::remove_file(&archive_part);
                if !tar_out.status.success() {
                    return Err(VoxError::ModelLoad {
                        model_id: bundle.as_slug().to_owned(),
                        detail: format!(
                            "tar failed extracting '{}': {}",
                            archive_url,
                            String::from_utf8_lossy(&tar_out.stderr).trim()
                        ),
                    });
                }
                let mut verified_sum = 0_u64;
                for &(file_name, prod_min_bytes) in files {
                    let min_bytes = if enforce_min_bytes { prod_min_bytes } else { 1 };
                    let sz = verify_bundle_file(&stage_dir.join(file_name), file_name, min_bytes)?;
                    verified_sum = verified_sum.saturating_add(sz);
                }
                return Ok(verified_sum);
            }
        }

        let mut total_bytes = 0_u64;
        let mut need_quantize_1_7b = false;

        for &(file_name, prod_min_bytes) in files {
            let min_bytes = if enforce_min_bytes {
                prod_min_bytes
            } else {
                1
            };
            let staged_dest = stage_dir.join(file_name);
            let is_1_7b_decoder = needs_1_7b_bf16_repair
                && (file_name == "qwen3_asr_decoder.ncnn.param"
                    || file_name == "qwen3_asr_decoder.ncnn.bin");

            let existing_candidate = target_dir.join(file_name);
            let existing_ok = verify_bundle_file(&existing_candidate, file_name, min_bytes)
                .ok()
                .filter(|_| {
                    !is_1_7b_decoder
                        || has_repaired_qwen3_asr_1_7b_decoder_tail(
                            &target_dir.join("qwen3_asr_decoder.ncnn.bin"),
                        )
                });
            if let Some(reused_sz) = existing_ok {
                if fs::hard_link(&existing_candidate, &staged_dest).is_ok()
                    || fs::copy(&existing_candidate, &staged_dest).is_ok()
                {
                    total_bytes = total_bytes.saturating_add(reused_sz);
                    continue;
                }
            }

            if is_1_7b_decoder {
                need_quantize_1_7b = true;
                continue;
            }

            let url = format!("{bundle_mirror_url}/{file_name}");
            let part_path = stage_dir.join(format!("{file_name}.part.{pid}"));
            if !quiet {
                eprintln!(
                    "[voxflow] downloading {} -> {}",
                    url,
                    target_dir.join(file_name).display()
                );
            }
            let verified_size = curl_download_checked(
                &url,
                &part_path,
                file_name,
                min_bytes,
                bundle.as_slug(),
                quiet,
            )?;

            fs::rename(&part_path, &staged_dest).map_err(|e| VoxError::ContextUnavailable {
                detail: format!(
                    "failed renaming '{}' to '{}': {e}",
                    part_path.display(),
                    staged_dest.display()
                ),
            })?;
            total_bytes = total_bytes.saturating_add(verified_size);
        }

        if need_quantize_1_7b {
            // Tencent/ncnn tools/modelwriter.h:692 signed-int32 ftell(bp) alignment overflow inserts a 1-byte pad at offset 2164644448 (>2 GiB), corrupting upstream ncnn_modelzoo qwen3_asr_1.7b_int8/qwen3_asr_decoder.ncnn.bin past gemm_151; fetch clean BF16 source and repair-quantize locally.
            let bf16_base = format!("{trimmed_base}/qwen3_asr_1.7b");
            let bf16_param = stage_dir.join(format!("bf16_decoder.ncnn.param.part.{pid}"));
            let bf16_bin = stage_dir.join(format!("bf16_decoder.ncnn.bin.part.{pid}"));
            let param_url = format!("{bf16_base}/qwen3_asr_decoder.ncnn.param");
            let bin_url = format!("{bf16_base}/qwen3_asr_decoder.ncnn.bin");
            if !quiet {
                eprintln!(
                    "[voxflow] downloading clean BF16 decoder {} -> local WQ801 INT8 repair",
                    bin_url
                );
            }
            let _ = curl_download_checked(
                &param_url,
                &bf16_param,
                "qwen3_asr_decoder.ncnn.param",
                50_000,
                bundle.as_slug(),
                quiet,
            )?;
            let _ = curl_download_checked(
                &bin_url,
                &bf16_bin,
                "qwen3_asr_decoder.ncnn.bin",
                2_700_000_000,
                bundle.as_slug(),
                quiet,
            )?;
            let out_param = stage_dir.join("qwen3_asr_decoder.ncnn.param");
            let out_bin = stage_dir.join("qwen3_asr_decoder.ncnn.bin");
            let quant_res = voxflow_asr::quantize_bf16_decoder_to_wq801(
                &bf16_param,
                &bf16_bin,
                &out_param,
                &out_bin,
            );
            let _ = fs::remove_file(&bf16_param);
            let _ = fs::remove_file(&bf16_bin);
            quant_res?;
            let p_sz = verify_bundle_file(&out_param, "qwen3_asr_decoder.ncnn.param", 50_000)?;
            let b_sz =
                verify_bundle_file(&out_bin, "qwen3_asr_decoder.ncnn.bin", 1_400_000_000)?;
            if !has_repaired_qwen3_asr_1_7b_decoder_tail(&out_bin) {
                return Err(VoxError::ModelLoad {
                    model_id: bundle.as_slug().to_owned(),
                    detail: "repaired Qwen3-ASR-1.7B decoder tail signature mismatch".to_owned(),
                });
            }
            total_bytes = total_bytes.saturating_add(p_sz).saturating_add(b_sz);
        }

        Ok(total_bytes)
    })();

    let total_bytes = match download_res {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(err);
        }
    };

    let backup_dir = models_root.join(format!(
        ".{}.old.{pid}.{seq}",
        bundle.target_subdir()
    ));
    let _ = fs::remove_dir_all(&backup_dir);
    let had_existing = target_dir.exists();
    if had_existing {
        fs::rename(&target_dir, &backup_dir).map_err(|e| {
            let _ = fs::remove_dir_all(&stage_dir);
            VoxError::ContextUnavailable {
                detail: format!(
                    "failed rotating prior bundle dir '{}': {e}",
                    target_dir.display()
                ),
            }
        })?;
    }

    if let Err(e) = fs::rename(&stage_dir, &target_dir) {
        if had_existing {
            let _ = fs::rename(&backup_dir, &target_dir);
        }
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(VoxError::ContextUnavailable {
            detail: format!(
                "failed activating staged model bundle '{}': {e}",
                target_dir.display()
            ),
        });
    }

    if had_existing {
        let _ = fs::remove_dir_all(&backup_dir);
    }

    Ok(ModelDownloadReport {
        bundle: bundle.as_slug().to_owned(),
        models_root: models_root.display().to_string(),
        target_dir: target_dir.display().to_string(),
        mirror_url: bundle_mirror_url,
        already_installed: false,
        files_verified: files.len(),
        total_bytes,
    })
}

/// Resolves the writable `models/` directory and downloads `bundle` (auto-fetching `silero-vad` if missing for ASR bundles).
pub fn download_optional_model_bundle(
    bundle: DownloadableModelBundle,
    explicit_models_dir: Option<&Path>,
    quiet: bool,
) -> VoxResult<ModelDownloadReport> {
    let models_root = resolve_writable_models_dir(explicit_models_dir)?;
    let base_url = env::var(ENV_MODELZOO_BASE_URL)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_NCNN_MODELZOO_BASE_URL.to_owned());
    if bundle.requires_silero_vad() && !models_root.join("silero-vad/silero.ncnn.bin").is_file() {
        let _ = download_optional_model_bundle_from_mirror(
            DownloadableModelBundle::SileroVad,
            &models_root,
            &base_url,
            true,
            quiet,
        )?;
    }
    download_optional_model_bundle_from_mirror(bundle, &models_root, &base_url, true, quiet)
}

/// Returns `true` when `audio_path` is an unconditioned raw capture (`*-bean-raw.wav`, `*-raw.wav`, `raw_mic_16k.*`)
/// or explicitly flagged via `raw_unconditioned` (`--raw-wav`), preventing double-conditioning on `utt-<id>-mic.wav` captures.
pub fn should_condition_eval_audio(audio_path: &Path, raw_unconditioned: bool) -> bool {
    if raw_unconditioned {
        return true;
    }
    let fname = audio_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    fname.ends_with("-bean-raw.wav")
        || fname.ends_with("-raw.wav")
        || fname.starts_with("raw_mic_16k.")
}

/// Single cell in the `--ab-wav` side-by-side ASR × Qwen SLM evaluation matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbWavMatrixEntry {
    pub asr_model: AsrModelSelection,
    pub asr_label: String,
    pub qwen_mode: QwenPolishMode,
    pub qwen_label: String,
    #[serde(default)]
    pub qwen_backend: QwenBackendSelection,
    #[serde(default)]
    pub qwen_backend_label: String,
    pub polish_tier: PolishTierUsed,
    pub raw_transcript: String,
    pub polished_text: String,
    pub asr_total_ms: u64,
    pub asr_finalize_ms: u64,
    pub polish_ms: u64,
    pub polish_us: u64,
    pub total_ms: u64,
}

/// Structured output returned by `--ab-wav <path.wav> [--app-id <id>]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AbWavReport {
    pub wav_path: String,
    pub app_id: String,
    pub context_profile: AppContextProfile,
    pub audio_duration_ms: u64,
    #[serde(default)]
    pub conditioned_audio: bool,
    pub conditioned_rms_dbfs: f32,
    pub hardware_tier: String,
    pub compute_backend: String,
    pub qwen_model_installed: bool,
    #[serde(default)]
    pub installed_asr_models: Vec<String>,
    #[serde(default)]
    pub installed_qwen_backends: Vec<String>,
    pub entries: Vec<AbWavMatrixEntry>,
}

fn run_single_asr_pass(
    engine: &mut NcnnSpeechEngine,
    vad: &mut NcnnSileroVad,
    conditioned_pcm_16k: &[f32],
) -> VoxResult<(RawTranscript, u64, u64)> {
    vad.reset();
    engine.reset_stream()?;
    let t_total = Instant::now();
    for chunk in conditioned_pcm_16k.chunks(512) {
        if chunk.len() == 512 {
            let _ = vad.process_frame(chunk)?;
        }
        let _ = engine.push_audio(chunk, SampleRateHz::PCM_16KHZ)?;
    }
    let t_fin = Instant::now();
    let raw = engine.finish_utterance()?;
    let fin_ms = t_fin.elapsed().as_millis() as u64;
    let total_ms = t_total.elapsed().as_millis() as u64;
    Ok((raw, total_ms, fin_ms))
}

/// Evaluates all installed Linux `ncnn` ASR bundles (`SenseVoiceSmall`, `StreamingZipformer`, `Qwen3-ASR-0.6B/1.7B`)
/// against `Qwen Off` and every installed `ncnn` Qwen SLM backend (`0.6B`, `3.5-2B`, `3.5-4B`) without double-conditioning `mic.wav` captures.
pub fn run_wav_ab_matrix(wav_path: &Path, app_id: Option<&str>) -> VoxResult<AbWavReport> {
    run_wav_ab_matrix_with_options(wav_path, app_id, false)
}

/// Evaluates all installed Linux `ncnn` ASR bundles against `Qwen Off` and installed Qwen SLM backends,
/// conditioning `wav_path` only when [`should_condition_eval_audio`] returns `true`.
pub fn run_wav_ab_matrix_with_options(
    wav_path: &Path,
    app_id: Option<&str>,
    raw_unconditioned: bool,
) -> VoxResult<AbWavReport> {
    let (_caps, profile) = auto_profile()?;
    let bundles = ModelBundlePaths::auto_discover(&profile)?;
    let installed_asr_models = detect_installed_linux_asr_models(&bundles.models_root);
    let installed_qwen_backends = detect_installed_linux_qwen_backends(&bundles.models_root);

    let mut conditioned_pcm = read_wav_16khz_mono(wav_path)?;
    let audio_duration_ms = (conditioned_pcm.len() as u64).saturating_mul(1_000) / 16_000;

    let conditioned_audio = should_condition_eval_audio(wav_path, raw_unconditioned);
    if conditioned_audio {
        let mut chain = VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);
        for chunk in conditioned_pcm.chunks_mut(512) {
            let _ = chain.process_in_place(chunk);
        }
    }
    let conditioned_rms_dbfs = Decibels::from_rms(compute_rms(&conditioned_pcm)).as_f32();

    let lexicon_path = resolve_lexicon_path();
    let lexicon = UserLexicon::load_from_path(&lexicon_path).unwrap_or_default();
    let lexicon_entries = lexicon.entries().to_vec();

    let app = app_id.unwrap_or("org.freedesktop.TextEditor");
    let ctx_payload = IpcContextPayload {
        app_name: app.to_owned(),
        app_id: app.to_owned(),
        supports_preedit: true,
        ..IpcContextPayload::default()
    };
    let (context_profile, surrounding) = ctx_payload.into_domain_context();

    let mut vad = NcnnSileroVad::from_profile(&profile)?;
    let mut sense_engine = NcnnSpeechEngine::sense_voice_only(profile.clone(), &bundles)?;
    sense_engine.set_hotwords(&lexicon_entries)?;

    let mut asr_runs = vec![(
        AsrModelSelection::NcnnSenseVoiceInt8,
        run_single_asr_pass(&mut sense_engine, &mut vad, &conditioned_pcm)?,
    )];

    if bundles.has_streaming_zipformer() {
        let mut zip_engine = NcnnSpeechEngine::zipformer_only(profile.clone(), &bundles)?;
        zip_engine.set_hotwords(&lexicon_entries)?;
        asr_runs.push((
            AsrModelSelection::NcnnZipformerBilingual,
            run_single_asr_pass(&mut zip_engine, &mut vad, &conditioned_pcm)?,
        ));
    }

    for opt_asr in [
        AsrModelSelection::NcnnQwen3Asr0_6bInt8,
        AsrModelSelection::NcnnQwen3Asr1_7bInt8,
    ] {
        if is_linux_asr_model_installed(&bundles.models_root, opt_asr) {
            if let Ok(mut opt_engine) =
                build_ncnn_speech_for_selection(profile.clone(), &bundles, opt_asr)
            {
                let _ = opt_engine.set_hotwords(&lexicon_entries);
                if let Ok(pass) = run_single_asr_pass(&mut opt_engine, &mut vad, &conditioned_pcm) {
                    asr_runs.push((opt_asr, pass));
                }
            }
        }
    }

    let mut runnable_slm_backends: Vec<(QwenBackendSelection, Arc<dyn Tier3SlmRewriter>)> =
        Vec::new();
    for backend in LINUX_INSTALLED_QWEN_BACKENDS {
        if is_linux_qwen_backend_installed(&bundles.models_root, backend) {
            if let Some(subdir) = backend.ncnn_bundle_subdir() {
                let rw = build_ncnn_slm_rewriter(bundles.models_root.join(subdir), &profile);
                if matches!(rw.preload(), Ok(true)) {
                    runnable_slm_backends.push((backend, rw as Arc<dyn Tier3SlmRewriter>));
                }
            }
        }
    }
    let qwen_model_installed = !runnable_slm_backends.is_empty();

    let det_mode = Arc::new(Mutex::new(QwenPolishMode::OffDeterministicOnly));
    let det_polish = ConfigurableLinuxPolishBackend::with_slm_rewriter(det_mode, None, None);

    let mut entries = Vec::with_capacity(asr_runs.len() * (1 + runnable_slm_backends.len().max(1)));

    for (asr_sel, (raw_tx, asr_total_ms, asr_finalize_ms)) in asr_runs {
        let off_req = PolishRequest {
            session_id: SessionId::INITIAL,
            raw: raw_tx.clone(),
            profile: context_profile.clone(),
            surrounding: surrounding.clone(),
            lexicon: lexicon_entries.clone(),
            budget: Millis::new(2_500),
        };
        let t_off = Instant::now();
        let off_res = det_polish.polish(&off_req)?;
        let off_elapsed = t_off.elapsed();
        let off_us = off_elapsed.as_micros() as u64;
        let off_ms = off_elapsed.as_millis() as u64;
        entries.push(AbWavMatrixEntry {
            asr_model: asr_sel,
            asr_label: asr_sel.display_label().to_owned(),
            qwen_mode: QwenPolishMode::OffDeterministicOnly,
            qwen_label: QwenPolishMode::OffDeterministicOnly.display_label().to_owned(),
            qwen_backend: QwenBackendSelection::Auto,
            qwen_backend_label: "Rule-Only".to_owned(),
            polish_tier: off_res.tier_used,
            raw_transcript: raw_tx.text.clone(),
            polished_text: off_res.polished_text,
            asr_total_ms,
            asr_finalize_ms,
            polish_ms: off_ms,
            polish_us: off_us,
            total_ms: asr_total_ms.saturating_add(off_ms),
        });

        if runnable_slm_backends.is_empty() {
            let fallback_mode = Arc::new(Mutex::new(QwenPolishMode::ForceOn));
            let fallback_polish =
                ConfigurableLinuxPolishBackend::with_slm_rewriter(fallback_mode, None, None);
            let t_pol = Instant::now();
            let pol_res = fallback_polish.polish(&off_req)?;
            let pol_elapsed = t_pol.elapsed();
            let polish_us = pol_elapsed.as_micros() as u64;
            let polish_ms = pol_elapsed.as_millis() as u64;
            entries.push(AbWavMatrixEntry {
                asr_model: asr_sel,
                asr_label: asr_sel.display_label().to_owned(),
                qwen_mode: QwenPolishMode::ForceOn,
                qwen_label: QwenPolishMode::ForceOn.display_label().to_owned(),
                qwen_backend: QwenBackendSelection::Auto,
                qwen_backend_label: "Absent (Fallback)".to_owned(),
                polish_tier: pol_res.tier_used,
                raw_transcript: raw_tx.text.clone(),
                polished_text: pol_res.polished_text,
                asr_total_ms,
                asr_finalize_ms,
                polish_ms,
                polish_us,
                total_ms: asr_total_ms.saturating_add(polish_ms),
            });
        } else {
            for (backend_sel, slm_hook) in &runnable_slm_backends {
                let budget_ms = if backend_sel.supports_homophone_correction() {
                    6_000
                } else {
                    2_500
                };
                let req = PolishRequest {
                    session_id: SessionId::INITIAL,
                    raw: raw_tx.clone(),
                    profile: context_profile.clone(),
                    surrounding: surrounding.clone(),
                    lexicon: lexicon_entries.clone(),
                    budget: Millis::new(budget_ms),
                };
                let force_mode = Arc::new(Mutex::new(QwenPolishMode::ForceOn));
                let slm_polish = ConfigurableLinuxPolishBackend::with_slm_rewriter(
                    force_mode,
                    Some(Arc::clone(slm_hook)),
                    None,
                );
                let t_pol = Instant::now();
                let pol_res = slm_polish.polish(&req)?;
                let pol_elapsed = t_pol.elapsed();
                let polish_us = pol_elapsed.as_micros() as u64;
                let polish_ms = pol_elapsed.as_millis() as u64;
                entries.push(AbWavMatrixEntry {
                    asr_model: asr_sel,
                    asr_label: asr_sel.display_label().to_owned(),
                    qwen_mode: QwenPolishMode::ForceOn,
                    qwen_label: QwenPolishMode::ForceOn.display_label().to_owned(),
                    qwen_backend: *backend_sel,
                    qwen_backend_label: backend_sel.display_label().to_owned(),
                    polish_tier: pol_res.tier_used,
                    raw_transcript: raw_tx.text.clone(),
                    polished_text: pol_res.polished_text,
                    asr_total_ms,
                    asr_finalize_ms,
                    polish_ms,
                    polish_us,
                    total_ms: asr_total_ms.saturating_add(polish_ms),
                });
            }
        }
    }

    let mut ab_local_seeds = Vec::with_capacity(entries.len());
    for entry in &entries {
        let asr_t = EvalAsrTarget::Local {
            selection: entry.asr_model,
        };
        let pol_t = match entry.qwen_mode {
            QwenPolishMode::BypassRaw => EvalPolishTarget::BypassRaw,
            QwenPolishMode::OffDeterministicOnly => EvalPolishTarget::DeterministicFastPolish,
            QwenPolishMode::ForceOn | QwenPolishMode::Auto => {
                if entry.qwen_backend == QwenBackendSelection::Auto && !qwen_model_installed {
                    EvalPolishTarget::DeterministicFastPolish
                } else {
                    EvalPolishTarget::LocalSlm {
                        backend: entry.qwen_backend,
                    }
                }
            }
        };
        let weights = voxflow_eval::compute_model_bundle_bytes(
            Some(&bundles.models_root),
            None,
            &asr_t,
            &pol_t,
        );
        if let Some(wb) = weights.total_weight_bytes {
            ab_local_seeds.push(ChartLocalSeed {
                id: format!("{}+{}", asr_t.id_slug(), pol_t.id_slug()),
                label: format!("{} + {}", asr_t.display_label(), pol_t.display_label()),
                weight_bytes: wb,
                p50_latency_ms: entry.total_ms as f64,
                accuracy_pct: 100.0,
                zero_edit_pct: 100.0,
                verbatim_accuracy_pct: 100.0,
            });
        }
    }
    if !ab_local_seeds.is_empty() {
        let ab_chart = build_pareto_chart(
            format!(
                "VoxFlow 单条语音多模型评测 · {}",
                wav_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("ab-wav")
            ),
            "横轴为本地驻留量化权重总大小对数坐标",
            1,
            ab_local_seeds,
            Vec::new(),
        );
        let (default_svg, default_html) = resolve_default_pareto_chart_paths();
        let _ = write_bytes_atomic(
            &default_svg,
            render_pareto_svg(&ab_chart, ChartYMetric::Accuracy).as_bytes(),
            false,
        );
        let _ = write_bytes_atomic(&default_html, render_pareto_html(&ab_chart).as_bytes(), false);
    }

    Ok(AbWavReport {
        wav_path: wav_path.display().to_string(),
        app_id: app.to_owned(),
        context_profile,
        audio_duration_ms,
        conditioned_audio,
        conditioned_rms_dbfs,
        hardware_tier: format!("{:?}", profile.tier),
        compute_backend: format!("{:?}", profile.backend),
        qwen_model_installed,
        installed_asr_models,
        installed_qwen_backends,
        entries,
    })
}

/// Alias of [`run_wav_ab_matrix`] evaluating installed ASR recognizers against Qwen SLM backends on `wav_path`.
pub fn evaluate_ab_wav(wav_path: &Path, app_id: Option<&str>) -> VoxResult<AbWavReport> {
    run_wav_ab_matrix(wav_path, app_id)
}

/// Formats an [`AbWavReport`] as an aligned monospace comparison table.
pub fn format_ab_wav_table(report: &AbWavReport) -> String {
    let mut out = String::new();
    let slm_list = if report.installed_qwen_backends.is_empty() {
        "none".to_owned()
    } else {
        report.installed_qwen_backends.join(", ")
    };
    let asr_list = if report.installed_asr_models.is_empty() {
        "none".to_owned()
    } else {
        report.installed_asr_models.join(", ")
    };
    out.push_str(&format!(
        "VoxFlow A/B WAV Evaluation\n\
         WAV:      {} ({} ms, {:.1} dBFS)\n\
         Context:  {} ({:?})\n\
         Hardware: {} ({}) | Qwen SLM Active: {}\n\
         ASR Set:  [{}]\n\
         SLM Set:  [{}]\n\n",
        report.wav_path,
        report.audio_duration_ms,
        report.conditioned_rms_dbfs,
        report.app_id,
        report.context_profile,
        report.hardware_tier,
        report.compute_backend,
        if report.qwen_model_installed { "yes" } else { "no" },
        asr_list,
        slm_list
    ));

    out.push_str(&format!(
        "{:<24} | {:<14} | {:<18} | {:<22} | {:>8} | {:>9} | {:>8}\n",
        "ASR Model", "Qwen Mode", "Qwen SLM", "Polish Tier", "ASR (ms)", "Polish", "Total"
    ));
    out.push_str(&"-".repeat(122));
    out.push('\n');

    for entry in &report.entries {
        let asr_short = match entry.asr_model {
            AsrModelSelection::NcnnSenseVoiceInt8 => "SenseVoiceSmall-INT8",
            AsrModelSelection::NcnnZipformerBilingual => "StreamingZipformer-Bi",
            AsrModelSelection::NcnnQwen3Asr0_6bInt8 => "Qwen3-ASR-0.6B-INT8",
            AsrModelSelection::NcnnQwen3Asr1_7bInt8 => "Qwen3-ASR-1.7B-INT8",
            other => other.as_slug(),
        };
        let qwen_short = match entry.qwen_mode {
            QwenPolishMode::OffDeterministicOnly => "Qwen Off",
            QwenPolishMode::ForceOn => "Qwen Force On",
            QwenPolishMode::Auto => "Qwen Auto",
            QwenPolishMode::BypassRaw => "Bypass Raw",
        };
        let backend_short = match entry.qwen_backend {
            QwenBackendSelection::NcnnQwenInt8 => "Qwen3-0.6B-INT8",
            QwenBackendSelection::NcnnQwen35_2bInt8 => "Qwen3.5-2B-INT8",
            QwenBackendSelection::NcnnQwen35_4bInt8 => "Qwen3.5-4B-INT8",
            QwenBackendSelection::Auto => {
                if entry.qwen_mode == QwenPolishMode::OffDeterministicOnly {
                    "-"
                } else {
                    "Auto"
                }
            }
            other => other.as_slug(),
        };
        let polish_col = if entry.polish_ms == 0 {
            format!("{} us", entry.polish_us)
        } else {
            format!("{} ms", entry.polish_ms)
        };
        out.push_str(&format!(
            "{:<24} | {:<14} | {:<18} | {:<22} | {:>5} ms | {:>9} | {:>5} ms\n",
            asr_short,
            qwen_short,
            backend_short,
            format!("{:?}", entry.polish_tier),
            entry.asr_total_ms,
            polish_col,
            entry.total_ms
        ));
        out.push_str(&format!("  Raw:      {}\n", entry.raw_transcript));
        out.push_str(&format!("  Polished: {}\n", entry.polished_text));
    }
    out
}

/// Discovers locally installed Linux `ncnn` ASR evaluation targets under `models_dir` (or auto-discovered `models/`).
pub fn discover_linux_eval_asr_targets(models_dir: Option<&Path>) -> Vec<EvalAsrTarget> {
    let mut targets = Vec::new();
    if let Ok((_, profile)) = auto_profile() {
        let resolved_root = models_dir
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| discover_models_dir().ok());
        if let Some(root) = resolved_root {
            let bundles = ModelBundlePaths::resolve(&root, &profile);
            if bundles.sense_voice_bin.is_file() {
                targets.push(EvalAsrTarget::Local {
                    selection: AsrModelSelection::NcnnSenseVoiceInt8,
                });
            }
            if bundles.has_qwen3_asr_0_6b() {
                targets.push(EvalAsrTarget::Local {
                    selection: AsrModelSelection::NcnnQwen3Asr0_6bInt8,
                });
            }
            if bundles.has_qwen3_asr_1_7b() {
                targets.push(EvalAsrTarget::Local {
                    selection: AsrModelSelection::NcnnQwen3Asr1_7bInt8,
                });
            }
            if bundles.has_streaming_zipformer() {
                targets.push(EvalAsrTarget::Local {
                    selection: AsrModelSelection::NcnnZipformerBilingual,
                });
            }
        }
    }
    if targets.is_empty() {
        targets.push(EvalAsrTarget::Local {
            selection: AsrModelSelection::NcnnSenseVoiceInt8,
        });
    }
    targets
}

/// Discovers `BypassRaw`, `DeterministicFastPolish`, and locally installed Linux `ncnn` Qwen SLM targets.
pub fn discover_linux_eval_polish_targets(models_dir: Option<&Path>) -> Vec<EvalPolishTarget> {
    let mut targets = vec![
        EvalPolishTarget::BypassRaw,
        EvalPolishTarget::DeterministicFastPolish,
    ];
    if let Ok((_, profile)) = auto_profile() {
        let resolved_root = models_dir
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| discover_models_dir().ok());
        if let Some(root) = resolved_root {
            let bundles = ModelBundlePaths::resolve(&root, &profile);
            if bundles.has_qwen3_slm() {
                targets.push(EvalPolishTarget::LocalSlm {
                    backend: QwenBackendSelection::NcnnQwenInt8,
                });
            }
            if bundles.has_qwen35_2b_slm() {
                targets.push(EvalPolishTarget::LocalSlm {
                    backend: QwenBackendSelection::NcnnQwen35_2bInt8,
                });
            }
            if bundles.has_qwen35_4b_slm() {
                targets.push(EvalPolishTarget::LocalSlm {
                    backend: QwenBackendSelection::NcnnQwen35_4bInt8,
                });
            }
        }
    }
    targets
}

/// Resolves `--asr` CLI/inspector target specs (`"installed"`, local slugs, or `"magpie:<model_id>"`).
pub fn resolve_linux_eval_asr_targets(
    raw_specs: &[String],
    models_dir: Option<&Path>,
) -> VoxResult<Vec<EvalAsrTarget>> {
    if raw_specs.is_empty() {
        return Ok(discover_linux_eval_asr_targets(models_dir));
    }
    let mut out = Vec::new();
    for raw in raw_specs {
        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let lower = part.to_ascii_lowercase();
            if matches!(lower.as_str(), "installed" | "local" | "all-local") {
                for local_t in discover_linux_eval_asr_targets(models_dir) {
                    if !out.contains(&local_t) {
                        out.push(local_t);
                    }
                }
            } else {
                let parsed = EvalAsrTarget::parse_spec(part)?;
                if !out.contains(&parsed) {
                    out.push(parsed);
                }
            }
        }
    }
    if out.is_empty() {
        Ok(discover_linux_eval_asr_targets(models_dir))
    } else {
        Ok(out)
    }
}

/// Resolves `--polish` CLI/inspector target specs (`"installed"`, `"bypass"`, `"deterministic"`, local SLM slugs, or `"magpie:<model_id>"`).
pub fn resolve_linux_eval_polish_targets(
    raw_specs: &[String],
    models_dir: Option<&Path>,
) -> VoxResult<Vec<EvalPolishTarget>> {
    if raw_specs.is_empty() {
        return Ok(discover_linux_eval_polish_targets(models_dir));
    }
    let mut out = Vec::new();
    for raw in raw_specs {
        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let lower = part.to_ascii_lowercase();
            if matches!(lower.as_str(), "installed" | "local" | "all-local") {
                for local_t in discover_linux_eval_polish_targets(models_dir) {
                    if !out.contains(&local_t) {
                        out.push(local_t);
                    }
                }
            } else {
                let parsed = EvalPolishTarget::parse_spec(part)?;
                if !out.contains(&parsed) {
                    out.push(parsed);
                }
            }
        }
    }
    if out.is_empty() {
        Ok(discover_linux_eval_polish_targets(models_dir))
    } else {
        Ok(out)
    }
}

/// Splits the GTK3 Debug Inspector `Remote Models` comma-separated entry into `(magpie_asr_ids, magpie_polish_ids)`.
pub fn parse_inspector_magpie_models_entry(entry: &str) -> (Vec<String>, Vec<String>) {
    let mut asr_ids = Vec::new();
    let mut polish_ids = Vec::new();
    for tok in entry.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(rest) = tok
            .strip_prefix("polish:")
            .or_else(|| tok.strip_prefix("chat:"))
            .or_else(|| tok.strip_prefix("slm:"))
        {
            let clean = rest.trim().trim_start_matches("magpie:").trim();
            if !clean.is_empty() && !polish_ids.iter().any(|x| x == clean) {
                polish_ids.push(clean.to_owned());
            }
        } else {
            let clean = tok
                .strip_prefix("asr:")
                .unwrap_or(tok)
                .trim();
            if !clean.is_empty() && !asr_ids.iter().any(|x| x == clean) {
                asr_ids.push(clean.to_owned());
            }
        }
    }
    (asr_ids, polish_ids)
}

/// Formats persisted [`voxflow_eval::DebugWorkbenchConfig`] remote model lists back into the single-line GTK3 entry text.
pub fn format_inspector_magpie_models_entry(
    asr_models: &[String],
    polish_models: &[String],
) -> String {
    let mut parts: Vec<String> = asr_models
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    for pol in polish_models.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        parts.push(format!("polish:{pol}"));
    }
    parts.join(", ")
}

/// Builds a single-clip [`ParetoBenchmarkChart`] from [`UtteranceEvalReport`].
pub fn build_linux_utterance_pareto_chart(report: &UtteranceEvalReport) -> ParetoBenchmarkChart {
    let mut local_seeds = Vec::new();
    let mut cloud_seeds = Vec::new();

    for cell in &report.cells {
        let acc = cell
            .metrics
            .as_ref()
            .map(|m| m.mer.accuracy_pct)
            .unwrap_or(100.0);
        let zero = cell
            .metrics
            .as_ref()
            .map(|m| if m.zero_edit { 100.0 } else { 0.0 })
            .unwrap_or(100.0);
        let verb = cell
            .metrics
            .as_ref()
            .and_then(|m| m.verbatim_mer.as_ref())
            .map(|v| v.accuracy_pct)
            .unwrap_or(acc);

        if let Some(wb) = cell.weights.total_weight_bytes {
            local_seeds.push(ChartLocalSeed {
                id: cell.pipeline_id.clone(),
                label: cell.pipeline_label.clone(),
                weight_bytes: wb,
                p50_latency_ms: cell.total_latency_ms,
                accuracy_pct: acc,
                zero_edit_pct: zero,
                verbatim_accuracy_pct: verb,
            });
        } else {
            cloud_seeds.push(ChartCloudSeed {
                id: cell.pipeline_id.clone(),
                label: cell.pipeline_label.clone(),
                p50_latency_ms: cell.total_latency_ms,
                accuracy_pct: acc,
                zero_edit_pct: zero,
                verbatim_accuracy_pct: verb,
            });
        }
    }

    build_pareto_chart(
        format!("VoxFlow 单条语音多模型评测 · {}", report.clip_id),
        "横轴为本地驻留量化权重总大小对数坐标，右侧独立参考轨锚定 Magpie 闭源模型参考线",
        1,
        local_seeds,
        cloud_seeds,
    )
}

/// Request options for `--eval-wav` and upgraded `--ab-wav` multi-model evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinuxEvalWavOptions {
    pub wav_path: PathBuf,
    pub app_id: Option<String>,
    pub raw_unconditioned: bool,
    pub expected_transcript: Option<String>,
    pub asr_specs: Vec<String>,
    pub polish_specs: Vec<String>,
    pub magpie_url: Option<String>,
    pub magpie_key: Option<String>,
    pub svg_out: Option<PathBuf>,
    pub html_out: Option<PathBuf>,
    pub models_dir: Option<PathBuf>,
    pub utterance_id_hint: Option<u64>,
    pub skip_capture_store_persist: bool,
}

/// Structured output returned by [`run_linux_eval_wav`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinuxEvalWavReport {
    pub wav_path: String,
    pub app_id: String,
    pub context_profile: AppContextProfile,
    pub conditioned_audio: bool,
    pub svg_path: String,
    pub html_path: String,
    pub utterance_report: UtteranceEvalReport,
    pub chart: ParetoBenchmarkChart,
}

fn resolve_linux_magpie_config(
    url_override: Option<&str>,
    key_override: Option<&str>,
) -> MagpieGatewayConfig {
    let state_dir = resolve_voxflow_state_dir();
    let mut cfg = load_workbench_config(Some(&state_dir))
        .map(|wb| wb.magpie)
        .unwrap_or_default();
    if let Some(url) = url_override.map(str::trim).filter(|s| !s.is_empty()) {
        cfg.base_url = url.to_owned();
    }
    if let Some(key) = key_override.map(str::trim).filter(|s| !s.is_empty()) {
        cfg.api_key = key.to_owned();
    }
    cfg
}

/// Evaluates a single audio file across `[Local Pareto ncnn ASR + Magpie Remote ASR] x [Bypass / FastPolish / Local SLM / Magpie Polish]`,
/// avoiding double-conditioning on captured `utt-<id>-mic.wav` clips and writing `benchmark-pareto.svg` + `benchmark-pareto.html`.
pub fn run_linux_eval_wav(opts: &LinuxEvalWavOptions) -> VoxResult<LinuxEvalWavReport> {
    let conditioned_audio = should_condition_eval_audio(&opts.wav_path, opts.raw_unconditioned);
    let models_dir = opts
        .models_dir
        .clone()
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| discover_models_dir().ok());
    let asr_targets = resolve_linux_eval_asr_targets(&opts.asr_specs, models_dir.as_deref())?;
    let polish_targets =
        resolve_linux_eval_polish_targets(&opts.polish_specs, models_dir.as_deref())?;
    let magpie_config =
        resolve_linux_magpie_config(opts.magpie_url.as_deref(), opts.magpie_key.as_deref());

    let app = opts
        .app_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("org.freedesktop.TextEditor");
    let ctx_payload = IpcContextPayload {
        app_name: app.to_owned(),
        app_id: app.to_owned(),
        supports_preedit: true,
        ..IpcContextPayload::default()
    };
    let (context_profile, surrounding) = ctx_payload.into_domain_context();

    let lexicon_path = resolve_lexicon_path();
    let hotwords: Vec<String> = UserLexicon::load_from_path(&lexicon_path)
        .map(|lex| lex.entries().iter().map(|e| e.canonical.clone()).collect())
        .unwrap_or_default();

    let clip_id = opts
        .utterance_id_hint
        .map(|id| format!("utt-{id}"))
        .or_else(|| {
            opts.wav_path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "linux-utterance".to_owned());

    let expected_clean = opts
        .expected_transcript
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let utterance_report = run_utterance_eval_matrix(
        &UtteranceEvalRequest {
            clip_id,
            samples_16k: Vec::new(),
            audio_path: Some(opts.wav_path.clone()),
            audio_needs_conditioning: conditioned_audio,
            asr_targets,
            polish_targets,
            context_profile: context_profile.clone(),
            locale: surrounding.locale,
            selected_text: surrounding.selected_text,
            hotwords,
            expected_transcript: expected_clean.clone(),
            verbatim_reference: None,
            magpie_config,
            models_dir,
            coreml_dir: None,
        },
        None,
    )?;

    let chart = build_linux_utterance_pareto_chart(&utterance_report);
    let (default_svg, default_html) = resolve_default_pareto_chart_paths();
    let svg_path = opts.svg_out.clone().unwrap_or(default_svg);
    let html_path = opts.html_out.clone().unwrap_or(default_html);

    let svg_str = render_pareto_svg(&chart, ChartYMetric::Accuracy);
    write_bytes_atomic(&svg_path, svg_str.as_bytes(), false)?;
    let html_str = render_pareto_html(&chart);
    write_bytes_atomic(&html_path, html_str.as_bytes(), false)?;

    if !opts.skip_capture_store_persist {
        let cap_dir = resolve_debug_capture_dir();
        if cap_dir.join("debug_index.json").is_file() || opts.utterance_id_hint.is_some() {
            let mut store = DebugCaptureStore::open(cap_dir);
            let matched_id = opts
                .utterance_id_hint
                .or_else(|| store.find_utterance_id_for_wav(&opts.wav_path));
            if let Some(uid) = matched_id {
                let _ = store.update_eval_results(
                    uid,
                    expected_clean.as_deref(),
                    Some(&html_path),
                    utterance_report.cells.clone(),
                );
            }
        }
    }

    Ok(LinuxEvalWavReport {
        wav_path: opts.wav_path.display().to_string(),
        app_id: app.to_owned(),
        context_profile,
        conditioned_audio,
        svg_path: svg_path.display().to_string(),
        html_path: html_path.display().to_string(),
        utterance_report,
        chart,
    })
}

/// Request options for `--eval-corpus` multi-clip dataset evaluation on Linux.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinuxEvalCorpusOptions {
    pub corpus_dir: PathBuf,
    pub max_clips: Option<usize>,
    pub asr_specs: Vec<String>,
    pub polish_specs: Vec<String>,
    pub magpie_url: Option<String>,
    pub magpie_key: Option<String>,
    pub svg_out: Option<PathBuf>,
    pub html_out: Option<PathBuf>,
    pub models_dir: Option<PathBuf>,
}

/// Structured output returned by [`run_linux_eval_corpus`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinuxEvalCorpusReport {
    pub corpus_dir: String,
    pub svg_path: String,
    pub html_path: String,
    pub corpus_report: CorpusEvalReport,
}

/// Evaluates a `manifest.jsonl` corpus across `[Local Pareto ncnn ASR + Magpie] x [Bypass / FastPolish / Local SLM / Magpie]`
/// and writes `benchmark-pareto.svg` + `benchmark-pareto.html`.
pub fn run_linux_eval_corpus(opts: &LinuxEvalCorpusOptions) -> VoxResult<LinuxEvalCorpusReport> {
    let models_dir = opts
        .models_dir
        .clone()
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| discover_models_dir().ok());
    let asr_targets = resolve_linux_eval_asr_targets(&opts.asr_specs, models_dir.as_deref())?;
    let polish_targets =
        resolve_linux_eval_polish_targets(&opts.polish_specs, models_dir.as_deref())?;
    let magpie_config =
        resolve_linux_magpie_config(opts.magpie_url.as_deref(), opts.magpie_key.as_deref());

    let (default_svg, default_html) = resolve_default_pareto_chart_paths();
    let svg_path = opts.svg_out.clone().unwrap_or(default_svg);
    let html_path = opts.html_out.clone().unwrap_or(default_html);

    let corpus_report = run_corpus_eval_matrix(
        &CorpusEvalRequest {
            title: None,
            subtitle: None,
            corpus_dir: Some(opts.corpus_dir.clone()),
            clips: Vec::new(),
            max_clips: opts.max_clips,
            asr_targets,
            polish_targets,
            magpie_config,
            models_dir,
            coreml_dir: None,
            svg_out_path: Some(svg_path.clone()),
            html_out_path: Some(html_path.clone()),
        },
        None,
    )?;

    let svg_str = render_pareto_svg(&corpus_report.chart, ChartYMetric::Accuracy);
    write_bytes_atomic(&svg_path, svg_str.as_bytes(), false)?;
    let html_str = render_pareto_html(&corpus_report.chart);
    write_bytes_atomic(&html_path, html_str.as_bytes(), false)?;

    Ok(LinuxEvalCorpusReport {
        corpus_dir: opts.corpus_dir.display().to_string(),
        svg_path: svg_path.display().to_string(),
        html_path: html_path.display().to_string(),
        corpus_report,
    })
}

fn format_weight_bytes_human(total_weight_bytes: Option<u64>) -> String {
    match total_weight_bytes {
        Some(b) if b >= 1_073_741_824 => format!("{:.2} GiB", (b as f64) / 1_073_741_824.0),
        Some(b) => format!("{:.0} MB", (b as f64) / 1_048_576.0),
        None => "Cloud Rail".to_owned(),
    }
}

/// Formats a [`LinuxEvalWavReport`] as an aligned monospace table including `100% - MER%`, `CER%`, `WER%`, `Zero-Edit`, and Pareto chart paths.
pub fn format_linux_eval_wav_table(report: &LinuxEvalWavReport) -> String {
    let mut out = String::new();
    let ur = &report.utterance_report;
    out.push_str(&format!(
        "VoxFlow Multi-Model Utterance Evaluation\n\
         Audio:       {} ({} ms, conditioned={})\n\
         Context:     {} ({:?})\n",
        report.wav_path,
        ur.audio_duration_ms,
        report.conditioned_audio,
        report.app_id,
        report.context_profile
    ));
    if let Some(ref exp) = ur.expected_transcript {
        out.push_str(&format!("Expected:    {exp}\n"));
    }
    out.push_str(&format!(
        "Pareto SVG:  {}\nPareto HTML: {}\n\n",
        report.svg_path, report.html_path
    ));
    out.push_str(&format!(
        "{:<40} | {:>10} | {:>8} | {:>8} | {:>8} | {:>7} | {:>7} | {:>8}\n",
        "Pipeline (ASR + Polish)",
        "Weight",
        "ASR(ms)",
        "Tot(ms)",
        "100-MER%",
        "CER%",
        "WER%",
        "ZeroEdit"
    ));
    out.push_str(&"-".repeat(118));
    out.push('\n');

    for cell in &ur.cells {
        let weight_col = format_weight_bytes_human(cell.weights.total_weight_bytes);
        let (acc_col, cer_col, wer_col, zero_col) = match &cell.metrics {
            Some(m) => (
                format!("{:.1}%", m.mer.accuracy_pct),
                format!("{:.1}%", m.cer.error_rate_pct),
                format!("{:.1}%", m.wer.error_rate_pct),
                if m.zero_edit { "YES" } else { "NO" }.to_owned(),
            ),
            None => (
                "n/a".to_owned(),
                "n/a".to_owned(),
                "n/a".to_owned(),
                "n/a".to_owned(),
            ),
        };
        out.push_str(&format!(
            "{:<40} | {:>10} | {:>8.1} | {:>8.1} | {:>8} | {:>7} | {:>7} | {:>8}\n",
            cell.pipeline_label,
            weight_col,
            cell.asr_latency_ms,
            cell.total_latency_ms,
            acc_col,
            cer_col,
            wer_col,
            zero_col
        ));
        out.push_str(&format!("  Raw:      {}\n", cell.raw_transcript));
        out.push_str(&format!("  Polished: {}\n", cell.polished_transcript));
    }
    out
}

/// Formats a [`LinuxEvalCorpusReport`] as an aligned monospace table.
pub fn format_linux_eval_corpus_table(report: &LinuxEvalCorpusReport) -> String {
    let mut out = String::new();
    let cr = &report.corpus_report;
    out.push_str(&format!(
        "VoxFlow Multi-Model Corpus Pareto Evaluation (N={} clips)\n\
         Corpus Dir:  {}\n\
         Pareto SVG:  {}\n\
         Pareto HTML: {}\n\n",
        cr.clip_count, report.corpus_dir, report.svg_path, report.html_path
    ));
    out.push_str(&format!(
        "{:<40} | {:>10} | {:>9} | {:>8} | {:>7} | {:>7} | {:>9} | {:>8}\n",
        "Pipeline (ASR + Polish)",
        "Weight",
        "P50(ms)",
        "100-MER%",
        "CER%",
        "WER%",
        "ZeroEdit%",
        "Frontier"
    ));
    out.push_str(&"-".repeat(118));
    out.push('\n');
    for p in &cr.pipelines {
        let weight_col = format_weight_bytes_human(p.weights.total_weight_bytes);
        let frontier = if p.weights.is_cloud_reference {
            "MAGPIE"
        } else if cr
            .chart
            .pareto_accuracy_ids
            .iter()
            .any(|id| id == &p.pipeline_id)
        {
            "PARETO*"
        } else {
            "dom"
        };
        out.push_str(&format!(
            "{:<40} | {:>10} | {:>9.1} | {:>7.2}% | {:>6.2}% | {:>6.2}% | {:>8.2}% | {:>8}\n",
            p.pipeline_label,
            weight_col,
            p.p50_latency_ms,
            p.accuracy_pct,
            p.corpus_cer_pct,
            p.corpus_wer_pct,
            p.zero_edit_pct,
            frontier
        ));
    }
    out
}

/// Canonical `snake_case` slug for [`FeedbackErrorTag`].
pub const fn feedback_error_tag_slug(tag: FeedbackErrorTag) -> &'static str {
    match tag {
        FeedbackErrorTag::VadCutoff => "vad_cutoff",
        FeedbackErrorTag::MicNoiseGain => "mic_noise_gain",
        FeedbackErrorTag::Hallucination => "hallucination",
        FeedbackErrorTag::Homophone => "homophone",
        FeedbackErrorTag::TechTerm => "tech_term",
        FeedbackErrorTag::ZhEnCodeSwitch => "zh_en_code_switch",
        FeedbackErrorTag::AccentWhisper => "accent_whisper",
        FeedbackErrorTag::SelfCorrectionMissed => "self_correction_missed",
        FeedbackErrorTag::PolishOverEdit => "polish_over_edit",
        FeedbackErrorTag::PunctuationItn => "punctuation_itn",
        FeedbackErrorTag::WrongToneProfile => "wrong_tone_profile",
    }
}

/// Parses a single [`FeedbackErrorTag`] slug (`homophone`, `tech_term`, `zh_en_code_switch`, `vad_cutoff`, etc.).
pub fn parse_feedback_error_tag(raw: &str) -> VoxResult<FeedbackErrorTag> {
    let norm: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c == '-' || c == ' ' { '_' } else { c })
        .collect();
    match norm.as_str() {
        "vad_cutoff" | "vad" => Ok(FeedbackErrorTag::VadCutoff),
        "mic_noise_gain" | "mic_noise" | "noise_gain" => Ok(FeedbackErrorTag::MicNoiseGain),
        "hallucination" => Ok(FeedbackErrorTag::Hallucination),
        "homophone" => Ok(FeedbackErrorTag::Homophone),
        "tech_term" | "techterm" => Ok(FeedbackErrorTag::TechTerm),
        "zh_en_code_switch" | "zh_en_codeswitch" | "code_switch" | "codeswitch" => {
            Ok(FeedbackErrorTag::ZhEnCodeSwitch)
        }
        "accent_whisper" | "accent" | "whisper" => Ok(FeedbackErrorTag::AccentWhisper),
        "self_correction_missed" | "self_correction" => {
            Ok(FeedbackErrorTag::SelfCorrectionMissed)
        }
        "polish_over_edit" | "over_edit" => Ok(FeedbackErrorTag::PolishOverEdit),
        "punctuation_itn" | "punctuation" | "itn" => Ok(FeedbackErrorTag::PunctuationItn),
        "wrong_tone_profile" | "wrong_tone" => Ok(FeedbackErrorTag::WrongToneProfile),
        other => Err(VoxError::InvalidValue {
            field: "error_tags",
            reason: format!(
                "unknown feedback error tag '{other}'; expected homophone, tech_term, zh_en_code_switch, vad_cutoff, mic_noise_gain, hallucination, accent_whisper, self_correction_missed, polish_over_edit, punctuation_itn, or wrong_tone_profile"
            ),
        }),
    }
}

/// Parses comma-separated feedback error tags into deduplicated [`FeedbackErrorTag`] values.
pub fn parse_feedback_error_tags_csv(raw: &str) -> VoxResult<Vec<FeedbackErrorTag>> {
    let mut tags = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let tag = parse_feedback_error_tag(part)?;
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    Ok(tags)
}

fn parse_utterance_id_token(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('#')
        .or_else(|| trimmed.strip_prefix("utt-"))
        .unwrap_or(trimmed);
    stripped.parse::<u64>().ok().filter(|&id| id > 0)
}

/// Request options for `--save-feedback-case <UTTERANCE_ID_OR_WAV>` and the GTK3 Debug Inspector feedback bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinuxSaveFeedbackOptions {
    pub target: String,
    pub expected_transcript: Option<String>,
    pub error_tags: Vec<FeedbackErrorTag>,
    pub notes: String,
    pub include_app_context: bool,
    pub upload_hf: bool,
    pub hf_repo: Option<String>,
    pub eval_set_dir: Option<PathBuf>,
    pub app_id: Option<String>,
}

/// Structured output returned by [`save_and_optional_upload_feedback_case`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinuxFeedbackCaseReport {
    pub utterance_id: Option<u64>,
    pub saved_case: SavedEvalCaseReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hf_upload: Option<HfUploadReceipt>,
}

/// Packages a non-secure utterance capture or WAV file into `<eval_set_dir>/user_cases/<case_id>/` (`dsp_in_16k.flac` + `case.json` + `manifest.jsonl`)
/// and optionally uploads it via the `hf` CLI to a private `<user>/voxflow-eval-vault` HuggingFace Dataset.
pub fn save_and_optional_upload_feedback_case(
    opts: &LinuxSaveFeedbackOptions,
) -> VoxResult<LinuxFeedbackCaseReport> {
    let target_trimmed = opts.target.trim();
    if target_trimmed.is_empty() {
        return Err(VoxError::InvalidValue {
            field: "save_feedback_case",
            reason: "target utterance ID or WAV path must not be empty".to_owned(),
        });
    }

    let mut capture_store = DebugCaptureStore::open(resolve_debug_capture_dir());
    let target_path = Path::new(target_trimmed);
    let (matched_record, standalone_audio_path) = if target_path.is_file() {
        let rec_opt = capture_store
            .find_utterance_id_for_wav(target_path)
            .and_then(|id| capture_store.find_record(id).cloned());
        (rec_opt, Some(target_path.to_path_buf()))
    } else if let Some(uid) = parse_utterance_id_token(target_trimmed) {
        let rec = capture_store
            .find_record(uid)
            .cloned()
            .ok_or_else(|| VoxError::InvalidValue {
                field: "utterance_id",
                reason: format!(
                    "utterance #{uid} not found in '{}'",
                    capture_store.capture_dir().display()
                ),
            })?;
        (Some(rec), None)
    } else {
        return Err(VoxError::InvalidValue {
            field: "save_feedback_case",
            reason: format!(
                "target '{target_trimmed}' is neither an existing audio file nor a valid utterance ID"
            ),
        });
    };

    let lexicon_path = resolve_lexicon_path();
    let hotwords: Vec<String> = UserLexicon::load_from_path(&lexicon_path)
        .map(|lex| lex.entries().iter().map(|e| e.canonical.clone()).collect())
        .unwrap_or_default();

    let eval_set_dir = opts
        .eval_set_dir
        .clone()
        .unwrap_or_else(resolve_linux_eval_set_dir);

    let (utterance_id, save_req, resolved_expected) = if let Some(rec) = matched_record {
        let expected_exact = opts
            .expected_transcript
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                (!rec.expected_transcript.trim().is_empty())
                    .then(|| rec.expected_transcript.trim().to_owned())
            })
            .unwrap_or_else(|| rec.polished_transcript.clone());

        let slm_model_id = (!matches!(
            rec.qwen_mode,
            QwenPolishMode::OffDeterministicOnly | QwenPolishMode::BypassRaw
        ))
        .then(|| rec.qwen_backend.as_slug().to_owned());

        let req = SaveEvalCaseRequest {
            eval_set_dir: Some(eval_set_dir),
            case_id: Some(format!("linux-utt-{}-{}", rec.utterance_id, rec.captured_unix_ms)),
            is_secure_field: false,
            include_app_context: opts.include_app_context,
            dsp_pcm_16k: Vec::new(),
            dsp_audio_path: Some(PathBuf::from(&rec.wav_path)),
            raw_mic_pcm_16k: None,
            raw_mic_audio_path: rec.raw_bean_wav_path.as_ref().map(PathBuf::from),
            raw_transcript: rec.raw_transcript,
            polished_output: rec.polished_transcript,
            expected_exact: expected_exact.clone(),
            error_tags: opts.error_tags.clone(),
            notes: opts.notes.clone(),
            lang: String::new(),
            context_profile: rec.context_profile,
            app_name: rec.app_id.clone(),
            app_id: rec.app_id,
            window_title: String::new(),
            cursor_before: String::new(),
            cursor_after: String::new(),
            selected_text: None,
            screen_context: None,
            hotwords,
            asr_model_id: rec.asr_model.as_slug().to_owned(),
            slm_model_id,
            asr_latency_ms: Some(rec.asr_latency_ms as f64),
            polish_latency_ms: Some(rec.polish_latency_ms as f64),
        };
        (Some(rec.utterance_id), req, expected_exact)
    } else {
        let wav_p = standalone_audio_path.expect("verified standalone file");
        let app = opts
            .app_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("org.freedesktop.TextEditor");
        let ctx_payload = IpcContextPayload {
            app_name: app.to_owned(),
            app_id: app.to_owned(),
            supports_preedit: true,
            ..IpcContextPayload::default()
        };
        let (context_profile, surrounding) = ctx_payload.into_domain_context();
        let expected_exact = opts
            .expected_transcript
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();

        let req = SaveEvalCaseRequest {
            eval_set_dir: Some(eval_set_dir),
            case_id: None,
            is_secure_field: surrounding.is_secure_field,
            include_app_context: opts.include_app_context,
            dsp_pcm_16k: Vec::new(),
            dsp_audio_path: Some(wav_p),
            raw_mic_pcm_16k: None,
            raw_mic_audio_path: None,
            raw_transcript: String::new(),
            polished_output: String::new(),
            expected_exact: expected_exact.clone(),
            error_tags: opts.error_tags.clone(),
            notes: opts.notes.clone(),
            lang: surrounding.locale,
            context_profile,
            app_name: app.to_owned(),
            app_id: app.to_owned(),
            window_title: String::new(),
            cursor_before: String::new(),
            cursor_after: String::new(),
            selected_text: None,
            screen_context: None,
            hotwords,
            asr_model_id: "ncnn-sense-voice-int8".to_owned(),
            slm_model_id: None,
            asr_latency_ms: None,
            polish_latency_ms: None,
        };
        (None, req, expected_exact)
    };

    let saved_case = save_feedback_case(&save_req)?;
    let tag_slugs: Vec<String> = opts
        .error_tags
        .iter()
        .map(|&t| feedback_error_tag_slug(t).to_owned())
        .collect();

    if let Some(uid) = utterance_id {
        let _ = capture_store.update_feedback_metadata(
            uid,
            Some(&resolved_expected),
            Some(tag_slugs.clone()),
            Some(saved_case.case_dir.display().to_string()),
            None,
        );
    }

    let hf_upload = if opts.upload_hf {
        let state_dir = resolve_voxflow_state_dir();
        let saved_repo = load_workbench_config(Some(&state_dir))
            .ok()
            .and_then(|wb| wb.hf_dataset_repo);
        let repo_override = opts
            .hf_repo
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| saved_repo.as_deref().map(str::trim).filter(|s| !s.is_empty()));
        let receipt = upload_case_to_hf_dataset(&saved_case.case_dir, repo_override)?;
        if let Some(uid) = utterance_id {
            let _ = capture_store.update_feedback_metadata(
                uid,
                None,
                None,
                Some(saved_case.case_dir.display().to_string()),
                Some(receipt.dataset_url.clone()),
            );
        }
        Some(receipt)
    } else {
        None
    };

    Ok(LinuxFeedbackCaseReport {
        utterance_id,
        saved_case,
        hf_upload,
    })
}

/// Formats a [`LinuxFeedbackCaseReport`] for human CLI output.
pub fn format_linux_feedback_case_report(report: &LinuxFeedbackCaseReport) -> String {
    let mut out = format!(
        "VoxFlow Feedback Eval Case Saved\n\
         Case ID:     {}\n\
         Case Dir:    {}\n\
         DSP Audio:   {}\n\
         Case JSON:   {}\n\
         Manifest:    {}\n",
        report.saved_case.case_id,
        report.saved_case.case_dir.display(),
        report.saved_case.dsp_audio_path.display(),
        report.saved_case.case_json_path.display(),
        report.saved_case.manifest_path.display()
    );
    if let Some(ref raw_p) = report.saved_case.raw_mic_audio_path {
        out.push_str(&format!("Raw Audio:   {}\n", raw_p.display()));
    }
    if let Some(ref hf) = report.hf_upload {
        out.push_str(&format!(
            "HF Repo:     {}\n\
             HF Path:     {}\n\
             Dataset URL: {}\n",
            hf.repo_id, hf.remote_path, hf.dataset_url
        ));
    }
    out
}
