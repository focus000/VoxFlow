use std::collections::VecDeque;

use voxflow_types::{
    AppContextProfile, CommitObservation, ContextProvider, Decibels, InjectionOutcome,
    LexiconEntry, Millis, PolishBackend, PolishRequest, PolishResult, PolishTierUsed,
    QwenPolishMode, RawTranscript, SampleRateHz, SideEffect, SpeechEngine, SurroundingContext,
    TextInjector, VadEngine, VoxError, VoxEvent, VoxResult, VoxSessionState,
};

use crate::hud::HudViewModel;
use crate::machine::VoxSessionMachine;

const MAX_RECENT_HISTORY: usize = 32;
const MAX_OBSERVATION_QUEUE: usize = 64;
const MAX_CASCADE_STEPS: usize = 16;

/// Zero-config passthrough polish backend used when no external `PolishBackend` is attached.
#[derive(Debug, Clone, Copy, Default)]
pub struct PassthroughPolishBackend;

impl PolishBackend for PassthroughPolishBackend {
    fn polish(&self, request: &PolishRequest) -> VoxResult<PolishResult> {
        Ok(PolishResult {
            polished_text: request.raw.text.trim().to_owned(),
            tier_used: PolishTierUsed::BypassPassthrough,
            latency: Millis::ZERO,
            applied_lexicon_terms: Vec::new(),
            stripped_filler_count: 0,
            resolved_backtrack: false,
        })
    }
}

/// Fixed-capacity circular PCM ring buffer preserving `300 ms` of pre-trigger audio.
#[derive(Debug, Clone)]
pub struct PreRollRingBuffer {
    samples: Vec<f32>,
    write_pos: usize,
    filled: usize,
    sample_rate: SampleRateHz,
}

impl PreRollRingBuffer {
    pub fn new(sample_rate: SampleRateHz, window: Millis) -> Self {
        let cap = sample_rate.samples_for(window).max(1);
        Self {
            samples: vec![0.0; cap],
            write_pos: 0,
            filled: 0,
            sample_rate,
        }
    }

    pub const fn capacity_samples(&self) -> usize {
        self.samples.len()
    }

    pub const fn buffered_samples(&self) -> usize {
        self.filled
    }

    pub const fn sample_rate(&self) -> SampleRateHz {
        self.sample_rate
    }

    pub fn clear(&mut self) {
        self.write_pos = 0;
        self.filled = 0;
    }

    pub fn push_samples(&mut self, pcm: &[f32]) {
        let cap = self.samples.len();
        if cap == 0 || pcm.is_empty() {
            return;
        }
        let slice = if pcm.len() > cap {
            &pcm[pcm.len() - cap..]
        } else {
            pcm
        };
        for &s in slice {
            let clean = if s.is_finite() { s } else { 0.0 };
            self.samples[self.write_pos] = clean;
            self.write_pos = (self.write_pos + 1) % cap;
            if self.filled < cap {
                self.filled += 1;
            }
        }
    }

    pub fn drain_recent(&mut self, max_samples: usize) -> Vec<f32> {
        let take = self.filled.min(max_samples);
        if take == 0 {
            self.clear();
            return Vec::new();
        }
        let cap = self.samples.len();
        let start = (self.write_pos + cap - take) % cap;
        let mut out = Vec::with_capacity(take);
        for i in 0..take {
            out.push(self.samples[(start + i) % cap]);
        }
        self.clear();
        out
    }
}

/// Upward host UI/editor notification sink complementing [`TextInjector`].
pub trait OrchestratorObserver: Send {
    fn on_hud_update(&mut self, snapshot: &HudViewModel);
    fn on_replace_last_commit(&mut self, old_text: &str, new_text: &str) -> VoxResult<()>;
    fn on_clipboard_fallback(&mut self, text: &str) -> VoxResult<()>;
    fn on_commit_observation(&mut self, _observation: &CommitObservation) {}
}

/// Builder for injecting hardware-specific VAD, ASR, FastPolish, context, and UI sinks into [`VoxOrchestrator`].
pub struct VoxOrchestratorBuilder {
    sample_rate: SampleRateHz,
    pre_roll_window: Millis,
    vad: Option<Box<dyn VadEngine>>,
    speech: Option<Box<dyn SpeechEngine>>,
    polish: Box<dyn PolishBackend>,
    context_provider: Option<Box<dyn ContextProvider>>,
    injector: Option<Box<dyn TextInjector>>,
    observer: Option<Box<dyn OrchestratorObserver>>,
    qwen_polish_mode: QwenPolishMode,
    auto_drive_polish: bool,
}

