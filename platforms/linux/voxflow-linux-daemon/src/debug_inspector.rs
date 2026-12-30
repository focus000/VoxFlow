use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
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
use voxflow_hw::{auto_profile, ModelBundlePaths};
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

use crate::ipc::{resolve_lexicon_path, BeanStatusSummary, IpcContextPayload};

/// Maximum number of non-secure utterances retained on disk in `debug-captures`.
pub const MAX_DEBUG_CAPTURES: usize = 20;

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
        let engine = build_ncnn_speech_for_selection(profile.clone(), &bundles, valid)?;
        Ok(Self {
            profile,
            bundles,
            active_model: valid,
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

/// [`PolishBackend`] wrapper supporting live switching across `Auto`, `ForceOn`, `OffDeterministicOnly`, and `BypassRaw`.
#[derive(Clone)]
pub struct ConfigurableLinuxPolishBackend {
    mode: Arc<Mutex<QwenPolishMode>>,
    auto_engine: FastPolishEngine,
    deterministic_engine: FastPolishEngine,
    slm_rewriter: Option<Arc<dyn Tier3SlmRewriter>>,
    tap: Option<Arc<Mutex<UtteranceCaptureTap>>>,
}

impl ConfigurableLinuxPolishBackend {
    /// Builds a configurable Linux polish backend discovering `models/qwen3-0.6b-int8` when present.
    pub fn from_profile_and_bundle(
        profile: &RuntimeProfile,
        bundles: &ModelBundlePaths,
        mode: Arc<Mutex<QwenPolishMode>>,
        tap: Option<Arc<Mutex<UtteranceCaptureTap>>>,
    ) -> Self {
        let slm: Option<Arc<dyn Tier3SlmRewriter>> =
            NcnnSlmRewriter::from_bundle(profile, bundles)
                .map(|rewriter| rewriter as Arc<dyn Tier3SlmRewriter>);
        Self::with_slm_rewriter(mode, slm, tap)
    }

    /// Builds a configurable Linux polish backend with an explicit [`Tier3SlmRewriter`] hook.
    pub fn with_slm_rewriter(
        mode: Arc<Mutex<QwenPolishMode>>,
        slm_rewriter: Option<Arc<dyn Tier3SlmRewriter>>,
        tap: Option<Arc<Mutex<UtteranceCaptureTap>>>,
    ) -> Self {
        let auto_engine = match &slm_rewriter {
            Some(hook) => FastPolishEngine::with_slm_hook(Arc::clone(hook)),
            None => FastPolishEngine::new(),
        };
        Self {
            mode,
            auto_engine,
            deterministic_engine: FastPolishEngine::new(),
            slm_rewriter,
            tap,
        }
    }

    pub fn has_qwen_model(&self) -> bool {
        self.slm_rewriter.is_some()
    }

    pub fn mode(&self) -> QwenPolishMode {
        *self.mode.lock().expect("qwen mode mutex poisoned")
    }

    pub fn set_mode(&self, next: QwenPolishMode) {
        *self.mode.lock().expect("qwen mode mutex poisoned") = next;
    }

    fn polish_force_on(&self, request: &PolishRequest) -> VoxResult<PolishResult> {
        if request.surrounding.is_secure_field {
            return self.deterministic_engine.polish(request);
        }
        let Some(slm) = self.slm_rewriter.as_deref() else {
            return self.deterministic_engine.polish(request);
        };
        if matches!(
            request.profile,
            AppContextProfile::SelectedTextCommand { .. }
        ) {
            return self.auto_engine.polish(request);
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
            let slm_budget_ms = request.budget.as_u64().max(1_800);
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
        let result = match active_mode {
            QwenPolishMode::BypassRaw => PolishResult {
                polished_text: request.raw.text.trim().to_owned(),
                tier_used: PolishTierUsed::BypassPassthrough,
                latency: Millis::ZERO,
                applied_lexicon_terms: Vec::new(),
                stripped_filler_count: 0,
                resolved_backtrack: false,
            },
            QwenPolishMode::OffDeterministicOnly => self.deterministic_engine.polish(request)?,
            QwenPolishMode::ForceOn => self.polish_force_on(request)?,
            QwenPolishMode::Auto => {
                if request.surrounding.is_secure_field {
                    self.deterministic_engine.polish(request)?
                } else {
                    self.auto_engine.polish(request)?
                }
            }
        };

        if let Some(ref tap_arc) = self.tap {
            if let Ok(mut tap) = tap_arc.lock() {
                tap.seal_polish(request.surrounding.is_secure_field, active_mode, &result);
            }
        }
        Ok(result)
    }
}

/// Single cell in the `--ab-wav` side-by-side ASR × Qwen3-0.6B evaluation matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbWavMatrixEntry {
    pub asr_model: AsrModelSelection,
    pub asr_label: String,
    pub qwen_mode: QwenPolishMode,
    pub qwen_label: String,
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

/// Evaluates `SenseVoiceSmall-INT8` vs `StreamingZipformer Bilingual` × `Qwen Off` vs `Qwen Force On` on `wav_path`.
pub fn evaluate_ab_wav(wav_path: &Path, app_id: Option<&str>) -> VoxResult<AbWavReport> {
    let (_caps, profile) = auto_profile()?;
    let bundles = ModelBundlePaths::auto_discover(&profile)?;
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
    let mut zip_engine = NcnnSpeechEngine::zipformer_only(profile.clone(), &bundles)?;
    sense_engine.set_hotwords(&lexicon_entries)?;
    zip_engine.set_hotwords(&lexicon_entries)?;

    let slm_arc = NcnnSlmRewriter::from_bundle(&profile, &bundles);
    if let Some(ref slm) = slm_arc {
        let _ = slm.preload();
    }
    let qwen_model_installed = slm_arc.is_some();
    let slm_dyn: Option<Arc<dyn Tier3SlmRewriter>> =
        slm_arc.map(|r| r as Arc<dyn Tier3SlmRewriter>);

    let mode_holder = Arc::new(Mutex::new(QwenPolishMode::OffDeterministicOnly));
    let polish_backend =
        ConfigurableLinuxPolishBackend::with_slm_rewriter(Arc::clone(&mode_holder), slm_dyn, None);

    let asr_runs = [
        (
            AsrModelSelection::NcnnSenseVoiceInt8,
            run_single_asr_pass(&mut sense_engine, &mut vad, &conditioned_pcm)?,
        ),
        (
            AsrModelSelection::NcnnZipformerBilingual,
            run_single_asr_pass(&mut zip_engine, &mut vad, &conditioned_pcm)?,
        ),
    ];

    let qwen_modes = [QwenPolishMode::OffDeterministicOnly, QwenPolishMode::ForceOn];
    let mut entries = Vec::with_capacity(4);

    for (asr_sel, (raw_tx, asr_total_ms, asr_finalize_ms)) in asr_runs {
        for qwen_mode in qwen_modes {
            polish_backend.set_mode(qwen_mode);
            let req = PolishRequest {
                session_id: SessionId::INITIAL,
                raw: raw_tx.clone(),
                profile: context_profile.clone(),
                surrounding: surrounding.clone(),
                lexicon: lexicon_entries.clone(),
                budget: Millis::new(2_500),
            };
            let t_pol = Instant::now();
            let pol_res = polish_backend.polish(&req)?;
            let pol_elapsed = t_pol.elapsed();
            let polish_us = pol_elapsed.as_micros() as u64;
            let polish_ms = pol_elapsed.as_millis() as u64;

            entries.push(AbWavMatrixEntry {
                asr_model: asr_sel,
                asr_label: asr_sel.display_label().to_owned(),
                qwen_mode,
                qwen_label: qwen_mode.display_label().to_owned(),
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

    Ok(AbWavReport {
        wav_path: wav_path.display().to_string(),
        app_id: app.to_owned(),
        context_profile,
        audio_duration_ms,
        conditioned_rms_dbfs,
        hardware_tier: format!("{:?}", profile.tier),
        compute_backend: format!("{:?}", profile.backend),
        qwen_model_installed,
        entries,
    })
}

/// Formats an [`AbWavReport`] as an aligned monospace comparison table.
pub fn format_ab_wav_table(report: &AbWavReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "VoxFlow A/B WAV Evaluation\n\
         WAV:      {} ({} ms, {:.1} dBFS)\n\
         Context:  {} ({:?})\n\
         Hardware: {} ({}) | Qwen3-0.6B Installed: {}\n\n",
        report.wav_path,
        report.audio_duration_ms,
        report.conditioned_rms_dbfs,
        report.app_id,
        report.context_profile,
        report.hardware_tier,
        report.compute_backend,
        if report.qwen_model_installed { "yes" } else { "no" }
    ));

    out.push_str(&format!(
        "{:<26} | {:<14} | {:<22} | {:>8} | {:>9} | {:>8}\n",
        "ASR Model", "Qwen Mode", "Polish Tier", "ASR (ms)", "Polish", "Total"
    ));
    out.push_str(&"-".repeat(102));
    out.push('\n');

    for entry in &report.entries {
        let asr_short = match entry.asr_model {
            AsrModelSelection::NcnnSenseVoiceInt8 => "SenseVoiceSmall-INT8",
            AsrModelSelection::NcnnZipformerBilingual => "StreamingZipformer-Bi",
            other => other.as_slug(),
        };
        let qwen_short = match entry.qwen_mode {
            QwenPolishMode::OffDeterministicOnly => "Qwen Off",
            QwenPolishMode::ForceOn => "Qwen Force On",
            QwenPolishMode::Auto => "Qwen Auto",
            QwenPolishMode::BypassRaw => "Bypass Raw",
        };
        let polish_col = if entry.polish_ms == 0 {
            format!("{} us", entry.polish_us)
        } else {
            format!("{} ms", entry.polish_ms)
        };
        out.push_str(&format!(
            "{:<26} | {:<14} | {:<22} | {:>5} ms | {:>9} | {:>5} ms\n",
            asr_short,
            qwen_short,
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
