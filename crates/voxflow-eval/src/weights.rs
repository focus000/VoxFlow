use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use voxflow_types::{AsrModelSelection, QwenBackendSelection};

use crate::magpie::MagpieAudioTransport;

pub const NOMINAL_NCNN_SILERO_VAD_BYTES: u64 = 317_937;
pub const NOMINAL_NCNN_SENSE_VOICE_INT8_BYTES: u64 = 233_874_624;
pub const NOMINAL_NCNN_ZIPFORMER_BILINGUAL_BYTES: u64 = 73_718_257;
pub const NOMINAL_NCNN_QWEN3_ASR_0_6B_INT8_BYTES: u64 = 1_156_069_634;
pub const NOMINAL_NCNN_QWEN3_ASR_1_7B_INT8_BYTES: u64 = 2_759_257_582;
pub const NOMINAL_COREML_SENSE_VOICE_ANE_BYTES: u64 = 240_977_067;
pub const NOMINAL_APPLE_ON_DEVICE_SPEECH_BYTES: u64 = 157_286_400;

pub const NOMINAL_NCNN_QWEN3_0_6B_INT8_BYTES: u64 = 782_619_049;
pub const NOMINAL_NCNN_QWEN35_2B_INT8_BYTES: u64 = 2_484_346_227;
pub const NOMINAL_NCNN_QWEN35_4B_INT8_BYTES: u64 = 5_033_164_800;
pub const NOMINAL_COREML_QWEN3_0_6B_ANE_BYTES: u64 = 773_474_820;
pub const NOMINAL_COREML_QWEN3_4B_ANE_BYTES: u64 = 3_072_328_654;

/// ASR target evaluated in a single-utterance or multi-clip matrix run.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EvalAsrTarget {
    Local {
        selection: AsrModelSelection,
    },
    Magpie {
        model_id: String,
        #[serde(default)]
        transport: Option<MagpieAudioTransport>,
    },
}

impl EvalAsrTarget {
    /// Parses a CLI/JSON target specifier such as `"ncnn-sense-voice-int8"`, `"magpie:openai/gpt-4o-transcribe"`,
    /// or `"qwen-cn/qwen3-asr-flash"`.
    pub fn parse_spec(spec: &str) -> voxflow_types::VoxResult<Self> {
        let trimmed = spec.trim();
        if let Some(rest) = trimmed.strip_prefix("magpie-transcribe:") {
            return Ok(Self::Magpie {
                model_id: rest.trim().to_owned(),
                transport: Some(MagpieAudioTransport::AudioTranscriptions),
            });
        }
        if let Some(rest) = trimmed.strip_prefix("magpie-chat-uri:") {
            return Ok(Self::Magpie {
                model_id: rest.trim().to_owned(),
                transport: Some(MagpieAudioTransport::ChatInputAudio { use_data_uri: true }),
            });
        }
        if let Some(rest) = trimmed.strip_prefix("magpie-chat-b64:") {
            return Ok(Self::Magpie {
                model_id: rest.trim().to_owned(),
                transport: Some(MagpieAudioTransport::ChatInputAudio {
                    use_data_uri: false,
                }),
            });
        }
        if let Some(rest) = trimmed.strip_prefix("magpie:") {
            return Ok(Self::Magpie {
                model_id: rest.trim().to_owned(),
                transport: None,
            });
        }
        if let Ok(selection) = AsrModelSelection::from_slug(trimmed) {
            return Ok(Self::Local { selection });
        }
        if trimmed.contains('/') {
            return Ok(Self::Magpie {
                model_id: trimmed.to_owned(),
                transport: None,
            });
        }
        Err(voxflow_types::VoxError::InvalidValue {
            field: "EvalAsrTarget",
            reason: format!(
                "unrecognized ASR target '{trimmed}' (use local slug or 'magpie:<model_id>')"
            ),
        })
    }

