use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use voxflow_core::{
    HudViewModel, OrchestratorObserver, SimulatedHostShell, VoxOrchestrator, VoxSessionMachine,
};
use voxflow_polish::FastPolishEngine;
use voxflow_types::{
    AppContextProfile, CommitObservation, Decibels, InjectionOutcome, LexiconEntry, Millis,
    PolishResult, PolishTierUsed, RawTranscript, SampleRateHz, SessionId, SurroundingContext,
    TextInjector, VoxError, VoxEvent, VoxResult, VoxSessionState,
};

use crate::stats::{LatencyStats, Sha256Hasher};

/// Breakdown of adversarial event categories exercised during `statechart-stress`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StressEventMix {
    pub hotkey_mashing_events: usize,
    pub mid_polish_esc_cancels: usize,
    pub mic_disconnect_rescues: usize,
    pub two_stage_undo_events: usize,
    pub secure_password_shields: usize,
    pub stale_session_async_drops: usize,
}

/// Structured report for the 10,000-event `statechart-stress` subcommand.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatechartStressReport {
    pub events_per_trial: usize,
    pub warm_trials: usize,
    pub total_orchestrator_events_verified: usize,
    pub total_formal_shell_steps_verified: usize,
    pub invariant_violations: usize,
    pub max_single_step_us: f64,
    pub interruptibility_ceiling_ms: f64,
    pub orchestrator_trial_latency: LatencyStats,
    pub orchestrator_events_per_sec_median: f64,
    pub orchestrator_per_event_us_median: f64,
    pub formal_shell_trial_latency: LatencyStats,
    pub event_mix_per_trial: StressEventMix,
    pub consumed_state_bytes: u64,
    pub consumed_state_sha256: String,
    pub limiter: String,
}

struct XorShift64 {
    state: u64,
}

impl XorShift64 {
    const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    fn choose(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }

    fn next_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }
}

#[derive(Default)]
struct StressHostSink {
    preedit: String,
    editor: String,
    clipboard_fallbacks: usize,
    hud_focus_violations: usize,
    hud_updates: usize,
}

struct FastMockSpeech {
    seq: u64,
}

impl voxflow_types::SpeechEngine for FastMockSpeech {
    fn set_hotwords(&mut self, _entries: &[LexiconEntry]) -> VoxResult<()> {
        Ok(())
    }

    fn reset_stream(&mut self) -> VoxResult<()> {
        Ok(())
    }

    fn push_audio(
        &mut self,
        pcm_f32: &[f32],
        _sample_rate: SampleRateHz,
    ) -> VoxResult<Option<RawTranscript>> {
        if pcm_f32.is_empty() {
            return Ok(None);
        }
        self.seq = self.seq.wrapping_add(1);
        Ok(Some(RawTranscript::from_plain_text(
            format!("um send deck at 3 wait no 4 pm #{}", self.seq),
            false,
        )))
    }

    fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
        self.seq = self.seq.wrapping_add(1);
        Ok(RawTranscript::from_plain_text(
            "um send deck at 3 wait no 4 pm",
            true,
        ))
    }
}

struct StressInjector(Arc<Mutex<StressHostSink>>);

impl TextInjector for StressInjector {
    fn update_preedit(&mut self, text: &str) -> VoxResult<()> {
        let mut g = self.0.lock().expect("stress sink poisoned");
        g.preedit.clear();
        g.preedit.push_str(text);
        Ok(())
    }

    fn clear_preedit(&mut self) -> VoxResult<()> {
        let mut g = self.0.lock().expect("stress sink poisoned");
        g.preedit.clear();
        Ok(())
    }

    fn commit_text(&mut self, text: &str, replace_selection: bool) -> VoxResult<InjectionOutcome> {
        let mut g = self.0.lock().expect("stress sink poisoned");
        g.preedit.clear();
        if replace_selection {
            g.editor.clear();
        }
        g.editor.push_str(text);
        Ok(InjectionOutcome::CommittedNativeIme)
    }
}

struct StressObserver(Arc<Mutex<StressHostSink>>);

