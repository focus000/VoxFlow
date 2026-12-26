use core::fmt;
use serde::{Deserialize, Serialize};

use crate::SessionId;

/// Canonical error classification across VoxFlow pure-Rust and FFI boundaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoxError {
    InvalidValue { field: &'static str, reason: String },
    HardwareProbe { detail: String },
    ModelLoad { model_id: String, detail: String },
    Inference { stage: &'static str, detail: String },
    AudioStream { detail: String },
    ContextUnavailable { detail: String },
    InjectionRejected { detail: String },
    LexiconStore { detail: String },
    Cancelled { session_id: SessionId },
}

impl VoxError {
    /// Maps an error variant to a negative C99 FFI status code (`0` = OK).
    pub const fn to_ffi_code(&self) -> i32 {
        match self {
            Self::InvalidValue { .. } => -1,
            Self::HardwareProbe { .. } => -2,
            Self::ModelLoad { .. } => -3,
            Self::Inference { .. } => -4,
            Self::AudioStream { .. } => -5,
            Self::ContextUnavailable { .. } => -6,
            Self::InjectionRejected { .. } => -7,
            Self::LexiconStore { .. } => -8,
            Self::Cancelled { .. } => -9,
        }
    }
}

impl fmt::Display for VoxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidValue { field, reason } => {
                write!(f, "invalid value for {field}: {reason}")
            }
            Self::HardwareProbe { detail } => write!(f, "hardware probe error: {detail}"),
            Self::ModelLoad { model_id, detail } => {
                write!(f, "failed to load model '{model_id}': {detail}")
            }
            Self::Inference { stage, detail } => {
                write!(f, "inference error in {stage}: {detail}")
            }
            Self::AudioStream { detail } => write!(f, "audio stream error: {detail}"),
            Self::ContextUnavailable { detail } => write!(f, "context unavailable: {detail}"),
            Self::InjectionRejected { detail } => write!(f, "text injection rejected: {detail}"),
            Self::LexiconStore { detail } => write!(f, "lexicon store error: {detail}"),
            Self::Cancelled { session_id } => {
                write!(f, "operation cancelled for session {}", session_id.as_u64())
            }
        }
    }
}

impl std::error::Error for VoxError {}

/// Convenience result alias using [`VoxError`].
pub type VoxResult<T> = Result<T, VoxError>;
