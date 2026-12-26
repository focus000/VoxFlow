use voxflow_types::{
    AppContextProfile, CommitObservation, Decibels, LexiconEntry, Millis, NoticeKind,
    PolishRequest, RawTranscript, SessionId, SideEffect, SurroundingContext, TriggerMode,
    UndoStage, VoxEvent, VoxSessionState,
};

pub const DOUBLE_TAP_WINDOW: Millis = Millis::new(300);
pub const NOTICE_WINDOW: Millis = Millis::from_secs(4);

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionOrigin {
    id: SessionId,
    context: AppContextProfile,
    surrounding: SurroundingContext,
    pending_notice: Option<(NoticeKind, Millis)>,
}

/// Pure deterministic statechart reducer for a VoxFlow dictation session.
///
/// All lifecycle state resides in [`VoxSessionState`]; scattered boolean state flags do not exist.
#[derive(Debug, Clone)]
pub struct VoxSessionMachine {
    state: VoxSessionState,
    next_id: SessionId,
    last_issued_id: SessionId,
    last_tap_release: Option<Millis>,
    origin: Option<SessionOrigin>,
    lexicon: Vec<LexiconEntry>,
}

impl Default for VoxSessionMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl VoxSessionMachine {
    pub const fn new() -> Self {
        Self {
            state: VoxSessionState::Idle,
            next_id: SessionId::INITIAL,
            last_issued_id: SessionId::new(0),
            last_tap_release: None,
            origin: None,
            lexicon: Vec::new(),
        }
    }

    pub const fn state(&self) -> &VoxSessionState {
        &self.state
    }

    pub const fn next_session_id(&self) -> SessionId {
        self.next_id
    }

    pub const fn last_issued_session_id(&self) -> SessionId {
        self.last_issued_id
    }

    pub fn active_is_secure_field(&self) -> bool {
        match &self.state {
            VoxSessionState::Capturing { surrounding, .. }
            | VoxSessionState::Polishing { surrounding, .. } => surrounding.is_secure_field,
            VoxSessionState::CommittedWatch { secure_bypass, .. } => *secure_bypass,
            VoxSessionState::Injecting { id, .. } => self
                .origin
                .as_ref()
                .is_some_and(|o| o.id == *id && o.surrounding.is_secure_field),
            VoxSessionState::Idle | VoxSessionState::Notice { .. } => false,
        }
    }

    pub fn set_lexicon(&mut self, entries: Vec<LexiconEntry>) {
        self.lexicon = entries;
    }

    pub fn lexicon(&self) -> &[LexiconEntry] {
        &self.lexicon
    }

    /// Enters or promotes the session into `TriggerMode::HandsFreeLocked` (e.g. iOS Voice Bar swipe-up).
    pub fn swipe_up_lock(
        &mut self,
        at: Millis,
        context: AppContextProfile,
        surrounding: SurroundingContext,
    ) -> Vec<SideEffect> {
        self.last_tap_release = None;
        if let VoxSessionState::Capturing { mode, .. } = &mut self.state {
            *mode = TriggerMode::HandsFreeLocked;
            return vec![SideEffect::RenderHud];
        }

        let mut effects = Vec::with_capacity(4);
        if let Some(old_id) = self.state.active_session_id() {
            if matches!(
                self.state,
                VoxSessionState::Polishing { .. } | VoxSessionState::Injecting { .. }
            ) {
                effects.push(SideEffect::CancelInFlightWork { session_id: old_id });
                effects.push(SideEffect::ClearInlinePreedit);
            }
        }
        effects.extend(self.begin_capturing(
            at,
            TriggerMode::HandsFreeLocked,
            context,
            surrounding,
            Millis::PRE_ROLL_WINDOW,
        ));
        effects
    }