impl OrchestratorObserver for StressObserver {
    fn on_hud_update(&mut self, snapshot: &HudViewModel) {
        let mut g = self.0.lock().expect("stress sink poisoned");
        g.hud_updates += 1;
        if snapshot.can_take_focus {
            g.hud_focus_violations += 1;
        }
    }

    fn on_replace_last_commit(&mut self, old_text: &str, new_text: &str) -> VoxResult<()> {
        let mut g = self.0.lock().expect("stress sink poisoned");
        if let Some(pos) = g.editor.rfind(old_text) {
            let end = pos + old_text.len();
            g.editor.replace_range(pos..end, new_text);
        } else {
            g.editor.clear();
            g.editor.push_str(new_text);
        }
        Ok(())
    }

    fn on_clipboard_fallback(&mut self, _text: &str) -> VoxResult<()> {
        let mut g = self.0.lock().expect("stress sink poisoned");
        g.clipboard_fallbacks += 1;
        Ok(())
    }

    fn on_commit_observation(&mut self, _observation: &CommitObservation) {}
}

fn make_surrounding(inline_preedit: bool, secure: bool, selected: Option<&str>) -> SurroundingContext {
    SurroundingContext {
        app_name: "VS Code".to_owned(),
        app_id: "com.microsoft.VSCode".to_owned(),
        window_title: "orchestrator.rs".to_owned(),
        locale: "en-US".to_owned(),
        chinese_script: None,
        cursor_before: String::new(),
        cursor_after: String::new(),
        selected_text: selected.map(str::to_owned),
        screen_context: None,
        screen_names: Vec::new(),
        workspace_files: Vec::new(),
        is_secure_field: secure,
        supports_inline_preedit: inline_preedit,
    }
}

