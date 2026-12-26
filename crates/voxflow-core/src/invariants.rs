use core::time::Duration;
use serde::{Deserialize, Serialize};
use voxflow_types::{
    CommitObservation, Millis, SideEffect, VoxEvent, VoxSessionState,
};

use crate::hud::HudViewModel;
use crate::machine::VoxSessionMachine;

/// Sequence-counted clipboard snapshot for Tier-3 fallback paste (`break-ui` #14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardTransaction {
    saved_payload: Option<String>,
    expected_sequence_after_write: u64,
}

/// Pure model of an OS clipboard with monotonic change count (`GetClipboardSequenceNumber` / `NSPasteboard.changeCount`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GuardedClipboard {
    payload: Option<String>,
    sequence: u64,
}

impl GuardedClipboard {
    pub fn new(initial: Option<String>) -> Self {
        let sequence = u64::from(initial.is_some());
        Self {
            payload: initial,
            sequence,
        }
    }

    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn payload(&self) -> Option<&str> {
        self.payload.as_deref()
    }

    /// Simulates an external user `Ctrl+C` / `Cmd+C` write advancing the OS clipboard sequence.
    pub fn user_copy(&mut self, text: impl Into<String>) {
        self.payload = Some(text.into());
        self.sequence = self.sequence.wrapping_add(1);
    }

    /// Begins a guarded Tier-3 fallback paste transaction.
    pub fn begin_fallback_write(&mut self, dictated_text: impl Into<String>) -> ClipboardTransaction {
        let saved_payload = self.payload.clone();
        self.payload = Some(dictated_text.into());
        self.sequence = self.sequence.wrapping_add(1);
        ClipboardTransaction {
            saved_payload,
            expected_sequence_after_write: self.sequence,
        }
    }

    /// Restores the pre-paste clipboard snapshot only if no external copy occurred since `begin_fallback_write`.
    pub fn finish_fallback_restore(&mut self, tx: ClipboardTransaction) -> bool {
        if self.sequence != tx.expected_sequence_after_write {
            return false;
        }
        self.payload = tx.saved_payload;
        self.sequence = self.sequence.wrapping_add(1);
        true
    }
}

/// Formal invariant violation classification across the five session laws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvariantViolation {
    NoFocusSteal { detail: String },
    ZeroOrphanPreedit { detail: String },
    ClipboardIntegrity { detail: String },
    UniversalInterruptibility { detail: String },
    MicClosedWhenIdle { detail: String },
}

/// Reference OS host model tracking window focus, IME preedit, microphone gate, clipboard, and privacy stores.
#[derive(Debug, Clone)]
pub struct SimulatedHostShell {
    pub focused_window_id: u64,
    pub mic_open: bool,
    pub preedit_buffer: String,
    pub editor_text: String,
    pub hud_visible: bool,
    pub clipboard: GuardedClipboard,
    pub history_log: Vec<String>,
    pub observations: Vec<CommitObservation>,
}

impl Default for SimulatedHostShell {
    fn default() -> Self {
        Self::new(42, Some("existing-user-clipboard".to_owned()))
    }
}

impl SimulatedHostShell {
    pub fn new(focused_window_id: u64, initial_clipboard: Option<String>) -> Self {
        Self {
            focused_window_id,
            mic_open: false,
            preedit_buffer: String::new(),
            editor_text: String::new(),
            hud_visible: false,
            clipboard: GuardedClipboard::new(initial_clipboard),
            history_log: Vec::new(),
            observations: Vec::new(),
        }
    }

