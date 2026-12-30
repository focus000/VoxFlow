#![forbid(unsafe_code)]

//! Pure `#![forbid(unsafe_code)]` domain statechart reducer, HUD projection,
//! formal invariant verifier, and zero-config voice IME session orchestrator.

pub mod grapheme;
pub mod hud;
pub mod invariants;
pub mod machine;
pub mod orchestrator;

pub use grapheme::{
    cluster_visual_columns, grapheme_indices, tail_slice_ghost_preview,
    truncate_utf8_grapheme_safe, GhostTailPreview,
};
pub use hud::{
    format_notice_message, format_tabular_elapsed, sanitize_meter_bars, synthesize_meter_bars,
    HudCapsuleGeometry, HudContextBadge, HudSignalKind, HudViewModel, HUD_CORNER_RADIUS_PT,
    HUD_GHOST_COLS_PER_LINE, HUD_GHOST_MAX_LINES,
};
pub use invariants::{
    ClipboardTransaction, GuardedClipboard, InvariantViolation, SimulatedHostShell,
};
pub use machine::{VoxSessionMachine, DOUBLE_TAP_WINDOW, NOTICE_WINDOW};
pub use orchestrator::{
    OrchestratorObserver, PassthroughPolishBackend, PreRollRingBuffer, VoxOrchestrator,
    VoxOrchestratorBuilder,
};
pub use voxflow_types::{
    AppContextProfile, ChineseScriptVariant, CommitObservation, ContextProvider, Decibels,
    HardwareCapabilities, HardwareTier, InjectionOutcome, LexiconEntry, Millis, NoticeKind,
    PolishBackend, PolishRequest, PolishResult, PolishTierUsed, QwenPolishMode, RawTranscript,
    RuntimeProfile, SampleRateHz, SessionId, SideEffect, SpeechEngine, SurroundingContext,
    TextInjector, TriggerMode, UndoStage, VadDecision, VadEngine, VoxError, VoxEvent, VoxResult,
    VoxSessionState,
};
