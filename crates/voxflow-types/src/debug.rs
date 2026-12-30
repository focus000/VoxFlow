use serde::{Deserialize, Serialize};

use crate::{Decibels, VoxError, VoxResult};

/// Selectable ASR backend/model variant for live dictation and A/B debug inspection (`0..=4`).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsrModelSelection {
    #[default]
    Auto = 0,
    CoreMlSenseVoiceAne = 1,
    NcnnSenseVoiceInt8 = 2,
    NcnnZipformerBilingual = 3,
    AppleOnDeviceSpeech = 4,
}

impl AsrModelSelection {
    /// Returns the C99 `VfAsrModelTag` integer discriminant (`0..=4`).
    pub const fn discriminant_u32(self) -> u32 {
        self as u32
    }

    /// Parses a C99 `VfAsrModelTag` integer discriminant (`0..=4`).
    pub fn from_u32(tag: u32) -> VoxResult<Self> {
        match tag {
            0 => Ok(Self::Auto),
            1 => Ok(Self::CoreMlSenseVoiceAne),
            2 => Ok(Self::NcnnSenseVoiceInt8),
            3 => Ok(Self::NcnnZipformerBilingual),
            4 => Ok(Self::AppleOnDeviceSpeech),
            _ => Err(VoxError::InvalidValue {
                field: "AsrModelSelection",
                reason: format!("unknown ASR model tag {tag}"),
            }),
        }
    }

    /// Stable CLI/IPC slug identifier.
    pub const fn as_slug(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::CoreMlSenseVoiceAne => "coreml-sense-voice-ane",
            Self::NcnnSenseVoiceInt8 => "ncnn-sense-voice-int8",
            Self::NcnnZipformerBilingual => "ncnn-zipformer-bilingual",
            Self::AppleOnDeviceSpeech => "apple-on-device-speech",
        }
    }

    /// Parses a CLI/IPC slug identifier.
    pub fn from_slug(slug: &str) -> VoxResult<Self> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Ok(Self::Auto),
            "coreml" | "coreml-ane" | "coreml-sense-voice" | "coreml-sense-voice-ane" => {
                Ok(Self::CoreMlSenseVoiceAne)
            }
            "sense-voice" | "sense-voice-int8" | "ncnn-sense-voice" | "ncnn-sense-voice-int8" => {
                Ok(Self::NcnnSenseVoiceInt8)
            }
            "zipformer"
            | "zipformer-bilingual"
            | "streaming-zipformer"
            | "ncnn-zipformer"
            | "ncnn-zipformer-bilingual" => Ok(Self::NcnnZipformerBilingual),
            "apple" | "apple-speech" | "apple-on-device-speech" => Ok(Self::AppleOnDeviceSpeech),
            other => Err(VoxError::InvalidValue {
                field: "AsrModelSelection",
                reason: format!("unknown ASR model slug '{other}'"),
            }),
        }
    }

    /// Human-readable engineering display label for Debug Inspector UIs.
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto · Platform Optimal",
            Self::CoreMlSenseVoiceAne => "CoreML ANE · SenseVoiceSmall-INT8",
            Self::NcnnSenseVoiceInt8 => "ncnn · SenseVoiceSmall-INT8",
            Self::NcnnZipformerBilingual => "ncnn · Streaming Zipformer Bilingual",
            Self::AppleOnDeviceSpeech => "Apple Speech · On-Device Recognizer",
        }
    }
}

/// Runtime Qwen3-0.6B neural polish execution policy (`0..=3`).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QwenPolishMode {
    #[default]
    Auto = 0,
    ForceOn = 1,
    OffDeterministicOnly = 2,
    BypassRaw = 3,
}

impl QwenPolishMode {
    /// Returns the C99 `VfQwenModeTag` integer discriminant (`0..=3`).
    pub const fn discriminant_u32(self) -> u32 {
        self as u32
    }

    /// Parses a C99 `VfQwenModeTag` integer discriminant (`0..=3`).
    pub fn from_u32(tag: u32) -> VoxResult<Self> {
        match tag {
            0 => Ok(Self::Auto),
            1 => Ok(Self::ForceOn),
            2 => Ok(Self::OffDeterministicOnly),
            3 => Ok(Self::BypassRaw),
            _ => Err(VoxError::InvalidValue {
                field: "QwenPolishMode",
                reason: format!("unknown Qwen polish mode tag {tag}"),
            }),
        }
    }

    /// Stable CLI/IPC slug identifier.
    pub const fn as_slug(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ForceOn => "on",
            Self::OffDeterministicOnly => "off",
            Self::BypassRaw => "bypass",
        }
    }

    /// Parses a CLI/IPC slug identifier.
    pub fn from_slug(slug: &str) -> VoxResult<Self> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Ok(Self::Auto),
            "on" | "force" | "force-on" | "always" => Ok(Self::ForceOn),
            "off" | "fast" | "deterministic" | "rule-only" => Ok(Self::OffDeterministicOnly),
            "bypass" | "raw" | "none" => Ok(Self::BypassRaw),
            other => Err(VoxError::InvalidValue {
                field: "QwenPolishMode",
                reason: format!("unknown Qwen polish mode slug '{other}'"),
            }),
        }
    }

    /// Human-readable engineering display label for Debug Inspector UIs.
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto · Smart Router + Qwen3-0.6B",
            Self::ForceOn => "Force On · Always Run Qwen3-0.6B",
            Self::OffDeterministicOnly => "Off · Deterministic FastPolish Only",
            Self::BypassRaw => "Bypass · Raw ASR Output",
        }
    }
}