    /// Applies emitted [`SideEffect`]s to the simulated OS host and verifies all 5 formal invariants.
    pub fn apply_and_verify(
        &mut self,
        prev_state: &VoxSessionState,
        prev_was_secure: bool,
        prev_next_id_u64: u64,
        event: &VoxEvent,
        machine: &VoxSessionMachine,
        effects: &[SideEffect],
        step_elapsed: Duration,
        now: Millis,
        use_native_ime_commit: bool,
        simulate_concurrent_user_copy: Option<&str>,
    ) -> Result<(), InvariantViolation> {
        let initial_window = self.focused_window_id;
        let clipboard_seq_before = self.clipboard.sequence();
        let clipboard_payload_before = self.clipboard.payload().map(str::to_owned);
        let was_secure = prev_was_secure || Self::state_was_secure(prev_state, event);

        let mut saw_clipboard_fallback_effect = false;

        for effect in effects {
            match effect {
                SideEffect::StartAudioCapture { .. } => {
                    self.mic_open = true;
                }
                SideEffect::StopAudioCapture { .. } => {
                    self.mic_open = false;
                }
                SideEffect::SealUtteranceForFinalAsr { .. }
                | SideEffect::RunFastPolish { .. }
                | SideEffect::CancelInFlightWork { .. } => {}
                SideEffect::UpdateInlinePreedit { text } => {
                    self.preedit_buffer.clone_from(text);
                }
                SideEffect::ClearInlinePreedit => {
                    self.preedit_buffer.clear();
                }
                SideEffect::CommitPolishedText {
                    text,
                    replace_selection,
                } => {
                    if *replace_selection {
                        self.editor_text.clone_from(text);
                    } else {
                        self.editor_text.push_str(text);
                    }
                    if !use_native_ime_commit {
                        saw_clipboard_fallback_effect = true;
                        let tx = self.clipboard.begin_fallback_write(text.clone());
                        if let Some(concurrent) = simulate_concurrent_user_copy {
                            self.clipboard.user_copy(concurrent);
                        }
                        let restored = self.clipboard.finish_fallback_restore(tx);
                        if let Some(concurrent) = simulate_concurrent_user_copy {
                            if restored || self.clipboard.payload() != Some(concurrent) {
                                return Err(InvariantViolation::ClipboardIntegrity {
                                    detail: "fallback restore overwrote concurrent user Ctrl+C copy"
                                        .to_owned(),
                                });
                            }
                        } else if !restored || self.clipboard.payload() != clipboard_payload_before.as_deref() {
                            return Err(InvariantViolation::ClipboardIntegrity {
                                detail: "fallback paste failed to restore prior clipboard payload"
                                    .to_owned(),
                            });
                        }
                    } else if !was_secure {
                        self.history_log.push(text.clone());
                    }
                }
                SideEffect::ReplaceCommittedWithRaw {
                    polished_text,
                    raw_text,
                } => {
                    if let Some(pos) = self.editor_text.rfind(polished_text) {
                        let end = pos + polished_text.len();
                        self.editor_text.replace_range(pos..end, raw_text);
                    } else {
                        self.editor_text.clone_from(raw_text);
                    }
                }
                SideEffect::CopyToClipboardFallback { text } => {
                    saw_clipboard_fallback_effect = true;
                    if was_secure {
                        return Err(InvariantViolation::ClipboardIntegrity {
                            detail: "secure password session emitted CopyToClipboardFallback"
                                .to_owned(),
                        });
                    }
                    self.clipboard.user_copy(text.clone());
                }
                SideEffect::RecordCommitObservation { observation } => {
                    if was_secure {
                        return Err(InvariantViolation::MicClosedWhenIdle {
                            detail: "secure password session emitted RecordCommitObservation"
                                .to_owned(),
                        });
                    }
                    self.observations.push(observation.clone());
                }
                SideEffect::RenderHud => {
                    self.hud_visible = true;
                }
                SideEffect::DismissHud => {
                    self.hud_visible = false;
                }
            }
        }

        let next_state = machine.state();
        let hud = HudViewModel::project(next_state, now, None, machine.active_is_secure_field());

        if hud.can_take_focus || self.focused_window_id != initial_window {
            return Err(InvariantViolation::NoFocusSteal {
                detail: format!(
                    "HUD took focus or changed focused window ({} -> {})",
                    initial_window, self.focused_window_id
                ),
            });
        }

        if matches!(next_state, VoxSessionState::Idle)
            && (next_state.has_active_preedit() || !self.preedit_buffer.is_empty())
        {
            return Err(InvariantViolation::ZeroOrphanPreedit {
                detail: format!(
                    "Idle state retained non-empty preedit '{}'",
                    self.preedit_buffer
                ),
            });
        }

        if matches!(
            next_state,
            VoxSessionState::Injecting { .. }
                | VoxSessionState::CommittedWatch { .. }
                | VoxSessionState::Notice { .. }
        ) && !self.preedit_buffer.is_empty()
        {
            return Err(InvariantViolation::ZeroOrphanPreedit {
                detail: format!(
                    "post-capture state {:?} retained non-empty preedit '{}'",
                    next_state, self.preedit_buffer
                ),
            });
        }

        if use_native_ime_commit
            && !saw_clipboard_fallback_effect
            && simulate_concurrent_user_copy.is_none()
            && self.clipboard.sequence() != clipboard_seq_before
        {
            return Err(InvariantViolation::ClipboardIntegrity {
                detail: "native IME path mutated system clipboard sequence".to_owned(),
            });
        }

        if step_elapsed > Duration::from_millis(5) {
            return Err(InvariantViolation::UniversalInterruptibility {
                detail: format!("reducer step exceeded 5ms ceiling: {step_elapsed:?}"),
            });
        }

        if matches!(event, VoxEvent::EscapePressed { .. }) {
            if !matches!(next_state, VoxSessionState::Idle) {
                return Err(InvariantViolation::UniversalInterruptibility {
                    detail: format!("EscapePressed landed in {next_state:?} instead of Idle"),
                });
            }
            if machine.next_session_id().as_u64() <= prev_next_id_u64 {
                return Err(InvariantViolation::UniversalInterruptibility {
                    detail: "EscapePressed failed to advance monotonic SessionId".to_owned(),
                });
            }
        }

        if let Some(event_sid) = Self::async_event_session_id(event) {
            if prev_state.active_session_id() != Some(event_sid)
                && (prev_state != next_state || !effects.is_empty())
            {
                return Err(InvariantViolation::UniversalInterruptibility {
                    detail: format!(
                        "stale async event for {event_sid} mutated state from {prev_state:?} to {next_state:?}"
                    ),
                });
            }
        }

        if self.mic_open != next_state.is_capturing_audio() {
            return Err(InvariantViolation::MicClosedWhenIdle {
                detail: format!(
                    "mic_open={} mismatches state.is_capturing_audio()={} in {next_state:?}",
                    self.mic_open,
                    next_state.is_capturing_audio()
                ),
            });
        }

        Ok(())
    }