    /// Pure transition function advancing [`VoxSessionState`] and returning declarative [`SideEffect`]s.
    pub fn step(&mut self, event: VoxEvent) -> Vec<SideEffect> {
        match event {
            VoxEvent::EscapePressed { .. } => self.handle_escape(),
            VoxEvent::TriggerDown {
                at,
                context,
                surrounding,
            } => self.handle_trigger_down(at, context, surrounding),
            VoxEvent::TriggerUp { at } => self.handle_trigger_up(at),
            VoxEvent::TriggerDoubleTap { at } => self.handle_double_tap(at),
            VoxEvent::EnterPressed { .. } => self.handle_enter_pressed(),
            VoxEvent::VadSpeechStart { session_id, .. } => self.handle_vad_speech_start(session_id),
            VoxEvent::VadSilencePause {
                session_id,
                silence_duration,
                ..
            } => self.handle_vad_silence_pause(session_id, silence_duration),
            VoxEvent::AudioLevelUpdated { session_id, rms_db } => {
                self.handle_audio_level(session_id, rms_db)
            }
            VoxEvent::PartialTranscriptReady { session_id, text } => {
                self.handle_partial_transcript(session_id, text)
            }
            VoxEvent::FinalTranscriptReady {
                session_id,
                transcript,
            } => self.handle_final_transcript(session_id, transcript),
            VoxEvent::PolishCompleted { session_id, result } => {
                self.handle_polish_completed(session_id, result)
            }
            VoxEvent::CommitSucceeded { session_id, at } => {
                self.handle_commit_succeeded(session_id, at)
            }
            VoxEvent::CommitRejectedFallbackCopied { session_id, at } => {
                self.handle_commit_rejected(session_id, at)
            }
            VoxEvent::UndoRequested { at } => self.handle_undo(at),
            VoxEvent::SurroundingTextObserved { at, edited_text } => {
                self.handle_surrounding_observed(at, edited_text)
            }
            VoxEvent::MicDisconnected { at } => self.handle_mic_disconnected(at),
            VoxEvent::TimerExpired { at } => self.handle_timer_expired(at),
        }
    }

    fn allocate_session_id(&mut self) -> SessionId {
        let id = self.next_id;
        self.last_issued_id = id;
        self.next_id = self.next_id.next();
        id
    }

    fn bump_generation(&mut self) -> SessionId {
        let invalidated = if self.last_issued_id.as_u64() == 0 {
            self.next_id
        } else {
            self.last_issued_id
        };
        self.next_id = self.next_id.next();
        self.last_issued_id = invalidated;
        invalidated
    }

    fn resolve_context(
        context: AppContextProfile,
        surrounding: &SurroundingContext,
    ) -> AppContextProfile {
        if let Some(selected) = surrounding.selected_text.as_ref().filter(|s| !s.is_empty()) {
            return AppContextProfile::SelectedTextCommand {
                selected_text: selected.clone(),
            };
        }
        context
    }

    fn begin_capturing(
        &mut self,
        at: Millis,
        mode: TriggerMode,
        context: AppContextProfile,
        surrounding: SurroundingContext,
        pre_roll: Millis,
    ) -> Vec<SideEffect> {
        let id = self.allocate_session_id();
        let resolved_ctx = Self::resolve_context(context, &surrounding);
        self.last_tap_release = None;
        self.origin = Some(SessionOrigin {
            id,
            context: resolved_ctx.clone(),
            surrounding: surrounding.clone(),
            pending_notice: None,
        });
        self.state = VoxSessionState::Capturing {
            id,
            mode,
            started_at: at,
            speech_detected: false,
            context: resolved_ctx,
            surrounding,
            rms_db: Decibels::SILENCE_FLOOR,
            partial_raw: String::new(),
        };
        vec![
            SideEffect::StartAudioCapture {
                session_id: id,
                pre_roll,
            },
            SideEffect::RenderHud,
        ]
    }

