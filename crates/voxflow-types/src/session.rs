use serde::{Deserialize, Serialize};

use crate::{
    CommitObservation, Decibels, Millis, PolishRequest, PolishResult, RawTranscript, SessionId,
};

/// Single-hotkey activation mode determined by press duration (`220ms` hysteresis) or double-tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TriggerMode {
    PushToTalk,
    ToggleToTalk,
    HandsFreeLocked,
}

/// Locale-locked Chinese script variant enforced via OpenCC normalization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChineseScriptVariant {
    Simplified,
    TraditionalTw,
    TraditionalHk,
}

/// Snapshot of focused target application metadata and surrounding caret text.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SurroundingContext {
    pub app_name: String,
    pub app_id: String,
    pub window_title: String,
    pub locale: String,
    pub chinese_script: Option<ChineseScriptVariant>,
    pub cursor_before: String,
    pub cursor_after: String,
    pub selected_text: Option<String>,
    pub screen_context: Option<String>,
    pub screen_names: Vec<String>,
    pub workspace_files: Vec<String>,
    pub is_secure_field: bool,
    pub supports_inline_preedit: bool,
}

/// Automatic context classification controlling punctuation, casing, and rewrite rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppContextProfile {
    CodeIde { language_hint: Option<String> },
    TerminalCli,
    ChatMessaging,
    Email,
    ProseDocument,
    SelectedTextCommand { selected_text: String },
}

impl Default for AppContextProfile {
    fn default() -> Self {
        Self::ProseDocument
    }
}

/// Two-stage post-commit undo state (`Cmd/Ctrl+Z` within `4s` reverts polished text to raw ASR first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UndoStage {
    PolishedActive,
    RevertedToRaw,
}

/// Non-blocking 4-second HUD notice variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoticeKind {
    TargetRejectedCopiedToClipboard,
    MicDisconnectedCommittedPartial,
    MicrophonePermissionRequired,
    LexiconPromoted { term: String },
    EngineNotice { message: String },
}

/// Exhaustive domain state machine for a VoxFlow dictation lifecycle (zero scattered booleans).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum VoxSessionState {
    Idle,
    Capturing {
        id: SessionId,
        mode: TriggerMode,
        started_at: Millis,
        speech_detected: bool,
        context: AppContextProfile,
        surrounding: SurroundingContext,
        rms_db: Decibels,
        partial_raw: String,
    },
    Polishing {
        id: SessionId,
        return_to_hands_free: bool,
        context: AppContextProfile,
        surrounding: SurroundingContext,
        raw_transcript: RawTranscript,
    },
    Injecting {
        id: SessionId,
        return_to_hands_free: bool,
        raw_transcript: RawTranscript,
        polished_text: String,
    },
    CommittedWatch {
        id: SessionId,
        committed_at: Millis,
        raw_transcript: RawTranscript,
        polished_text: String,
        undo_stage: UndoStage,
        secure_bypass: bool,
    },
    Notice {
        kind: NoticeKind,
        expires_at: Millis,
    },
}

impl Default for VoxSessionState {
    fn default() -> Self {
        Self::Idle
    }
}

impl VoxSessionState {
    pub const fn active_session_id(&self) -> Option<SessionId> {
        match self {
            Self::Capturing { id, .. }
            | Self::Polishing { id, .. }
            | Self::Injecting { id, .. }
            | Self::CommittedWatch { id, .. } => Some(*id),
            Self::Idle | Self::Notice { .. } => None,
        }
    }

    pub const fn is_capturing_audio(&self) -> bool {
        matches!(self, Self::Capturing { .. })
    }

    /// `ZeroOrphanPreedit` invariant check: `Idle` never retains an active preedit string.
    pub fn has_active_preedit(&self) -> bool {
        match self {
            Self::Capturing { partial_raw, .. } => !partial_raw.is_empty(),
            Self::Polishing { raw_transcript, .. } => !raw_transcript.text.is_empty(),
            Self::Idle
            | Self::Injecting { .. }
            | Self::CommittedWatch { .. }
            | Self::Notice { .. } => false,
        }
    }
}

/// Pure input events consumed by the `VoxSessionState` reducer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum VoxEvent {
    TriggerDown {
        at: Millis,
        context: AppContextProfile,
        surrounding: SurroundingContext,
    },
    TriggerUp {
        at: Millis,
    },
    TriggerDoubleTap {
        at: Millis,
    },
    EscapePressed {
        at: Millis,
    },
    EnterPressed {
        at: Millis,
    },
    VadSpeechStart {
        session_id: SessionId,
        at: Millis,
    },
    VadSilencePause {
        session_id: SessionId,
        silence_duration: Millis,
        at: Millis,
    },
    AudioLevelUpdated {
        session_id: SessionId,
        rms_db: Decibels,
    },
    PartialTranscriptReady {
        session_id: SessionId,
        text: String,
    },
    FinalTranscriptReady {
        session_id: SessionId,
        transcript: RawTranscript,
    },
    PolishCompleted {
        session_id: SessionId,
        result: PolishResult,
    },
    CommitSucceeded {
        session_id: SessionId,
        at: Millis,
    },
    CommitRejectedFallbackCopied {
        session_id: SessionId,
        at: Millis,
    },
    UndoRequested {
        at: Millis,
    },
    SurroundingTextObserved {
        at: Millis,
        edited_text: String,
    },
    MicDisconnected {
        at: Millis,
    },
    TimerExpired {
        at: Millis,
    },
}

/// Declarative commands emitted by the pure session reducer for OS shells to execute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SideEffect {
    StartAudioCapture {
        session_id: SessionId,
        pre_roll: Millis,
    },
    StopAudioCapture {
        session_id: SessionId,
    },
    SealUtteranceForFinalAsr {
        session_id: SessionId,
    },
    RunFastPolish {
        session_id: SessionId,
        request: Box<PolishRequest>,
    },
    CancelInFlightWork {
        session_id: SessionId,
    },
    UpdateInlinePreedit {
        text: String,
    },
    ClearInlinePreedit,
    CommitPolishedText {
        text: String,
        replace_selection: bool,
    },
    ReplaceCommittedWithRaw {
        polished_text: String,
        raw_text: String,
    },
    CopyToClipboardFallback {
        text: String,
    },
    RecordCommitObservation {
        observation: CommitObservation,
    },
    RenderHud,
    DismissHud,
}
