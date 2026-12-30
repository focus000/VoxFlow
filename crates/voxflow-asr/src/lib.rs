//! Dual-stage neural speech recognition (`Silero VAD` + `Streaming Zipformer` + `SenseVoiceSmall`),
//! Voxt `speechFree` / `trimEcho` anti-hallucination guards, and Apple CoreML ANE C99 VTable adapters.

pub mod guards;
pub mod ncnn_engine;
pub mod slm;
pub mod vad;
pub mod vtable_engine;
pub mod wav;

pub use guards::{
    detect_hotword_echo_tail, is_speech_free, verify_and_trim_echo, DEFAULT_SPEECH_FREE_FLOOR,
};
pub use ncnn_engine::NcnnSpeechEngine;
pub use slm::{build_local_polish_engine, build_local_polish_engine_auto, NcnnSlmRewriter};
pub use vad::NcnnSileroVad;
pub use voxflow_ncnn_sys::VF_NCNN_STATUS_OK;
pub use voxflow_types::{
    AsrModelSelection, RawTranscript, SpeechEngine, TokenSpan, VadDecision, VadEngine,
};
pub use vtable_engine::{
    ExternalVTableSpeechEngine, ExternalVTableVadEngine, VfExternalSpeechVTable,
    VfExternalVadVTable,
};
pub use wav::PcmWav;