    fn handle_escape(&mut self) -> Vec<SideEffect> {
        let active_id = self.state.active_session_id();
        let fallback_id = self.bump_generation();
        let target_id = active_id.unwrap_or(fallback_id);

        let mut effects = Vec::with_capacity(4);
        if active_id.is_some() {
            effects.push(SideEffect::CancelInFlightWork {
                session_id: target_id,
            });
        }
        effects.push(SideEffect::StopAudioCapture {
            session_id: target_id,
        });
        effects.push(SideEffect::ClearInlinePreedit);
        effects.push(SideEffect::DismissHud);

        self.state = VoxSessionState::Idle;
        self.origin = None;
        self.last_tap_release = None;
        effects
    }

    fn handle_trigger_down(
        &mut self,
        at: Millis,
        context: AppContextProfile,
        surrounding: SurroundingContext,
    ) -> Vec<SideEffect> {
        match self.state.clone() {
            VoxSessionState::Idle
            | VoxSessionState::CommittedWatch { .. }
            | VoxSessionState::Notice { .. } => self.begin_capturing(
                at,
                TriggerMode::PushToTalk,
                context,
                surrounding,
                Millis::PRE_ROLL_WINDOW,
            ),
            VoxSessionState::Capturing {
                id,
                mode,
                speech_detected,
                context: cap_ctx,
                surrounding: cap_surr,
                partial_raw,
                ..
            } => match mode {
                TriggerMode::PushToTalk => Vec::new(),
                TriggerMode::ToggleToTalk => {
                    if self
                        .last_tap_release
                        .is_some_and(|rel| at.elapsed_since(rel) <= DOUBLE_TAP_WINDOW)
                    {
                        self.last_tap_release = None;
                        if let VoxSessionState::Capturing { mode: m, .. } = &mut self.state {
                            *m = TriggerMode::HandsFreeLocked;
                        }
                        return vec![SideEffect::RenderHud];
                    }
                    self.last_tap_release = None;
                    self.seal_or_close_capture(
                        id,
                        false,
                        speech_detected,
                        cap_ctx,
                        cap_surr,
                        partial_raw,
                    )
                }
                TriggerMode::HandsFreeLocked => {
                    self.last_tap_release = None;
                    self.seal_or_close_capture(
                        id,
                        false,
                        speech_detected,
                        cap_ctx,
                        cap_surr,
                        partial_raw,
                    )
                }
            },
            VoxSessionState::Polishing {
                id: old_id,
                return_to_hands_free,
                context: pol_ctx,
                surrounding: pol_surr,
                raw_transcript,
            } => {
                let new_id = self.allocate_session_id();
                let resumed_mode = if return_to_hands_free {
                    TriggerMode::HandsFreeLocked
                } else {
                    TriggerMode::PushToTalk
                };
                let pending_notice = self
                    .origin
                    .as_ref()
                    .filter(|o| o.id == old_id)
                    .and_then(|o| o.pending_notice.clone());
                self.last_tap_release = None;
                self.origin = Some(SessionOrigin {
                    id: new_id,
                    context: pol_ctx.clone(),
                    surrounding: pol_surr.clone(),
                    pending_notice,
                });

                let resumed_text = raw_transcript.text;
                let has_speech = !resumed_text.is_empty();
                let supports_preedit = pol_surr.supports_inline_preedit;

                self.state = VoxSessionState::Capturing {
                    id: new_id,
                    mode: resumed_mode,
                    started_at: at,
                    speech_detected: has_speech,
                    context: pol_ctx,
                    surrounding: pol_surr,
                    rms_db: Decibels::SILENCE_FLOOR,
                    partial_raw: resumed_text.clone(),
                };

                let mut effects = vec![
                    SideEffect::CancelInFlightWork { session_id: old_id },
                    SideEffect::StartAudioCapture {
                        session_id: new_id,
                        pre_roll: Millis::PRE_ROLL_WINDOW,
                    },
                ];
                if supports_preedit && has_speech {
                    effects.push(SideEffect::UpdateInlinePreedit { text: resumed_text });
                }
                effects.push(SideEffect::RenderHud);
                effects
            }
            VoxSessionState::Injecting { id: old_id, .. } => {
                let mut effects = vec![
                    SideEffect::CancelInFlightWork { session_id: old_id },
                    SideEffect::ClearInlinePreedit,
                ];
                effects.extend(self.begin_capturing(
                    at,
                    TriggerMode::PushToTalk,
                    context,
                    surrounding,
                    Millis::PRE_ROLL_WINDOW,
                ));
                effects
            }
        }
    }