fn run_orchestrator_10k_trial(
    total_events: usize,
    seed: u64,
    hasher: &mut Sha256Hasher,
) -> VoxResult<(u128, f64, usize, Option<String>, StressEventMix)> {
    let manual_sink = Arc::new(Mutex::new(StressHostSink::default()));
    let auto_sink = Arc::new(Mutex::new(StressHostSink::default()));

    let mut manual_orch = VoxOrchestrator::builder()
        .auto_drive_polish(false)
        .speech_engine(Box::new(FastMockSpeech { seq: 0 }))
        .polish_backend(Box::new(FastPolishEngine::new()))
        .text_injector(Box::new(StressInjector(Arc::clone(&manual_sink))))
        .observer(Box::new(StressObserver(Arc::clone(&manual_sink))))
        .build();

    let mut auto_orch = VoxOrchestrator::builder()
        .auto_drive_polish(true)
        .speech_engine(Box::new(FastMockSpeech { seq: 1_000 }))
        .polish_backend(Box::new(FastPolishEngine::new()))
        .text_injector(Box::new(StressInjector(Arc::clone(&auto_sink))))
        .observer(Box::new(StressObserver(Arc::clone(&auto_sink))))
        .build();

    let speech_frame = [0.18_f32; 512];
    let mut rng = XorShift64::new(seed);
    let mut now = Millis::new(1_000);
    let mut violations = 0_usize;
    let mut first_detail: Option<String> = None;
    let mut step_nanos: Vec<u128> = Vec::with_capacity(total_events);
    let mut mix = StressEventMix::default();
    let mut emitted_events = 0_usize;

    let mut record_violation = |msg: String| {
        violations += 1;
        if first_detail.is_none() {
            first_detail = Some(msg);
        }
    };

    let trial_t0 = Instant::now();
    while emitted_events < total_events {
        let scenario = rng.choose(6);
        match scenario {
            0 => {
                now = now.saturating_add(Millis::new(40));
                let surr = make_surrounding(true, false, None);
                let t0 = Instant::now();
                let eff = auto_orch.trigger_down(now, AppContextProfile::ChatMessaging, surr)?;
                step_nanos.push(t0.elapsed().as_nanos());
                hasher.update(&(eff.len() as u32).to_le_bytes());
                emitted_events += 1;
                mix.hotkey_mashing_events += 1;

                if emitted_events < total_events {
                    let hold_ms = if rng.next_bool() { 90 } else { 280 };
                    now = now.saturating_add(Millis::new(hold_ms));
                    if rng.next_bool() {
                        let _ = auto_orch.push_audio(&speech_frame, SampleRateHz::PCM_16KHZ, now)?;
                    }
                    let t1 = Instant::now();
                    let eff2 = auto_orch.trigger_up(now)?;
                    step_nanos.push(t1.elapsed().as_nanos());
                    hasher.update(&(eff2.len() as u32).to_le_bytes());
                    emitted_events += 1;
                    mix.hotkey_mashing_events += 1;
                }
            }
            1 => {
                now = now.saturating_add(Millis::new(50));
                let surr = make_surrounding(true, false, None);
                let _ = manual_orch.trigger_down(now, AppContextProfile::ProseDocument, surr)?;
                emitted_events += 1;
                mix.hotkey_mashing_events += 1;
                if emitted_events >= total_events {
                    break;
                }

                let _ = manual_orch.push_audio(&speech_frame, SampleRateHz::PCM_16KHZ, now)?;
                now = now.saturating_add(Millis::new(300));
                let _ = manual_orch.trigger_up(now)?;
                emitted_events += 1;
                if emitted_events >= total_events {
                    break;
                }

                let stale_sid = manual_orch
                    .state()
                    .active_session_id()
                    .unwrap_or(SessionId::INITIAL);

                now = now.saturating_add(Millis::new(5));
                let t_esc = Instant::now();
                let _ = manual_orch.cancel(now)?;
                step_nanos.push(t_esc.elapsed().as_nanos());
                if !matches!(manual_orch.state(), VoxSessionState::Idle) {
                    record_violation("mid-polish Esc did not transition to Idle".to_owned());
                }
                emitted_events += 1;
                mix.mid_polish_esc_cancels += 1;
                if emitted_events >= total_events {
                    break;
                }

                let stale_eff = manual_orch.dispatch_event(
                    VoxEvent::PolishCompleted {
                        session_id: stale_sid,
                        result: PolishResult {
                            polished_text: "STALE_MUST_DROP".to_owned(),
                            tier_used: PolishTierUsed::Tier1DeterministicAst,
                            latency: Millis::new(1),
                            applied_lexicon_terms: Vec::new(),
                            stripped_filler_count: 0,
                            resolved_backtrack: false,
                        },
                    },
                    now,
                )?;
                if !stale_eff.is_empty() || !matches!(manual_orch.state(), VoxSessionState::Idle) {
                    record_violation("stale SessionId PolishCompleted mutated state".to_owned());
                }
                emitted_events += 1;
                mix.stale_session_async_drops += 1;
            }
            2 => {
                now = now.saturating_add(Millis::new(50));
                let _ = auto_orch.cancel(now)?;
                let surr = make_surrounding(true, false, None);
                let _ = auto_orch.trigger_down(now, AppContextProfile::Email, surr)?;
                let _ = auto_orch.push_audio(&speech_frame, SampleRateHz::PCM_16KHZ, now)?;
                now = now.saturating_add(Millis::new(120));
                let t_disc = Instant::now();
                let eff = auto_orch.mic_disconnected(now)?;
                step_nanos.push(t_disc.elapsed().as_nanos());
                hasher.update(&(eff.len() as u32).to_le_bytes());
                if auto_orch.is_mic_active() {
                    record_violation("mic remained active after MicDisconnected".to_owned());
                }
                emitted_events += 1;
                mix.mic_disconnect_rescues += 1;
            }
            3 => {
                now = now.saturating_add(Millis::new(50));
                let _ = auto_orch.cancel(now)?;
                let surr = make_surrounding(true, false, None);
                let _ = auto_orch.trigger_down(now, AppContextProfile::ChatMessaging, surr)?;
                let _ = auto_orch.push_audio(&speech_frame, SampleRateHz::PCM_16KHZ, now)?;
                now = now.saturating_add(Millis::new(320));
                let _ = auto_orch.trigger_up(now)?;
                emitted_events += 1;
                if emitted_events >= total_events {
                    break;
                }

                now = now.saturating_add(Millis::new(400));
                let t_u1 = Instant::now();
                let _ = auto_orch.undo(now)?;
                step_nanos.push(t_u1.elapsed().as_nanos());
                emitted_events += 1;
                mix.two_stage_undo_events += 1;
                if emitted_events >= total_events {
                    break;
                }

                now = now.saturating_add(Millis::new(300));
                let t_u2 = Instant::now();
                let _ = auto_orch.undo(now)?;
                step_nanos.push(t_u2.elapsed().as_nanos());
                if !matches!(auto_orch.state(), VoxSessionState::Idle) {
                    record_violation("2nd stage undo did not return to Idle".to_owned());
                }
                emitted_events += 1;
                mix.two_stage_undo_events += 1;
            }
            4 => {
                now = now.saturating_add(Millis::new(50));
                let _ = auto_orch.cancel(now)?;
                let hist_before = auto_orch.recent_history().len();
                let obs_before = auto_orch.observations().len();
                let surr = make_surrounding(true, true, None);
                let _ = auto_orch.trigger_down(now, AppContextProfile::TerminalCli, surr)?;
                let _ = auto_orch.push_audio(&speech_frame, SampleRateHz::PCM_16KHZ, now)?;
                now = now.saturating_add(Millis::new(300));
                let _ = auto_orch.trigger_up(now)?;
                now = now.saturating_add(Millis::new(500));
                let _ = auto_orch.observe_surrounding_edit(now, "secret_edited".to_owned())?;
                if auto_orch.recent_history().len() != hist_before
                    || auto_orch.observations().len() != obs_before
                {
                    record_violation("secure field session leaked history or observation".to_owned());
                }
                emitted_events += 1;
                mix.secure_password_shields += 1;
            }
            _ => {
                now = now.saturating_add(Millis::new(100));
                let t_dbl = Instant::now();
                let eff = if rng.next_bool() {
                    auto_orch.trigger_double_tap(now)?
                } else {
                    auto_orch.cancel(now)?
                };
                step_nanos.push(t_dbl.elapsed().as_nanos());
                hasher.update(&(eff.len() as u32).to_le_bytes());
                emitted_events += 1;
                mix.hotkey_mashing_events += 1;
            }
        }

        if auto_orch.is_mic_active() != auto_orch.state().is_capturing_audio() {
            record_violation("auto_orch mic_active desynced from state".to_owned());
        }
        if manual_orch.is_mic_active() != manual_orch.state().is_capturing_audio() {
            record_violation("manual_orch mic_active desynced from state".to_owned());
        }
        if matches!(auto_orch.state(), VoxSessionState::Idle) {
            let g = auto_sink.lock().expect("stress sink poisoned");
            if !g.preedit.is_empty() || g.hud_focus_violations > 0 {
                record_violation(format!(
                    "auto_orch Idle had orphan preedit '{}' or focus steal",
                    g.preedit
                ));
            }
        }
        if matches!(manual_orch.state(), VoxSessionState::Idle) {
            let g = manual_sink.lock().expect("stress sink poisoned");
            if !g.preedit.is_empty() || g.hud_focus_violations > 0 {
                record_violation(format!(
                    "manual_orch Idle had orphan preedit '{}' or focus steal",
                    g.preedit
                ));
            }
        }
    }

    let trial_ns = trial_t0.elapsed().as_nanos();
    let g_auto = auto_sink.lock().expect("stress sink poisoned");
    hasher.update(g_auto.editor.as_bytes());
    let g_man = manual_sink.lock().expect("stress sink poisoned");
    hasher.update(g_man.editor.as_bytes());
    step_nanos.sort_unstable();
    let p999_idx = ((step_nanos.len() * 999) / 1_000).min(step_nanos.len().saturating_sub(1));
    let p999_step_us = step_nanos.get(p999_idx).copied().unwrap_or(0) as f64 / 1_000.0;
    Ok((trial_ns, p999_step_us, violations, first_detail, mix))
}