impl Default for VoxOrchestratorBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl VoxOrchestratorBuilder {
    pub fn new() -> Self {
        Self {
            sample_rate: SampleRateHz::PCM_16KHZ,
            pre_roll_window: Millis::PRE_ROLL_WINDOW,
            vad: None,
            speech: None,
            polish: Box::new(PassthroughPolishBackend),
            context_provider: None,
            injector: None,
            observer: None,
            qwen_polish_mode: QwenPolishMode::Auto,
            auto_drive_polish: true,
        }
    }

    pub fn sample_rate(mut self, sample_rate: SampleRateHz) -> Self {
        self.sample_rate = sample_rate;
        self
    }

    pub fn pre_roll_window(mut self, window: Millis) -> Self {
        self.pre_roll_window = window;
        self
    }

    pub fn vad_engine(mut self, vad: Box<dyn VadEngine>) -> Self {
        self.vad = Some(vad);
        self
    }

    pub fn speech_engine(mut self, speech: Box<dyn SpeechEngine>) -> Self {
        self.speech = Some(speech);
        self
    }

    pub fn polish_backend(mut self, polish: Box<dyn PolishBackend>) -> Self {
        self.polish = polish;
        self
    }

    pub fn context_provider(mut self, provider: Box<dyn ContextProvider>) -> Self {
        self.context_provider = Some(provider);
        self
    }

    pub fn text_injector(mut self, injector: Box<dyn TextInjector>) -> Self {
        self.injector = Some(injector);
        self
    }

    pub fn observer(mut self, observer: Box<dyn OrchestratorObserver>) -> Self {
        self.observer = Some(observer);
        self
    }

    pub fn qwen_polish_mode(mut self, mode: QwenPolishMode) -> Self {
        self.qwen_polish_mode = mode;
        self
    }

    pub fn auto_drive_polish(mut self, enabled: bool) -> Self {
        self.auto_drive_polish = enabled;
        self
    }

    pub fn build(self) -> VoxOrchestrator {
        let preroll = PreRollRingBuffer::new(self.sample_rate, self.pre_roll_window);
        VoxOrchestrator {
            machine: VoxSessionMachine::new(),
            preroll,
            vad: self.vad,
            speech: self.speech,
            polish: self.polish,
            context_provider: self.context_provider,
            injector: self.injector,
            observer: self.observer,
            qwen_polish_mode: self.qwen_polish_mode,
            auto_drive_polish: self.auto_drive_polish,
            mic_active: false,
            vad_frame_buf: Vec::with_capacity(1_024),
            trailing_silence: Millis::ZERO,
            custom_bars: None,
            last_hud: HudViewModel::project(&VoxSessionState::Idle, Millis::ZERO, None, false),
            recent_history: VecDeque::with_capacity(MAX_RECENT_HISTORY),
            observations: VecDeque::with_capacity(MAX_OBSERVATION_QUEUE),
        }
    }
}

/// Unified zero-config session runtime wiring [`VoxSessionMachine`] to pluggable engines and host sinks.
pub struct VoxOrchestrator {
    machine: VoxSessionMachine,
    preroll: PreRollRingBuffer,
    vad: Option<Box<dyn VadEngine>>,
    speech: Option<Box<dyn SpeechEngine>>,
    polish: Box<dyn PolishBackend>,
    context_provider: Option<Box<dyn ContextProvider>>,
    injector: Option<Box<dyn TextInjector>>,
    observer: Option<Box<dyn OrchestratorObserver>>,
    qwen_polish_mode: QwenPolishMode,
    auto_drive_polish: bool,
    mic_active: bool,
    vad_frame_buf: Vec<f32>,
    trailing_silence: Millis,
    custom_bars: Option<[f32; 9]>,
    last_hud: HudViewModel,
    recent_history: VecDeque<String>,
    observations: VecDeque<CommitObservation>,
}

impl Default for VoxOrchestrator {
    fn default() -> Self {
        Self::builder().build()
    }
}

impl VoxOrchestrator {
    pub fn builder() -> VoxOrchestratorBuilder {
        VoxOrchestratorBuilder::new()
    }

    pub const fn machine(&self) -> &VoxSessionMachine {
        &self.machine
    }

    pub const fn state(&self) -> &VoxSessionState {
        self.machine.state()
    }