    fn handle_trigger_up(&mut self, at: Millis) -> Vec<SideEffect> {
        let VoxSessionState::Capturing {
            id,
            mode,
            started_at,
            speech_detected,
            context,
            surrounding,
            partial_raw,
            ..
        } = self.state.clone()
        else {
            return Vec::new();
        };

        if mode != TriggerMode::PushToTalk {
            return Vec::new();
        }

        if at.elapsed_since(started_at) < Millis::PTT_HYSTERESIS {
            self.last_tap_release = Some(at);
            if let VoxSessionState::Capturing { mode: m, .. } = &mut self.state {
                *m = TriggerMode::ToggleToTalk;
            }
            return vec![SideEffect::RenderHud];
        }

        self.last_tap_release = None;
        self.seal_or_close_capture(id, false, speech_detected, context, surrounding, partial_raw)
    }

    fn handle_double_tap(&mut self, at: Millis) -> Vec<SideEffect> {
        self.last_tap_release = None;
        match &mut self.state {
            VoxSessionState::Capturing { mode, .. } => {
                *mode = TriggerMode::HandsFreeLocked;
                vec![SideEffect::RenderHud]
            }
            VoxSessionState::Idle
            | VoxSessionState::CommittedWatch { .. }
            | VoxSessionState::Notice { .. } => {
                let (ctx, surr) = self
                    .origin
                    .as_ref()
                    .map(|o| (o.context.clone(), o.surrounding.clone()))
                    .unwrap_or_default();
                self.begin_capturing(
                    at,
                    TriggerMode::HandsFreeLocked,
                    ctx,
                    surr,
                    Millis::PRE_ROLL_WINDOW,
                )
            }
            VoxSessionState::Polishing { .. } | VoxSessionState::Injecting { .. } => {
                let (ctx, surr) = self
                    .origin
                    .as_ref()
                    .map(|o| (o.context.clone(), o.surrounding.clone()))
                    .unwrap_or_default();
                self.swipe_up_lock(at, ctx, surr)
            }
        }
    }

    fn handle_enter_pressed(&mut self) -> Vec<SideEffect> {
        let VoxSessionState::Capturing {
            id,
            mode,
            speech_detected,
            context,
            surrounding,
            partial_raw,
            ..
        } = self.state.clone()
        else {
            return Vec::new();
        };

        if matches!(mode, TriggerMode::ToggleToTalk | TriggerMode::HandsFreeLocked) {
            self.last_tap_release = None;
            return self.seal_or_close_capture(
                id,
                false,
                speech_detected,
                context,
                surrounding,
                partial_raw,
            );
        }
        Vec::new()
    }

    fn seal_or_close_capture(
        &mut self,
        id: SessionId,
        return_to_hands_free: bool,
        speech_detected: bool,
        context: AppContextProfile,
        surrounding: SurroundingContext,
        partial_raw: String,
    ) -> Vec<SideEffect> {
        if !speech_detected && partial_raw.trim().is_empty() {
            self.bump_generation();
            self.state = VoxSessionState::Idle;
            self.origin = None;
            return vec![
                SideEffect::StopAudioCapture { session_id: id },
                SideEffect::ClearInlinePreedit,
                SideEffect::DismissHud,
            ];
        }

        self.state = VoxSessionState::Polishing {
            id,
            return_to_hands_free,
            context,
            surrounding,
            raw_transcript: RawTranscript::from_plain_text(partial_raw, false),
        };
        vec![
            SideEffect::StopAudioCapture { session_id: id },
            SideEffect::SealUtteranceForFinalAsr { session_id: id },
            SideEffect::RenderHud,
        ]
    }