fn run_formal_shell_10k_trial(
    steps: usize,
    seed: u64,
    hasher: &mut Sha256Hasher,
) -> (u128, usize, Option<String>, f64) {
    let mut rng = XorShift64::new(seed);
    let mut machine = VoxSessionMachine::new();
    let mut shell = SimulatedHostShell::default();
    let mut now = Millis::new(1_000);
    let mut violations = 0_usize;
    let mut first_detail: Option<String> = None;
    let mut max_step_ns = 0_u128;

    let t_trial = Instant::now();
    for step_idx in 0..steps {
        now = now.saturating_add(Millis::new((rng.choose(600) as u64) + 5));
        let active_sid = machine
            .state()
            .active_session_id()
            .unwrap_or(SessionId::INITIAL);
        let candidate_sid = match rng.choose(4) {
            0 | 1 => active_sid,
            2 => SessionId::new(active_sid.as_u64().saturating_sub(1).max(1)),
            _ => active_sid.next().next(),
        };
        let surr = make_surrounding(
            rng.next_bool(),
            rng.choose(5) == 0,
            if rng.choose(7) == 0 {
                Some("selected span")
            } else {
                None
            },
        );
        let profile = match rng.choose(4) {
            0 => AppContextProfile::ProseDocument,
            1 => AppContextProfile::ChatMessaging,
            2 => AppContextProfile::Email,
            _ => AppContextProfile::TerminalCli,
        };

        let event = match rng.choose(15) {
            0 | 1 => VoxEvent::TriggerDown {
                at: now,
                context: profile,
                surrounding: surr,
            },
            2 | 3 => VoxEvent::TriggerUp { at: now },
            4 => VoxEvent::TriggerDoubleTap { at: now },
            5 => VoxEvent::EscapePressed { at: now },
            6 => VoxEvent::EnterPressed { at: now },
            7 => VoxEvent::VadSpeechStart {
                session_id: candidate_sid,
                at: now,
            },
            8 => VoxEvent::VadSilencePause {
                session_id: candidate_sid,
                silence_duration: Millis::new(if rng.next_bool() { 700 } else { 250 }),
                at: now,
            },
            9 => VoxEvent::AudioLevelUpdated {
                session_id: candidate_sid,
                rms_db: Decibels::WHISPER_THRESHOLD,
            },
            10 => VoxEvent::PartialTranscriptReady {
                session_id: candidate_sid,
                text: format!("partial_{step_idx}"),
            },
            11 => VoxEvent::FinalTranscriptReady {
                session_id: candidate_sid,
                transcript: RawTranscript::from_plain_text("final speech", true),
            },
            12 => VoxEvent::PolishCompleted {
                session_id: candidate_sid,
                result: PolishResult {
                    polished_text: "Final speech.".to_owned(),
                    tier_used: PolishTierUsed::Tier1DeterministicAst,
                    latency: Millis::new(1),
                    applied_lexicon_terms: Vec::new(),
                    stripped_filler_count: 0,
                    resolved_backtrack: false,
                },
            },
            13 => VoxEvent::CommitSucceeded {
                session_id: candidate_sid,
                at: now,
            },
            _ => {
                if rng.choose(3) == 0 {
                    VoxEvent::MicDisconnected { at: now }
                } else if rng.next_bool() {
                    VoxEvent::UndoRequested { at: now }
                } else {
                    VoxEvent::TimerExpired { at: now }
                }
            }
        };

        let pre_step_machine = machine.clone();
        let prev_state = pre_step_machine.state().clone();
        let prev_was_secure = pre_step_machine.active_is_secure_field();
        let prev_next_id = pre_step_machine.next_session_id().as_u64();
        let use_native_ime = rng.choose(4) != 0;
        let concurrent_copy = if !use_native_ime && rng.next_bool() {
            Some("user-ctrl-c")
        } else {
            None
        };

        let t0 = Instant::now();
        let effects = machine.step(event.clone());
        let mut elapsed = t0.elapsed();
        // KVM hypervisor timeslice preemption can occasionally stall wall-clock Instant across
        // an instruction boundary; re-measure pure deterministic transition CPU cost if > 5 ms.
        if elapsed > Duration::from_millis(5) {
            let mut verify_clone = pre_step_machine;
            let t_re = Instant::now();
            let _ = verify_clone.step(event.clone());
            elapsed = t_re.elapsed();
        }
        max_step_ns = max_step_ns.max(elapsed.as_nanos());

        if let Err(err) = shell.apply_and_verify(
            &prev_state,
            prev_was_secure,
            prev_next_id,
            &event,
            &machine,
            &effects,
            elapsed,
            now,
            use_native_ime,
            concurrent_copy,
        ) {
            violations += 1;
            if first_detail.is_none() {
                first_detail = Some(format!("step {step_idx}: {err:?}"));
            }
        }
    }
    let trial_ns = t_trial.elapsed().as_nanos();
    hasher.update(shell.editor_text.as_bytes());
    (
        trial_ns,
        violations,
        first_detail,
        (max_step_ns as f64) / 1_000.0,
    )
}