    pub const fn is_mic_active(&self) -> bool {
        self.mic_active
    }

    pub fn hud_snapshot(&self, now: Millis) -> HudViewModel {
        HudViewModel::project(
            self.machine.state(),
            now,
            self.custom_bars,
            self.machine.active_is_secure_field(),
        )
    }

    pub const fn last_hud_snapshot(&self) -> &HudViewModel {
        &self.last_hud
    }

    pub fn set_custom_meter_bars(&mut self, bars: Option<[f32; 9]>) {
        self.custom_bars = bars;
    }

    /// Updates the active [`QwenPolishMode`] override (`BypassRaw` short-circuits any attached [`PolishBackend`]).
    pub fn set_qwen_polish_mode(&mut self, mode: QwenPolishMode) {
        self.qwen_polish_mode = mode;
    }

    /// Returns the active [`QwenPolishMode`] configured on this orchestrator.
    pub const fn qwen_polish_mode(&self) -> QwenPolishMode {
        self.qwen_polish_mode
    }

    pub fn recent_history(&self) -> &VecDeque<String> {
        &self.recent_history
    }

    pub fn observations(&self) -> &VecDeque<CommitObservation> {
        &self.observations
    }

    pub fn pop_observation(&mut self) -> Option<CommitObservation> {
        self.observations.pop_front()
    }

    pub fn set_lexicon(&mut self, entries: Vec<LexiconEntry>) -> VoxResult<()> {
        if let Some(speech) = self.speech.as_mut() {
            speech.set_hotwords(&entries)?;
        }
        self.machine.set_lexicon(entries);
        Ok(())
    }

    /// Buffers standby microphone PCM into the `300 ms` pre-roll ring without opening an active session.
    pub fn feed_preroll_pcm(&mut self, pcm_f32: &[f32], sample_rate: SampleRateHz) {
        if sample_rate == self.preroll.sample_rate() {
            self.preroll.push_samples(pcm_f32);
        } else {
            let resampled = linear_resample_mono(pcm_f32, sample_rate, self.preroll.sample_rate());
            self.preroll.push_samples(&resampled);
        }
    }

    /// Starts or toggles dictation using the attached [`ContextProvider`] (or default prose context).
    pub fn trigger_down_auto(&mut self, now: Millis) -> VoxResult<Vec<SideEffect>> {
        let (context, surrounding) = if let Some(provider) = self.context_provider.as_ref() {
            provider.snapshot_context()?
        } else {
            (AppContextProfile::default(), SurroundingContext::default())
        };
        self.trigger_down(now, context, surrounding)
    }

    pub fn trigger_down(
        &mut self,
        now: Millis,
        context: AppContextProfile,
        surrounding: SurroundingContext,
    ) -> VoxResult<Vec<SideEffect>> {
        self.dispatch_event(
            VoxEvent::TriggerDown {
                at: now,
                context,
                surrounding,
            },
            now,
        )
    }

    pub fn trigger_up(&mut self, now: Millis) -> VoxResult<Vec<SideEffect>> {
        self.dispatch_event(VoxEvent::TriggerUp { at: now }, now)
    }

    pub fn trigger_double_tap(&mut self, now: Millis) -> VoxResult<Vec<SideEffect>> {
        self.dispatch_event(VoxEvent::TriggerDoubleTap { at: now }, now)
    }

    pub fn swipe_up_lock(
        &mut self,
        now: Millis,
        context: AppContextProfile,
        surrounding: SurroundingContext,
    ) -> VoxResult<Vec<SideEffect>> {
        let initial_effects = self.machine.swipe_up_lock(now, context, surrounding);
        self.execute_effects_cascade(initial_effects, now)
    }

    pub fn cancel(&mut self, now: Millis) -> VoxResult<Vec<SideEffect>> {
        self.dispatch_event(VoxEvent::EscapePressed { at: now }, now)
    }

    pub fn enter_pressed(&mut self, now: Millis) -> VoxResult<Vec<SideEffect>> {
        self.dispatch_event(VoxEvent::EnterPressed { at: now }, now)
    }

    pub fn undo(&mut self, now: Millis) -> VoxResult<Vec<SideEffect>> {
        self.dispatch_event(VoxEvent::UndoRequested { at: now }, now)
    }

    pub fn observe_surrounding_edit(
        &mut self,
        now: Millis,
        edited_text: String,
    ) -> VoxResult<Vec<SideEffect>> {
        self.dispatch_event(
            VoxEvent::SurroundingTextObserved { at: now, edited_text },
            now,
        )
    }