    fn handle_vad_speech_start(&mut self, session_id: SessionId) -> Vec<SideEffect> {
        let VoxSessionState::Capturing {
            id,
            speech_detected,
            ..
        } = &mut self.state
        else {
            return Vec::new();
        };
        if *id != session_id {
            return Vec::new();
        }
        if !*speech_detected {
            *speech_detected = true;
            return vec![SideEffect::RenderHud];
        }
        Vec::new()
    }

    fn handle_vad_silence_pause(
        &mut self,
        session_id: SessionId,
        silence_duration: Millis,
    ) -> Vec<SideEffect> {
        let VoxSessionState::Capturing {
            id,
            mode,
            speech_detected,
            context,
            surrounding,
            partial_raw,
            ..
        } = self.state.clone()
        else {
            return Vec::new();
        };

        if id != session_id
            || mode != TriggerMode::HandsFreeLocked
            || silence_duration < Millis::HANDS_FREE_PAUSE
            || (!speech_detected && partial_raw.trim().is_empty())
        {
            return Vec::new();
        }

        self.seal_or_close_capture(id, true, speech_detected, context, surrounding, partial_raw)
    }

    fn handle_audio_level(&mut self, session_id: SessionId, rms_db: Decibels) -> Vec<SideEffect> {
        let VoxSessionState::Capturing {
            id,
            rms_db: current_db,
            ..
        } = &mut self.state
        else {
            return Vec::new();
        };
        if *id != session_id {
            return Vec::new();
        }
        *current_db = rms_db;
        vec![SideEffect::RenderHud]
    }

    fn handle_partial_transcript(
        &mut self,
        session_id: SessionId,
        text: String,
    ) -> Vec<SideEffect> {
        let VoxSessionState::Capturing {
            id,
            speech_detected,
            surrounding,
            partial_raw,
            ..
        } = &mut self.state
        else {
            return Vec::new();
        };
        if *id != session_id {
            return Vec::new();
        }
        if !text.is_empty() {
            *speech_detected = true;
        }
        *partial_raw = text.clone();

        let mut effects = Vec::with_capacity(2);
        if surrounding.supports_inline_preedit {
            if text.is_empty() {
                effects.push(SideEffect::ClearInlinePreedit);
            } else {
                effects.push(SideEffect::UpdateInlinePreedit { text });
            }
        }
        effects.push(SideEffect::RenderHud);
        effects
    }

    fn handle_final_transcript(
        &mut self,
        session_id: SessionId,
        mut transcript: RawTranscript,
    ) -> Vec<SideEffect> {
        match &mut self.state {
            VoxSessionState::Capturing {
                id,
                speech_detected,
                surrounding,
                partial_raw,
                ..
            } => {
                if *id != session_id {
                    return Vec::new();
                }
                if !transcript.text.is_empty() {
                    *speech_detected = true;
                    *partial_raw = transcript.text.clone();
                    let mut effects = Vec::with_capacity(2);
                    if surrounding.supports_inline_preedit {
                        effects.push(SideEffect::UpdateInlinePreedit {
                            text: transcript.text,
                        });
                    }
                    effects.push(SideEffect::RenderHud);
                    return effects;
                }
                Vec::new()
            }
            VoxSessionState::Polishing {
                id,
                return_to_hands_free,
                context,
                surrounding,
                raw_transcript,
            } => {
                if *id != session_id {
                    return Vec::new();
                }
                let pol_id = *id;
                let hands_free = *return_to_hands_free;
                let pol_ctx = context.clone();
                let pol_surr = surrounding.clone();

                if transcript.text.trim().is_empty() && !raw_transcript.text.trim().is_empty() {
                    transcript.text = raw_transcript.text.clone();
                }
                transcript.is_final = true;

                if transcript.text.trim().is_empty() {
                    if let Some((notice_kind, expires_at)) = self
                        .origin
                        .as_mut()
                        .filter(|o| o.id == pol_id)
                        .and_then(|o| o.pending_notice.take())
                    {
                        self.origin = None;
                        self.state = VoxSessionState::Notice {
                            kind: notice_kind,
                            expires_at,
                        };
                        return vec![SideEffect::ClearInlinePreedit, SideEffect::RenderHud];
                    }
                    if hands_free {
                        let mut effects = vec![SideEffect::ClearInlinePreedit];
                        effects.extend(self.begin_capturing(
                            Millis::ZERO,
                            TriggerMode::HandsFreeLocked,
                            pol_ctx,
                            pol_surr,
                            Millis::PRE_ROLL_WINDOW,
                        ));
                        return effects;
                    }
                    self.origin = None;
                    self.state = VoxSessionState::Idle;
                    return vec![SideEffect::ClearInlinePreedit, SideEffect::DismissHud];
                }

                *raw_transcript = transcript.clone();
                let request = PolishRequest {
                    session_id: pol_id,
                    raw: transcript.clone(),
                    profile: pol_ctx,
                    surrounding: pol_surr.clone(),
                    lexicon: self.lexicon.clone(),
                    budget: Millis::FAST_POLISH_BUDGET,
                };

                let mut effects = Vec::with_capacity(3);
                if pol_surr.supports_inline_preedit {
                    effects.push(SideEffect::UpdateInlinePreedit {
                        text: transcript.text,
                    });
                }
                effects.push(SideEffect::RunFastPolish {
                    session_id: pol_id,
                    request: Box::new(request),
                });
                effects.push(SideEffect::RenderHud);
                effects
            }
            _ => Vec::new(),
        }
    }