    /// Stable machine identifier for charts and matrix keys.
    pub fn id_slug(&self) -> String {
        match self {
            Self::Local { selection } => selection.as_slug().to_owned(),
            Self::Magpie { model_id, .. } => format!("magpie-asr:{}", model_id.trim()),
        }
    }

    /// Compact human-readable display label.
    pub fn display_label(&self) -> String {
        match self {
            Self::Local { selection } => match selection {
                AsrModelSelection::Auto => "Auto Local ASR".to_owned(),
                AsrModelSelection::CoreMlSenseVoiceAne => "SenseVoice-INT8 ANE".to_owned(),
                AsrModelSelection::NcnnSenseVoiceInt8 => "SenseVoice-INT8 ncnn".to_owned(),
                AsrModelSelection::NcnnZipformerBilingual => "Zipformer-Bilingual ncnn".to_owned(),
                AsrModelSelection::AppleOnDeviceSpeech => "Apple On-Device Speech".to_owned(),
                AsrModelSelection::NcnnQwen3Asr0_6bInt8 => "Qwen3-ASR-0.6B-INT8".to_owned(),
                AsrModelSelection::NcnnQwen3Asr1_7bInt8 => "Qwen3-ASR-1.7B-INT8".to_owned(),
            },
            Self::Magpie { model_id, .. } => format!("Magpie · {}", model_id.trim()),
        }
    }

    /// True when routed through the remote/loopback Magpie gateway.
    pub const fn is_magpie(&self) -> bool {
        matches!(self, Self::Magpie { .. })
    }
}

/// Post-ASR polish target evaluated in a single-utterance or multi-clip matrix run.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EvalPolishTarget {
    BypassRaw,
    DeterministicFastPolish,
    LocalSlm { backend: QwenBackendSelection },
    MagpieChat { model_id: String },
}

impl EvalPolishTarget {
    /// Parses a CLI/JSON polish specifier (`"bypass"`, `"deterministic"`, `"ncnn-qwen3.5-2b-int8"`, `"magpie:openai/gpt-4.1-mini"`).
    pub fn parse_spec(spec: &str) -> voxflow_types::VoxResult<Self> {
        let trimmed = spec.trim();
        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "bypass" | "raw" | "none" | "bypass-raw" => return Ok(Self::BypassRaw),
            "fast" | "fastpolish" | "fast-polish" | "deterministic" | "rule-only" | "off" => {
                return Ok(Self::DeterministicFastPolish);
            }
            _ => {}
        }
        if let Some(rest) = trimmed.strip_prefix("magpie:") {
            return Ok(Self::MagpieChat {
                model_id: rest.trim().to_owned(),
            });
        }
        if let Ok(backend) = QwenBackendSelection::from_slug(trimmed) {
            return Ok(Self::LocalSlm { backend });
        }
        if trimmed.contains('/') {
            return Ok(Self::MagpieChat {
                model_id: trimmed.to_owned(),
            });
        }
        Err(voxflow_types::VoxError::InvalidValue {
            field: "EvalPolishTarget",
            reason: format!(
                "unrecognized polish target '{trimmed}' (use 'bypass', 'deterministic', local SLM slug, or 'magpie:<model_id>')"
            ),
        })
    }

    /// Stable machine identifier for charts and matrix keys.
    pub fn id_slug(&self) -> String {
        match self {
            Self::BypassRaw => "bypass-raw".to_owned(),
            Self::DeterministicFastPolish => "fast-polish".to_owned(),
            Self::LocalSlm { backend } => backend.as_slug().to_owned(),
            Self::MagpieChat { model_id } => format!("magpie-polish:{}", model_id.trim()),
        }
    }

    /// Compact human-readable display label.
    pub fn display_label(&self) -> String {
        match self {
            Self::BypassRaw => "Raw Bypass".to_owned(),
            Self::DeterministicFastPolish => "FastPolish".to_owned(),
            Self::LocalSlm { backend } => match backend {
                QwenBackendSelection::Auto => "Auto Local Qwen".to_owned(),
                QwenBackendSelection::CoreMlQwenAne => "Qwen3-0.6B-LUT6 ANE".to_owned(),
                QwenBackendSelection::NcnnQwenInt8 => "Qwen3-0.6B-INT8 ncnn".to_owned(),
                QwenBackendSelection::CoreMlQwen3_4bAne => "Qwen3-4B-LUT4 ANE".to_owned(),
                QwenBackendSelection::NcnnQwen35_2bInt8 => "Qwen3.5-2B-INT8".to_owned(),
                QwenBackendSelection::NcnnQwen35_4bInt8 => "Qwen3.5-4B-INT8".to_owned(),
            },
            Self::MagpieChat { model_id } => format!("Magpie · {}", model_id.trim()),
        }
    }

    /// True when routed through the remote/loopback Magpie chat polish endpoint.
    pub const fn is_magpie(&self) -> bool {
        matches!(self, Self::MagpieChat { .. })
    }
}