    pub fn mic_disconnected(&mut self, now: Millis) -> VoxResult<Vec<SideEffect>> {
        self.dispatch_event(VoxEvent::MicDisconnected { at: now }, now)
    }

    pub fn tick_timer(&mut self, now: Millis) -> VoxResult<Vec<SideEffect>> {
        let effects = self.dispatch_event(VoxEvent::TimerExpired { at: now }, now)?;
        if self.last_hud.visible {
            let refreshed = self.hud_snapshot(now);
            self.last_hud = refreshed.clone();
            if let Some(obs) = self.observer.as_mut() {
                obs.on_hud_update(&refreshed);
            }
        }
        Ok(effects)
    }

    /// Streams live PCM frames into RMS meter, VAD segmentation, and streaming ASR when capturing.
    pub fn push_audio(
        &mut self,
        pcm_f32: &[f32],
        sample_rate: SampleRateHz,
        now: Millis,
    ) -> VoxResult<Vec<SideEffect>> {
        if pcm_f32.is_empty() {
            return Ok(Vec::new());
        }
        if !self.machine.state().is_capturing_audio() {
            self.feed_preroll_pcm(pcm_f32, sample_rate);
            return Ok(Vec::new());
        }

        self.ingest_active_pcm(pcm_f32, sample_rate, now)
    }

    /// Dispatches an event through [`VoxSessionMachine`] and executes emitted side effects.
    pub fn dispatch_event(&mut self, event: VoxEvent, now: Millis) -> VoxResult<Vec<SideEffect>> {
        let initial_effects = self.machine.step(event);
        self.execute_effects_cascade(initial_effects, now)
    }

    fn execute_effects_cascade(
        &mut self,
        initial_effects: Vec<SideEffect>,
        now: Millis,
    ) -> VoxResult<Vec<SideEffect>> {
        let mut all_effects = Vec::with_capacity(initial_effects.len() + 4);
        let mut pending_effects = VecDeque::from(initial_effects);
        let mut pending_events: VecDeque<VoxEvent> = VecDeque::new();
        let mut cascade_count = 0usize;

        loop {
            while let Some(effect) = pending_effects.pop_front() {
                all_effects.push(effect.clone());
                self.execute_single_effect(effect, now, &mut pending_events)?;
            }

            let Some(next_event) = pending_events.pop_front() else {
                break;
            };

            cascade_count += 1;
            if cascade_count > MAX_CASCADE_STEPS {
                return Err(VoxError::Inference {
                    stage: "orchestrator_cascade",
                    detail: "exceeded bounded event cascade depth".to_owned(),
                });
            }

            let more_effects = self.machine.step(next_event);
            pending_effects.extend(more_effects);
        }

        Ok(all_effects)
    }