    fn handle_polish_completed(
        &mut self,
        session_id: SessionId,
        result: voxflow_types::PolishResult,
    ) -> Vec<SideEffect> {
        let VoxSessionState::Polishing {
            id,
            return_to_hands_free,
            context,
            surrounding,
            raw_transcript,
        } = self.state.clone()
        else {
            return Vec::new();
        };

        if id != session_id {
            return Vec::new();
        }

        let replace_selection = matches!(context, AppContextProfile::SelectedTextCommand { .. })
            || surrounding
                .selected_text
                .as_ref()
                .is_some_and(|s| !s.is_empty());

        if result.polished_text.is_empty() && !replace_selection {
            if let Some((notice_kind, expires_at)) = self
                .origin
                .as_mut()
                .filter(|o| o.id == id)
                .and_then(|o| o.pending_notice.take())
            {
                self.origin = None;
                self.state = VoxSessionState::Notice {
                    kind: notice_kind,
                    expires_at,
                };
                return vec![SideEffect::ClearInlinePreedit, SideEffect::RenderHud];
            }
            if return_to_hands_free {
                let mut effects = vec![SideEffect::ClearInlinePreedit];
                effects.extend(self.begin_capturing(
                    Millis::ZERO,
                    TriggerMode::HandsFreeLocked,
                    context,
                    surrounding,
                    Millis::PRE_ROLL_WINDOW,
                ));
                return effects;
            }
            self.origin = None;
            self.state = VoxSessionState::Idle;
            return vec![SideEffect::ClearInlinePreedit, SideEffect::DismissHud];
        }

        self.state = VoxSessionState::Injecting {
            id,
            return_to_hands_free,
            raw_transcript,
            polished_text: result.polished_text.clone(),
        };

        vec![
            SideEffect::ClearInlinePreedit,
            SideEffect::CommitPolishedText {
                text: result.polished_text,
                replace_selection,
            },
            SideEffect::RenderHud,
        ]
    }