/// Selectable Qwen3-0.6B execution engine variant (`0..=2`).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QwenBackendSelection {
    #[default]
    Auto = 0,
    CoreMlQwenAne = 1,
    NcnnQwenInt8 = 2,
}

impl QwenBackendSelection {
    /// Returns the C99 `VfQwenBackendTag` integer discriminant (`0..=2`).
    pub const fn discriminant_u32(self) -> u32 {
        self as u32
    }

    /// Parses a C99 `VfQwenBackendTag` integer discriminant (`0..=2`).
    pub fn from_u32(tag: u32) -> VoxResult<Self> {
        match tag {
            0 => Ok(Self::Auto),
            1 => Ok(Self::CoreMlQwenAne),
            2 => Ok(Self::NcnnQwenInt8),
            _ => Err(VoxError::InvalidValue {
                field: "QwenBackendSelection",
                reason: format!("unknown Qwen backend tag {tag}"),
            }),
        }
    }

    /// Stable CLI/IPC slug identifier.
    pub const fn as_slug(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::CoreMlQwenAne => "coreml-qwen3-0.6b-ane",
            Self::NcnnQwenInt8 => "ncnn-qwen3-0.6b-int8",
        }
    }

    /// Parses a CLI/IPC slug identifier.
    pub fn from_slug(slug: &str) -> VoxResult<Self> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Ok(Self::Auto),
            "coreml" | "ane" | "coreml-qwen3-0.6b-ane" => Ok(Self::CoreMlQwenAne),
            "ncnn" | "cpu" | "ncnn-qwen3-0.6b-int8" => Ok(Self::NcnnQwenInt8),
            other => Err(VoxError::InvalidValue {
                field: "QwenBackendSelection",
                reason: format!("unknown Qwen backend slug '{other}'"),
            }),
        }
    }

    /// Human-readable engineering display label for Debug Inspector UIs.
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto · Platform Default",
            Self::CoreMlQwenAne => "CoreML ANE · Qwen3-0.6B-LUT6",
            Self::NcnnQwenInt8 => "ncnn CPU · Qwen3-0.6B-INT8",
        }
    }
}

/// Origin of an inspected audio utterance (`0..=2`).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCaptureSourceKind {
    #[default]
    LocalMicrophone = 0,
    AnkerBeanBle = 1,
    ReplayWav = 2,
}

/// Combined runtime pipeline override configuration controlled from the Debug Inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PipelineOverrideConfig {
    pub asr_model: AsrModelSelection,
    pub qwen_mode: QwenPolishMode,
    pub qwen_backend: QwenBackendSelection,
}

impl PipelineOverrideConfig {
    /// True when all selectors are at their zero-config `Auto` defaults.
    pub const fn is_default(&self) -> bool {
        matches!(self.asr_model, AsrModelSelection::Auto)
            && matches!(self.qwen_mode, QwenPolishMode::Auto)
            && matches!(self.qwen_backend, QwenBackendSelection::Auto)
    }
}

/// Live Anker Soundcore Work (`D3200`) BLE Opus stream and unconditioned raw PCM debug telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BeanStreamDebugStats {
    pub active_file_id: Option<u32>,
    pub last_sequence: Option<u32>,
    pub opus_packets_decoded: u64,
    pub opus_corrupt_packets: u32,
    pub raw_rms_db: Decibels,
    pub conditioned_rms_db: Decibels,
    pub buffered_raw_samples: usize,
}

impl Default for BeanStreamDebugStats {
    fn default() -> Self {
        Self {
            active_file_id: None,
            last_sequence: None,
            opus_packets_decoded: 0,
            opus_corrupt_packets: 0,
            raw_rms_db: Decibels::SILENCE_FLOOR,
            conditioned_rms_db: Decibels::SILENCE_FLOOR,
            buffered_raw_samples: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_selection_tags_and_slugs_roundtrip() {
        for tag in 0..=4 {
            let m = AsrModelSelection::from_u32(tag).unwrap();
            assert_eq!(m.discriminant_u32(), tag);
            assert_eq!(AsrModelSelection::from_slug(m.as_slug()).unwrap(), m);
        }
        assert!(AsrModelSelection::from_u32(99).is_err());

        for tag in 0..=3 {
            let q = QwenPolishMode::from_u32(tag).unwrap();
            assert_eq!(q.discriminant_u32(), tag);
            assert_eq!(QwenPolishMode::from_slug(q.as_slug()).unwrap(), q);
        }
        assert!(QwenPolishMode::from_u32(99).is_err());

        for tag in 0..=2 {
            let b = QwenBackendSelection::from_u32(tag).unwrap();
            assert_eq!(b.discriminant_u32(), tag);
            assert_eq!(QwenBackendSelection::from_slug(b.as_slug()).unwrap(), b);
        }
        assert!(QwenBackendSelection::from_u32(99).is_err());

        assert!(PipelineOverrideConfig::default().is_default());
    }
}