    fn execute_single_effect(
        &mut self,
        effect: SideEffect,
        now: Millis,
        follow_up_events: &mut VecDeque<VoxEvent>,
    ) -> VoxResult<()> {
        match effect {
            SideEffect::StartAudioCapture {
                session_id,
                pre_roll,
            } => {
                self.mic_active = true;
                self.vad_frame_buf.clear();
                self.trailing_silence = Millis::ZERO;
                if let Some(vad) = self.vad.as_mut() {
                    vad.reset();
                }
                if let Some(speech) = self.speech.as_mut() {
                    speech.reset_stream()?;
                }
                let want_samples = self.preroll.sample_rate().samples_for(pre_roll);
                let preroll_pcm = self.preroll.drain_recent(want_samples);
                if !preroll_pcm.is_empty()
                    && self.machine.state().active_session_id() == Some(session_id)
                {
                    let sr = self.preroll.sample_rate();
                    self.process_pcm_for_engines(&preroll_pcm, sr, session_id, now, follow_up_events)?;
                }
            }
            SideEffect::StopAudioCapture { .. } => {
                self.mic_active = false;
                self.vad_frame_buf.clear();
                self.trailing_silence = Millis::ZERO;
                self.custom_bars = None;
            }
            SideEffect::SealUtteranceForFinalAsr { session_id } => {
                if let Some(speech) = self.speech.as_mut() {
                    let transcript = speech.finish_utterance()?;
                    follow_up_events.push_back(VoxEvent::FinalTranscriptReady {
                        session_id,
                        transcript,
                    });
                }
            }
            SideEffect::RunFastPolish {
                session_id,
                request,
            } => {
                if self.auto_drive_polish {
                    let result = if self.qwen_polish_mode == QwenPolishMode::BypassRaw {
                        PassthroughPolishBackend.polish(&request)?
                    } else {
                        self.polish.polish(&request)?
                    };
                    follow_up_events.push_back(VoxEvent::PolishCompleted { session_id, result });
                }
            }
            SideEffect::CancelInFlightWork { .. } => {
                self.vad_frame_buf.clear();
                self.trailing_silence = Millis::ZERO;
                if let Some(vad) = self.vad.as_mut() {
                    vad.reset();
                }
                if let Some(speech) = self.speech.as_mut() {
                    let _ = speech.reset_stream();
                }
            }
            SideEffect::UpdateInlinePreedit { text } => {
                if let Some(injector) = self.injector.as_mut() {
                    injector.update_preedit(&text)?;
                }
            }
            SideEffect::ClearInlinePreedit => {
                if let Some(injector) = self.injector.as_mut() {
                    injector.clear_preedit()?;
                }
            }
            SideEffect::CommitPolishedText {
                text,
                replace_selection,
            } => {
                let Some(session_id) = self.machine.state().active_session_id() else {
                    return Ok(());
                };
                let is_secure = self.machine.active_is_secure_field();

                if let Some(injector) = self.injector.as_mut() {
                    match injector.commit_text(&text, replace_selection) {
                        Ok(
                            InjectionOutcome::CommittedNativeIme
                            | InjectionOutcome::CommittedAccessibility
                            | InjectionOutcome::CommittedClipboardFallback,
                        ) => {
                            if !is_secure {
                                if self.recent_history.len() >= MAX_RECENT_HISTORY {
                                    self.recent_history.pop_front();
                                }
                                self.recent_history.push_back(text);
                            }
                            follow_up_events
                                .push_back(VoxEvent::CommitSucceeded { session_id, at: now });
                        }
                        Ok(InjectionOutcome::RejectedCopiedOnly) | Err(_) => {
                            follow_up_events.push_back(VoxEvent::CommitRejectedFallbackCopied {
                                session_id,
                                at: now,
                            });
                        }
                    }
                }
            }
            SideEffect::ReplaceCommittedWithRaw {
                polished_text,
                raw_text,
            } => {
                if let Some(obs) = self.observer.as_mut() {
                    obs.on_replace_last_commit(&polished_text, &raw_text)?;
                }
            }
            SideEffect::CopyToClipboardFallback { text } => {
                if !self.machine.active_is_secure_field() {
                    if let Some(obs) = self.observer.as_mut() {
                        obs.on_clipboard_fallback(&text)?;
                    }
                }
            }
            SideEffect::RecordCommitObservation { observation } => {
                if !self.machine.active_is_secure_field() {
                    if self.observations.len() >= MAX_OBSERVATION_QUEUE {
                        self.observations.pop_front();
                    }
                    self.observations.push_back(observation.clone());
                    if let Some(obs) = self.observer.as_mut() {
                        obs.on_commit_observation(&observation);
                    }
                }
            }
            SideEffect::RenderHud | SideEffect::DismissHud => {
                let snapshot = self.hud_snapshot(now);
                self.last_hud = snapshot.clone();
                if let Some(obs) = self.observer.as_mut() {
                    obs.on_hud_update(&snapshot);
                }
            }
        }
        Ok(())
    }

    fn ingest_active_pcm(
        &mut self,
        pcm_f32: &[f32],
        sample_rate: SampleRateHz,
        now: Millis,
    ) -> VoxResult<Vec<SideEffect>> {
        let Some(session_id) = self.machine.state().active_session_id() else {
            return Ok(Vec::new());
        };

        let mut follow_up_events = VecDeque::new();
        self.process_pcm_for_engines(pcm_f32, sample_rate, session_id, now, &mut follow_up_events)?;

        let mut combined_effects = Vec::new();
        while let Some(ev) = follow_up_events.pop_front() {
            let effs = self.dispatch_event(ev, now)?;
            combined_effects.extend(effs);
        }
        Ok(combined_effects)
    }