    fn handle_commit_succeeded(&mut self, session_id: SessionId, at: Millis) -> Vec<SideEffect> {
        let VoxSessionState::Injecting {
            id,
            return_to_hands_free,
            raw_transcript,
            polished_text,
        } = self.state.clone()
        else {
            return Vec::new();
        };

        if id != session_id {
            return Vec::new();
        }

        let origin_meta = self.origin.as_mut().filter(|o| o.id == id);
        if let Some(origin) = origin_meta {
            if let Some((notice_kind, _)) = origin.pending_notice.take() {
                self.origin = None;
                self.state = VoxSessionState::Notice {
                    kind: notice_kind,
                    expires_at: at.saturating_add(NOTICE_WINDOW),
                };
                return vec![SideEffect::RenderHud];
            }
        }

        if return_to_hands_free {
            let (ctx, surr) = self
                .origin
                .take()
                .filter(|o| o.id == id)
                .map(|o| (o.context, o.surrounding))
                .unwrap_or_default();
            return self.begin_capturing(
                at,
                TriggerMode::HandsFreeLocked,
                ctx,
                surr,
                Millis::PRE_ROLL_WINDOW,
            );
        }

        let secure_bypass = self
            .origin
            .as_ref()
            .is_some_and(|o| o.id == id && o.surrounding.is_secure_field);

        self.state = VoxSessionState::CommittedWatch {
            id,
            committed_at: at,
            raw_transcript,
            polished_text,
            undo_stage: UndoStage::PolishedActive,
            secure_bypass,
        };
        vec![SideEffect::DismissHud]
    }

    fn handle_commit_rejected(&mut self, session_id: SessionId, at: Millis) -> Vec<SideEffect> {
        let VoxSessionState::Injecting {
            id, polished_text, ..
        } = self.state.clone()
        else {
            return Vec::new();
        };

        if id != session_id {
            return Vec::new();
        }

        let secure_bypass = self
            .origin
            .as_ref()
            .is_some_and(|o| o.id == id && o.surrounding.is_secure_field);
        self.origin = None;
        self.state = VoxSessionState::Notice {
            kind: NoticeKind::TargetRejectedCopiedToClipboard,
            expires_at: at.saturating_add(NOTICE_WINDOW),
        };

        let mut effects = vec![SideEffect::ClearInlinePreedit];
        if !secure_bypass {
            effects.push(SideEffect::CopyToClipboardFallback {
                text: polished_text,
            });
        }
        effects.push(SideEffect::RenderHud);
        effects
    }

    fn handle_undo(&mut self, at: Millis) -> Vec<SideEffect> {
        let VoxSessionState::CommittedWatch {
            id,
            committed_at,
            raw_transcript,
            polished_text,
            undo_stage,
            secure_bypass,
        } = self.state.clone()
        else {
            return Vec::new();
        };

        match undo_stage {
            UndoStage::PolishedActive => {
                if at.elapsed_since(committed_at) > Millis::UNDO_STAGE1_WINDOW {
                    if at.elapsed_since(committed_at) >= Millis::LEXICON_WATCH_WINDOW {
                        self.state = VoxSessionState::Idle;
                        self.origin = None;
                    }
                    return Vec::new();
                }
                let raw_text = raw_transcript.text.clone();
                self.state = VoxSessionState::CommittedWatch {
                    id,
                    committed_at,
                    raw_transcript,
                    polished_text: polished_text.clone(),
                    undo_stage: UndoStage::RevertedToRaw,
                    secure_bypass,
                };
                vec![SideEffect::ReplaceCommittedWithRaw {
                    polished_text,
                    raw_text,
                }]
            }
            UndoStage::RevertedToRaw => {
                self.state = VoxSessionState::Idle;
                self.origin = None;
                vec![SideEffect::ReplaceCommittedWithRaw {
                    polished_text: raw_transcript.text,
                    raw_text: String::new(),
                }]
            }
        }
    }