    fn async_event_session_id(event: &VoxEvent) -> Option<voxflow_types::SessionId> {
        match event {
            VoxEvent::VadSpeechStart { session_id, .. }
            | VoxEvent::VadSilencePause { session_id, .. }
            | VoxEvent::AudioLevelUpdated { session_id, .. }
            | VoxEvent::PartialTranscriptReady { session_id, .. }
            | VoxEvent::FinalTranscriptReady { session_id, .. }
            | VoxEvent::PolishCompleted { session_id, .. }
            | VoxEvent::CommitSucceeded { session_id, .. }
            | VoxEvent::CommitRejectedFallbackCopied { session_id, .. } => Some(*session_id),
            _ => None,
        }
    }

    fn state_was_secure(prev_state: &VoxSessionState, event: &VoxEvent) -> bool {
        if let VoxEvent::TriggerDown { surrounding, .. } = event {
            if surrounding.is_secure_field {
                return true;
            }
        }
        match prev_state {
            VoxSessionState::Capturing { surrounding, .. }
            | VoxSessionState::Polishing { surrounding, .. } => surrounding.is_secure_field,
            VoxSessionState::CommittedWatch { secure_bypass, .. } => *secure_bypass,
            VoxSessionState::Idle
            | VoxSessionState::Injecting { .. }
            | VoxSessionState::Notice { .. } => false,
        }
    }
}