    fn process_pcm_for_engines(
        &mut self,
        pcm_f32: &[f32],
        sample_rate: SampleRateHz,
        session_id: SessionIdAlias,
        now: Millis,
        events: &mut VecDeque<VoxEvent>,
    ) -> VoxResult<()> {
        let rms = compute_rms(pcm_f32);
        let rms_db = Decibels::from_rms(rms);
        events.push_back(VoxEvent::AudioLevelUpdated { session_id, rms_db });

        let mut saw_speech = false;
        let mut pause_reached: Option<Millis> = None;

        if let Some(vad) = self.vad.as_mut() {
            let target_sr = vad.sample_rate();
            let resampled;
            let vad_input = if sample_rate == target_sr {
                pcm_f32
            } else {
                resampled = linear_resample_mono(pcm_f32, sample_rate, target_sr);
                &resampled
            };

            let frame_len = vad.frame_samples().max(1);
            let frame_ms = Millis::new(
                ((frame_len as u64).saturating_mul(1_000) / (target_sr.as_u32() as u64)).max(1),
            );
            self.vad_frame_buf.extend(
                vad_input
                    .iter()
                    .map(|&s| if s.is_finite() { s } else { 0.0 }),
            );

            let mut offset = 0usize;
            while offset + frame_len <= self.vad_frame_buf.len() {
                let decision = vad.process_frame(&self.vad_frame_buf[offset..offset + frame_len])?;
                offset += frame_len;
                if decision.is_speech || decision.speech_probability >= 0.5 {
                    self.trailing_silence = Millis::ZERO;
                    saw_speech = true;
                    pause_reached = None;
                } else {
                    self.trailing_silence = self.trailing_silence.saturating_add(frame_ms);
                    if decision.utterance_ended || self.trailing_silence >= Millis::HANDS_FREE_PAUSE
                    {
                        pause_reached = Some(self.trailing_silence);
                    }
                }
            }
            if offset > 0 {
                self.vad_frame_buf.drain(0..offset);
            }
        } else if rms_db >= Decibels::WHISPER_THRESHOLD {
            self.trailing_silence = Millis::ZERO;
            saw_speech = true;
        } else {
            let chunk_ms = Millis::new(
                ((pcm_f32.len() as u64).saturating_mul(1_000) / (sample_rate.as_u32() as u64))
                    .max(1),
            );
            self.trailing_silence = self.trailing_silence.saturating_add(chunk_ms);
            if self.trailing_silence >= Millis::HANDS_FREE_PAUSE {
                pause_reached = Some(self.trailing_silence);
            }
        }

        let is_hands_free = matches!(
            self.machine.state(),
            VoxSessionState::Capturing {
                mode: voxflow_types::TriggerMode::HandsFreeLocked,
                ..
            }
        );
        if !saw_speech && !is_hands_free && rms >= 0.008 {
            saw_speech = true;
        }

        if saw_speech {
            events.push_back(VoxEvent::VadSpeechStart {
                session_id,
                at: now,
            });
        }

        if let Some(speech) = self.speech.as_mut() {
            if let Some(RawTranscript { text, .. }) = speech.push_audio(pcm_f32, sample_rate)? {
                if !text.is_empty() {
                    events.push_back(VoxEvent::PartialTranscriptReady { session_id, text });
                }
            }
        }

        if let Some(silence_duration) = pause_reached {
            events.push_back(VoxEvent::VadSilencePause {
                session_id,
                silence_duration,
                at: now,
            });
        }

        Ok(())
    }
}

type SessionIdAlias = voxflow_types::SessionId;

fn compute_rms(pcm: &[f32]) -> f32 {
    if pcm.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0f64;
    let mut count = 0usize;
    for &sample in pcm {
        if sample.is_finite() {
            let s = sample as f64;
            sum_sq += s * s;
        }
        count += 1;
    }
    if count == 0 {
        return 0.0;
    }
    (sum_sq / (count as f64)).sqrt() as f32
}

fn linear_resample_mono(input: &[f32], src_rate: SampleRateHz, dst_rate: SampleRateHz) -> Vec<f32> {
    if input.is_empty() {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }
    let ratio = (src_rate.as_u32() as f64) / (dst_rate.as_u32() as f64);
    let out_len = ((input.len() as f64) / ratio).round() as usize;
    if out_len == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let i0 = (src_pos.floor() as usize).min(input.len() - 1);
        let i1 = (i0 + 1).min(input.len() - 1);
        let frac = (src_pos - (i0 as f64)) as f32;
        let s0 = if input[i0].is_finite() { input[i0] } else { 0.0 };
        let s1 = if input[i1].is_finite() { input[i1] } else { 0.0 };
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}