    fn handle_surrounding_observed(&mut self, at: Millis, edited_text: String) -> Vec<SideEffect> {
        let VoxSessionState::CommittedWatch {
            id,
            committed_at,
            raw_transcript,
            polished_text,
            undo_stage,
            secure_bypass,
        } = self.state.clone()
        else {
            return Vec::new();
        };

        if at.elapsed_since(committed_at) > Millis::LEXICON_WATCH_WINDOW {
            self.state = VoxSessionState::Idle;
            self.origin = None;
            return Vec::new();
        }

        if secure_bypass {
            return Vec::new();
        }

        let committed_text = match undo_stage {
            UndoStage::PolishedActive => polished_text,
            UndoStage::RevertedToRaw => raw_transcript.text,
        };

        if edited_text.trim().is_empty() || edited_text == committed_text {
            return Vec::new();
        }

        let locale = self
            .origin
            .as_ref()
            .filter(|o| o.id == id)
            .map(|o| o.surrounding.locale.clone())
            .unwrap_or_default();

        vec![SideEffect::RecordCommitObservation {
            observation: CommitObservation {
                session_id: id,
                committed_at,
                observed_at: at,
                committed_text,
                edited_text,
                locale,
            },
        }]
    }

    fn handle_mic_disconnected(&mut self, at: Millis) -> Vec<SideEffect> {
        let notice_expiry = at.saturating_add(NOTICE_WINDOW);
        match self.state.clone() {
            VoxSessionState::Capturing {
                id,
                speech_detected,
                context,
                surrounding,
                partial_raw,
                ..
            } => {
                self.last_tap_release = None;
                if speech_detected || !partial_raw.trim().is_empty() {
                    if let Some(origin) = self.origin.as_mut().filter(|o| o.id == id) {
                        origin.pending_notice =
                            Some((NoticeKind::MicDisconnectedCommittedPartial, notice_expiry));
                    }
                    self.state = VoxSessionState::Polishing {
                        id,
                        return_to_hands_free: false,
                        context,
                        surrounding,
                        raw_transcript: RawTranscript::from_plain_text(partial_raw, false),
                    };
                    vec![
                        SideEffect::StopAudioCapture { session_id: id },
                        SideEffect::SealUtteranceForFinalAsr { session_id: id },
                        SideEffect::RenderHud,
                    ]
                } else {
                    self.bump_generation();
                    self.origin = None;
                    self.state = VoxSessionState::Notice {
                        kind: NoticeKind::EngineNotice {
                            message: "Mic disconnected".to_owned(),
                        },
                        expires_at: notice_expiry,
                    };
                    vec![
                        SideEffect::StopAudioCapture { session_id: id },
                        SideEffect::ClearInlinePreedit,
                        SideEffect::RenderHud,
                    ]
                }
            }
            VoxSessionState::Polishing { id, .. } => {
                if let VoxSessionState::Polishing {
                    return_to_hands_free,
                    ..
                } = &mut self.state
                {
                    *return_to_hands_free = false;
                }
                if let Some(origin) = self.origin.as_mut().filter(|o| o.id == id) {
                    origin.pending_notice =
                        Some((NoticeKind::MicDisconnectedCommittedPartial, notice_expiry));
                }
                Vec::new()
            }
            VoxSessionState::Injecting { id, .. } => {
                if let VoxSessionState::Injecting {
                    return_to_hands_free,
                    ..
                } = &mut self.state
                {
                    *return_to_hands_free = false;
                }
                if let Some(origin) = self.origin.as_mut().filter(|o| o.id == id) {
                    origin.pending_notice =
                        Some((NoticeKind::MicDisconnectedCommittedPartial, notice_expiry));
                }
                Vec::new()
            }
            VoxSessionState::Idle
            | VoxSessionState::CommittedWatch { .. }
            | VoxSessionState::Notice { .. } => Vec::new(),
        }
    }

    fn handle_timer_expired(&mut self, at: Millis) -> Vec<SideEffect> {
        match &self.state {
            VoxSessionState::CommittedWatch { committed_at, .. } => {
                if at.elapsed_since(*committed_at) >= Millis::LEXICON_WATCH_WINDOW {
                    self.state = VoxSessionState::Idle;
                    self.origin = None;
                }
                Vec::new()
            }
            VoxSessionState::Notice { expires_at, .. } => {
                if at >= *expires_at {
                    self.state = VoxSessionState::Idle;
                    self.origin = None;
                    return vec![SideEffect::DismissHud];
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}
