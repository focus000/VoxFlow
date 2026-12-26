//! Pure `VoxSessionState` reducer and zero-config voice IME session orchestrator.

pub use voxflow_asr::{SpeechEngine, VadEngine};
pub use voxflow_audio::SampleRateHz;
pub use voxflow_ctx::ContextProvider;
pub use voxflow_dict::CommitObservation;
pub use voxflow_hw::{HardwareCapabilities, HardwareTier, RuntimeProfile};
pub use voxflow_polish::PolishBackend;
pub use voxflow_types::{
    NoticeKind, SessionId, SideEffect, TriggerMode, UndoStage, VoxEvent, VoxSessionState,
};
