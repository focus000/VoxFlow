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
    resolve_lexicon_path, resolve_voxflow_data_dir, BeanStatusSummary, IpcContextPayload,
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
        };

        self.records.insert(0, record.clone());
        self.evict_overflow();
        self.reconcile_orphan_wavs();
        self.save_index_atomic()?;
        self.revision = self.revision.saturating_add(1);
        Ok(record)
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

/// Optional quantized `ncnn` model bundles downloadable via `--download-model`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DownloadableModelBundle {
    Qwen3Asr0_6bInt8,
    Qwen3Asr1_7bInt8,
    Qwen35_2bInt8,
    Qwen35_4bInt8,
}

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
    /// Stable CLI slug identifier (`qwen3-asr-0.6b-int8`, `qwen3-asr-1.7b-int8`, `qwen3.5-2b-int8`, `qwen3.5-4b-int8`).
    pub const fn as_slug(self) -> &'static str {
        match self {
            Self::Qwen3Asr0_6bInt8 => "qwen3-asr-0.6b-int8",
            Self::Qwen3Asr1_7bInt8 => "qwen3-asr-1.7b-int8",
            Self::Qwen35_2bInt8 => "qwen3.5-2b-int8",
            Self::Qwen35_4bInt8 => "qwen3.5-4b-int8",
        }
    }

    /// Parses a CLI `--download-model` bundle identifier.
    pub fn from_slug(raw: &str) -> VoxResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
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
                    "unknown downloadable model '{other}'; expected qwen3-asr-0.6b-int8, qwen3-asr-1.7b-int8, qwen3.5-2b-int8, or qwen3.5-4b-int8"
                ),
            }),
        }
    }

    /// Local subdirectory name under `models/`.
    pub const fn target_subdir(self) -> &'static str {
        self.as_slug()
    }

    /// Upstream directory name under `https://mirrors.sdu.edu.cn/ncnn_modelzoo/`.
    pub const fn mirror_subdir(self) -> &'static str {
        match self {
            Self::Qwen3Asr0_6bInt8 => "qwen3_asr_0.6b_int8",
            Self::Qwen3Asr1_7bInt8 => "qwen3_asr_1.7b_int8",
            Self::Qwen35_2bInt8 => "qwen3.5_2b_int8",
            Self::Qwen35_4bInt8 => "qwen3.5_4b_int8",
        }
    }

    /// Required file manifest `(filename, minimum_bytes)` for this bundle.
    pub const fn files(self) -> &'static [(&'static str, u64)] {
        match self {
            Self::Qwen3Asr0_6bInt8 => QWEN3_ASR_0_6B_FILES,
            Self::Qwen3Asr1_7bInt8 => QWEN3_ASR_1_7B_FILES,
            Self::Qwen35_2bInt8 => QWEN35_2B_FILES,
            Self::Qwen35_4bInt8 => QWEN35_4B_FILES,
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
    let bundle_mirror_url = format!("{trimmed_base}/{}", bundle.mirror_subdir());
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

/// Resolves the writable `models/` directory and downloads `bundle` from `ncnn_modelzoo`.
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
    download_optional_model_bundle_from_mirror(bundle, &models_root, &base_url, true, quiet)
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
/// against `Qwen Off` and every installed `ncnn` Qwen SLM backend (`0.6B`, `3.5-2B`, `3.5-4B`).
pub fn run_wav_ab_matrix(wav_path: &Path, app_id: Option<&str>) -> VoxResult<AbWavReport> {
    let (_caps, profile) = auto_profile()?;
    let bundles = ModelBundlePaths::auto_discover(&profile)?;
    let installed_asr_models = detect_installed_linux_asr_models(&bundles.models_root);
    let installed_qwen_backends = detect_installed_linux_qwen_backends(&bundles.models_root);

    let mut conditioned_pcm = read_wav_16khz_mono(wav_path)?;
    let audio_duration_ms = (conditioned_pcm.len() as u64).saturating_mul(1_000) / 16_000;

    let mut chain = VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);
    for chunk in conditioned_pcm.chunks_mut(512) {
        let _ = chain.process_in_place(chunk);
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

    Ok(AbWavReport {
        wav_path: wav_path.display().to_string(),
        app_id: app.to_owned(),
        context_profile,
        audio_duration_ms,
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