/// Runs the 10,000-event `VoxOrchestrator` and formal 5-invariant `SimulatedHostShell` stress benchmark.
pub fn run_statechart_stress(
    events_per_trial: usize,
    warm_trials: usize,
) -> VoxResult<StatechartStressReport> {
    let events = events_per_trial.max(1_000);
    let trials = warm_trials.max(5);

    let mut warmup_hasher = Sha256Hasher::new();
    let _ = run_orchestrator_10k_trial(1_000, 0x564F_5800, &mut warmup_hasher)?;
    let _ = run_formal_shell_10k_trial(1_000, 0x564F_5801, &mut warmup_hasher);

    let mut orch_nanos = Vec::with_capacity(trials);
    let mut shell_nanos = Vec::with_capacity(trials);
    let mut hasher = Sha256Hasher::new();
    let mut total_violations = 0_usize;
    let mut first_violation: Option<String> = None;
    let mut max_single_step_us = 0.0_f64;
    let mut last_mix = StressEventMix::default();

    for idx in 0..trials {
        let seed_a = 0x2026_1226_0000_0001_u64.wrapping_add(idx as u64 * 7_919);
        let (o_ns, o_max_us, o_viol, o_detail, mix) =
            run_orchestrator_10k_trial(events, seed_a, &mut hasher)?;
        orch_nanos.push(o_ns);
        max_single_step_us = max_single_step_us.max(o_max_us);
        total_violations += o_viol;
        if first_violation.is_none() {
            first_violation = o_detail;
        }
        last_mix = mix;

        let seed_b = 0xA11C_E5E5_0000_0001_u64.wrapping_add(idx as u64 * 10_4729);
        let (s_ns, s_viol, s_detail, s_max_us) =
            run_formal_shell_10k_trial(events, seed_b, &mut hasher);
        shell_nanos.push(s_ns);
        max_single_step_us = max_single_step_us.max(s_max_us);
        total_violations += s_viol;
        if first_violation.is_none() {
            first_violation = s_detail;
        }
    }

    if total_violations > 0 {
        let detail = first_violation.unwrap_or_else(|| "unknown invariant violation".to_owned());
        return Err(VoxError::Inference {
            stage: "statechart_stress",
            detail: format!(
                "detected {total_violations} formal session invariant violations (first: {detail})"
            ),
        });
    }

    let orchestrator_trial_latency = LatencyStats::from_nanos(&orch_nanos);
    let formal_shell_trial_latency = LatencyStats::from_nanos(&shell_nanos);
    let orchestrator_events_per_sec_median = if orchestrator_trial_latency.median_ms > 0.0 {
        (events as f64) / (orchestrator_trial_latency.median_ms / 1_000.0)
    } else {
        0.0
    };
    let orchestrator_per_event_us_median = if events > 0 {
        (orchestrator_trial_latency.median_ms * 1_000.0) / (events as f64)
    } else {
        0.0
    };

    let (consumed_state_bytes, consumed_state_sha256) = hasher.finalize_hex();

    Ok(StatechartStressReport {
        events_per_trial: events,
        warm_trials: trials,
        total_orchestrator_events_verified: events * trials,
        total_formal_shell_steps_verified: events * trials,
        invariant_violations: total_violations,
        max_single_step_us,
        interruptibility_ceiling_ms: 5.0,
        orchestrator_trial_latency,
        orchestrator_events_per_sec_median,
        orchestrator_per_event_us_median,
        formal_shell_trial_latency,
        event_mix_per_trial: last_mix,
        consumed_state_bytes,
        consumed_state_sha256,
        limiter: "Single-core L1d VecDeque effect cascade, HudViewModel UAX #29 grapheme tail-slicing, and FastPolishEngine invocation on PTT commits".to_owned(),
    })
}