/// Combined weight measurement for an `(EvalAsrTarget, EvalPolishTarget)` pipeline cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineWeightSummary {
    pub is_cloud_reference: bool,
    pub total_weight_bytes: Option<u64>,
    pub asr_weight_bytes: Option<u64>,
    pub polish_weight_bytes: Option<u64>,
    pub measured_on_disk: bool,
}

/// Discovers the CoreML ANE bundle directory when present on macOS or inside a repo checkout.
pub fn discover_coreml_models_dir(models_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(env_dir) = env::var_os("VOXFLOW_COREML_MODELS_DIR").filter(|s| !s.is_empty()) {
        let p = PathBuf::from(env_dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    if let Some(m) = models_dir {
        let sub = m.join("coreml-ane");
        if sub.is_dir() {
            return Some(sub);
        }
    }
    if let Some(home) = env::var_os("HOME").filter(|s| !s.is_empty()) {
        let user_dir = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("VoxFlow")
            .join("CoreMLModels");
        if user_dir.is_dir() {
            return Some(user_dir);
        }
    }
    let sys_dir = Path::new("/Library/Application Support/VoxFlow/CoreMLModels");
    if sys_dir.is_dir() {
        return Some(sys_dir.to_path_buf());
    }
    if let Ok(cwd) = env::current_dir() {
        let repo_dir = cwd.join("models").join("coreml-ane");
        if repo_dir.is_dir() {
            return Some(repo_dir);
        }
    }
    None
}

fn sum_path_bytes_excluding_test_wavs(path: &Path) -> Option<u64> {
    if path.is_file() {
        return fs::metadata(path).ok().map(|m| m.len());
    }
    if !path.is_dir() {
        return None;
    }
    let mut total = 0_u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str == "test_wavs" || name_str == ".DS_Store" {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                if let Ok(meta) = entry.metadata() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    (total > 0).then_some(total)
}

/// Computes actual on-disk byte size for a local [`AsrModelSelection`] bundle (`(bytes, measured_on_disk)`),
/// falling back to documented nominal byte constants only when the bundle is not yet downloaded locally.
pub fn compute_asr_bundle_bytes(
    selection: AsrModelSelection,
    models_dir: Option<&Path>,
    coreml_dir: Option<&Path>,
) -> (u64, bool) {
    let resolved = match selection {
        AsrModelSelection::Auto => {
            if cfg!(target_os = "macos")
                && coreml_dir
                    .map(|d| d.join("SenseVoiceSmall_int8.mlmodelc").is_dir())
                    .unwrap_or(false)
            {
                AsrModelSelection::CoreMlSenseVoiceAne
            } else {
                AsrModelSelection::NcnnSenseVoiceInt8
            }
        }
        other => other,
    };

    match resolved {
        AsrModelSelection::CoreMlSenseVoiceAne => {
            if let Some(cdir) = coreml_dir {
                let sv = sum_path_bytes_excluding_test_wavs(&cdir.join("SenseVoiceSmall_int8.mlmodelc"));
                if let Some(sv_bytes) = sv {
                    let pre = sum_path_bytes_excluding_test_wavs(
                        &cdir.join("SenseVoicePreprocessor.mlmodelc"),
                    )
                    .unwrap_or(0);
                    let vad = sum_path_bytes_excluding_test_wavs(
                        &cdir.join("silero-vad-unified-256ms-v6.2.1.mlmodelc"),
                    )
                    .unwrap_or(0);
                    let vocab = sum_path_bytes_excluding_test_wavs(&cdir.join("vocab.json"))
                        .unwrap_or(0);
                    return (sv_bytes + pre + vad + vocab, true);
                }
            }
            (NOMINAL_COREML_SENSE_VOICE_ANE_BYTES, false)
        }
        AsrModelSelection::AppleOnDeviceSpeech => (NOMINAL_APPLE_ON_DEVICE_SPEECH_BYTES, false),
        AsrModelSelection::NcnnSenseVoiceInt8 => measure_ncnn_asr_with_vad(
            models_dir,
            "sense-voice-int8",
            NOMINAL_NCNN_SENSE_VOICE_INT8_BYTES,
        ),
        AsrModelSelection::NcnnZipformerBilingual => measure_ncnn_asr_with_vad(
            models_dir,
            "streaming-zipformer-small",
            NOMINAL_NCNN_ZIPFORMER_BILINGUAL_BYTES,
        ),
        AsrModelSelection::NcnnQwen3Asr0_6bInt8 => measure_ncnn_asr_with_vad(
            models_dir,
            "qwen3-asr-0.6b-int8",
            NOMINAL_NCNN_QWEN3_ASR_0_6B_INT8_BYTES,
        ),
        AsrModelSelection::NcnnQwen3Asr1_7bInt8 => measure_ncnn_asr_with_vad(
            models_dir,
            "qwen3-asr-1.7b-int8",
            NOMINAL_NCNN_QWEN3_ASR_1_7B_INT8_BYTES,
        ),
        AsrModelSelection::Auto => (NOMINAL_NCNN_SENSE_VOICE_INT8_BYTES, false),
    }
}

fn measure_ncnn_asr_with_vad(
    models_dir: Option<&Path>,
    subdir: &str,
    nominal_bytes: u64,
) -> (u64, bool) {
    if let Some(mdir) = models_dir {
        if let Some(asr_bytes) = sum_path_bytes_excluding_test_wavs(&mdir.join(subdir)) {
            let vad_bytes = sum_path_bytes_excluding_test_wavs(&mdir.join("silero-vad"))
                .unwrap_or(NOMINAL_NCNN_SILERO_VAD_BYTES);
            return (asr_bytes + vad_bytes, true);
        }
    }
    (nominal_bytes, false)
}

/// Computes actual on-disk byte size for a local [`QwenBackendSelection`] SLM bundle (`(bytes, measured_on_disk)`),
/// falling back to documented nominal byte constants only when the bundle is not yet downloaded locally.
pub fn compute_slm_bundle_bytes(
    backend: QwenBackendSelection,
    models_dir: Option<&Path>,
    coreml_dir: Option<&Path>,
) -> (u64, bool) {
    let resolved = match backend {
        QwenBackendSelection::Auto => {
            if cfg!(target_os = "macos")
                && coreml_dir
                    .map(|d| d.join("qwen3-0.6b-ane").is_dir())
                    .unwrap_or(false)
            {
                QwenBackendSelection::CoreMlQwenAne
            } else if models_dir
                .map(|d| d.join("qwen3.5-2b-int8").is_dir())
                .unwrap_or(false)
            {
                QwenBackendSelection::NcnnQwen35_2bInt8
            } else if models_dir
                .map(|d| d.join("qwen3.5-4b-int8").is_dir())
                .unwrap_or(false)
            {
                QwenBackendSelection::NcnnQwen35_4bInt8
            } else {
                QwenBackendSelection::NcnnQwenInt8
            }
        }
        other => other,
    };

    match resolved {
        QwenBackendSelection::CoreMlQwenAne => measure_single_bundle(
            coreml_dir,
            "qwen3-0.6b-ane",
            NOMINAL_COREML_QWEN3_0_6B_ANE_BYTES,
        ),
        QwenBackendSelection::CoreMlQwen3_4bAne => measure_single_bundle(
            coreml_dir,
            "qwen3-4b-ane",
            NOMINAL_COREML_QWEN3_4B_ANE_BYTES,
        ),
        QwenBackendSelection::NcnnQwenInt8 => measure_single_bundle(
            models_dir,
            "qwen3-0.6b-int8",
            NOMINAL_NCNN_QWEN3_0_6B_INT8_BYTES,
        ),
        QwenBackendSelection::NcnnQwen35_2bInt8 => measure_single_bundle(
            models_dir,
            "qwen3.5-2b-int8",
            NOMINAL_NCNN_QWEN35_2B_INT8_BYTES,
        ),
        QwenBackendSelection::NcnnQwen35_4bInt8 => measure_single_bundle(
            models_dir,
            "qwen3.5-4b-int8",
            NOMINAL_NCNN_QWEN35_4B_INT8_BYTES,
        ),
        QwenBackendSelection::Auto => (NOMINAL_NCNN_QWEN3_0_6B_INT8_BYTES, false),
    }
}

fn measure_single_bundle(
    base_dir: Option<&Path>,
    subdir: &str,
    nominal_bytes: u64,
) -> (u64, bool) {
    if let Some(dir) = base_dir {
        if let Some(bytes) = sum_path_bytes_excluding_test_wavs(&dir.join(subdir)) {
            return (bytes, true);
        }
    }
    (nominal_bytes, false)
}

/// Computes the combined `(ASR + active SLM)` byte footprint for `(asr, polish)`, returning
/// `total_weight_bytes: None` (`is_cloud_reference: true`) whenever either stage uses Magpie.
pub fn compute_model_bundle_bytes(
    models_dir: Option<&Path>,
    coreml_dir: Option<&Path>,
    asr: &EvalAsrTarget,
    polish: &EvalPolishTarget,
) -> PipelineWeightSummary {
    let resolved_coreml = coreml_dir
        .map(Path::to_path_buf)
        .or_else(|| discover_coreml_models_dir(models_dir));

    let (asr_bytes, asr_measured) = match asr {
        EvalAsrTarget::Local { selection } => {
            let (b, m) = compute_asr_bundle_bytes(*selection, models_dir, resolved_coreml.as_deref());
            (Some(b), m)
        }
        EvalAsrTarget::Magpie { .. } => (None, false),
    };

    let (polish_bytes, polish_measured) = match polish {
        EvalPolishTarget::BypassRaw | EvalPolishTarget::DeterministicFastPolish => (Some(0), true),
        EvalPolishTarget::LocalSlm { backend } => {
            let (b, m) = compute_slm_bundle_bytes(*backend, models_dir, resolved_coreml.as_deref());
            (Some(b), m)
        }
        EvalPolishTarget::MagpieChat { .. } => (None, false),
    };

    if asr.is_magpie() || polish.is_magpie() {
        return PipelineWeightSummary {
            is_cloud_reference: true,
            total_weight_bytes: None,
            asr_weight_bytes: asr_bytes,
            polish_weight_bytes: polish_bytes,
            measured_on_disk: false,
        };
    }

    let total = asr_bytes.unwrap_or(0).saturating_add(polish_bytes.unwrap_or(0));
    PipelineWeightSummary {
        is_cloud_reference: false,
        total_weight_bytes: Some(total),
        asr_weight_bytes: asr_bytes,
        polish_weight_bytes: polish_bytes,
        measured_on_disk: asr_measured && polish_measured,
    }
}
