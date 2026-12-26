//! Dual-stage neural speech recognition (`Silero VAD` + `Streaming Zipformer` + `SenseVoiceSmall`).

pub use voxflow_ncnn_sys::VF_NCNN_STATUS_OK;
pub use voxflow_types::{RawTranscript, SpeechEngine, TokenSpan, VadDecision, VadEngine};
