#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use voxflow_core::{
    format_tabular_elapsed, grapheme_indices, tail_slice_ghost_preview,
    truncate_utf8_grapheme_safe, AppContextProfile, CommitObservation, Decibels,
    HudCapsuleGeometry, HudContextBadge, HudSignalKind, HudViewModel, InjectionOutcome,
    LexiconEntry, Millis, NoticeKind, OrchestratorObserver, PolishBackend, PolishRequest,
    PolishResult, PolishTierUsed, RawTranscript, SampleRateHz, SessionId, SideEffect,
    SimulatedHostShell, SpeechEngine, SurroundingContext, TextInjector, TriggerMode, UndoStage,
    VadDecision, VadEngine, VoxEvent, VoxOrchestrator, VoxResult, VoxSessionMachine,
    VoxSessionState,
};

fn make_surrounding(inline_preedit: bool, secure: bool, selected: Option<&str>) -> SurroundingContext {
    SurroundingContext {
        app_name: "TestEditor".to_owned(),
        app_id: "dev.voxflow.editor".to_owned(),
        window_title: "main.rs".to_owned(),
        locale: "en-US".to_owned(),
        chinese_script: None,
        cursor_before: "Hello ".to_owned(),
        cursor_after: String::new(),
        selected_text: selected.map(str::to_owned),
        screen_context: None,
        screen_names: Vec::new(),
        workspace_files: Vec::new(),
        is_secure_field: secure,
        supports_inline_preedit: inline_preedit,
    }
}

fn mock_polish_result(text: &str) -> PolishResult {
    PolishResult {
        polished_text: text.to_owned(),
        tier_used: PolishTierUsed::Tier1DeterministicAst,
        latency: Millis::new(2),
        applied_lexicon_terms: Vec::new(),
        stripped_filler_count: 1,
        resolved_backtrack: true,
    }
}

#[test]
fn trigger_down_starts_audio_at_0ms_with_300ms_preroll_and_selected_text_auto_command() {
    let mut machine = VoxSessionMachine::new();
    let surr = make_surrounding(true, false, Some("make this paragraph concise"));
    let effects = machine.step(VoxEvent::TriggerDown {
        at: Millis::ZERO,
        context: AppContextProfile::ProseDocument,
        surrounding: surr,
    });

    assert_eq!(
        effects,
        vec![
            SideEffect::StartAudioCapture {
                session_id: SessionId::INITIAL,
                pre_roll: Millis::PRE_ROLL_WINDOW,
            },
            SideEffect::RenderHud,
        ]
    );

    match machine.state() {
        VoxSessionState::Capturing {
            id,
            mode,
            started_at,
            context,
            ..
        } => {
            assert_eq!(*id, SessionId::INITIAL);
            assert_eq!(*mode, TriggerMode::PushToTalk);
            assert_eq!(*started_at, Millis::ZERO);
            assert_eq!(
                *context,
                AppContextProfile::SelectedTextCommand {
                    selected_text: "make this paragraph concise".to_owned()
                }
            );
        }
        other => panic!("expected Capturing, got {other:?}"),
    }

    let hud = HudViewModel::project(machine.state(), Millis::new(40), None, false);
    assert!(hud.visible);
    assert!(!hud.can_take_focus);
    assert_eq!(hud.geometry, HudCapsuleGeometry::Compact176x40);
    assert_eq!((hud.width_pt, hud.height_pt), (176, 40));
    assert_eq!(hud.context_badge, HudContextBadge::SelectedTextCommand);
    assert_eq!(hud.badge_label, "Rewrite");

    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: SessionId::INITIAL,
        text: "shorten to one sentence".to_owned(),
    });
    machine.step(VoxEvent::TriggerUp {
        at: Millis::new(500),
    });
    machine.step(VoxEvent::FinalTranscriptReady {
        session_id: SessionId::INITIAL,
        transcript: RawTranscript::from_plain_text("shorten to one sentence", true),
    });
    let commit_effects = machine.step(VoxEvent::PolishCompleted {
        session_id: SessionId::INITIAL,
        result: mock_polish_result("Concise summary."),
    });

    assert!(commit_effects.contains(&SideEffect::CommitPolishedText {
        text: "Concise summary.".to_owned(),
        replace_selection: true,
    }));
}

#[test]
fn ptt_hysteresis_220ms_toggle_vs_seal_vs_silent_zero_speech_release() {
    let mut machine = VoxSessionMachine::new();

    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(100),
        context: AppContextProfile::ChatMessaging,
        surrounding: make_surrounding(true, false, None),
    });
    let silence_release = machine.step(VoxEvent::TriggerUp {
        at: Millis::new(320),
    });
    assert_eq!(*machine.state(), VoxSessionState::Idle);
    assert!(silence_release.contains(&SideEffect::StopAudioCapture {
        session_id: SessionId::new(1),
    }));
    assert!(silence_release.contains(&SideEffect::ClearInlinePreedit));
    assert!(silence_release.contains(&SideEffect::DismissHud));

    let s2 = machine.next_session_id();
    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(1_000),
        context: AppContextProfile::ChatMessaging,
        surrounding: make_surrounding(true, false, None),
    });
    machine.step(VoxEvent::TriggerUp {
        at: Millis::new(1_180),
    });
    match machine.state() {
        VoxSessionState::Capturing { id, mode, .. } => {
            assert_eq!(*id, s2);
            assert_eq!(*mode, TriggerMode::ToggleToTalk);
        }
        other => panic!("expected ToggleToTalk Capturing, got {other:?}"),
    }
    let latched_hud = HudViewModel::project(machine.state(), Millis::new(1_200), None, false);
    assert_eq!(latched_hud.geometry, HudCapsuleGeometry::Latched212x40);
    assert_eq!((latched_hud.width_pt, latched_hud.height_pt), (212, 40));
    assert_eq!(latched_hud.signal, HudSignalKind::LatchedAmber);

    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: s2,
        text: "shipping tonight".to_owned(),
    });
    let seal_effects = machine.step(VoxEvent::TriggerDown {
        at: Millis::new(2_000),
        context: AppContextProfile::ChatMessaging,
        surrounding: make_surrounding(true, false, None),
    });
    assert!(matches!(machine.state(), VoxSessionState::Polishing { .. }));
    assert!(seal_effects.contains(&SideEffect::SealUtteranceForFinalAsr { session_id: s2 }));
}

#[test]
fn double_tap_within_300ms_and_swipe_up_lock_continuous_hands_free_650ms_pause() {
    let mut machine = VoxSessionMachine::new();
    let surr = make_surrounding(true, false, None);

    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(0),
        context: AppContextProfile::ProseDocument,
        surrounding: surr.clone(),
    });
    machine.step(VoxEvent::TriggerUp {
        at: Millis::new(90),
    });
    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(250),
        context: AppContextProfile::ProseDocument,
        surrounding: surr.clone(),
    });
    machine.step(VoxEvent::TriggerUp {
        at: Millis::new(330),
    });

    let first_id = match machine.state() {
        VoxSessionState::Capturing { id, mode, .. } => {
            assert_eq!(*mode, TriggerMode::HandsFreeLocked);
            *id
        }
        other => panic!("expected HandsFreeLocked Capturing, got {other:?}"),
    };

    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: first_id,
        text: "first paragraph ready".to_owned(),
    });

    let short_pause = machine.step(VoxEvent::VadSilencePause {
        session_id: first_id,
        silence_duration: Millis::new(500),
        at: Millis::new(1_500),
    });
    assert!(short_pause.is_empty());
    assert!(matches!(machine.state(), VoxSessionState::Capturing { .. }));

    let long_pause = machine.step(VoxEvent::VadSilencePause {
        session_id: first_id,
        silence_duration: Millis::new(650),
        at: Millis::new(1_700),
    });
    assert!(long_pause.contains(&SideEffect::SealUtteranceForFinalAsr {
        session_id: first_id
    }));
    assert!(matches!(
        machine.state(),
        VoxSessionState::Polishing {
            return_to_hands_free: true,
            ..
        }
    ));

    machine.step(VoxEvent::FinalTranscriptReady {
        session_id: first_id,
        transcript: RawTranscript::from_plain_text("first paragraph ready", true),
    });
    machine.step(VoxEvent::PolishCompleted {
        session_id: first_id,
        result: mock_polish_result("First paragraph ready."),
    });
    let reenter_effects = machine.step(VoxEvent::CommitSucceeded {
        session_id: first_id,
        at: Millis::new(1_740),
    });

    let second_id = match machine.state() {
        VoxSessionState::Capturing { id, mode, .. } => {
            assert_eq!(*mode, TriggerMode::HandsFreeLocked);
            assert!(*id > first_id);
            *id
        }
        other => panic!("expected immediate return to HandsFreeLocked, got {other:?}"),
    };
    assert!(reenter_effects.contains(&SideEffect::StartAudioCapture {
        session_id: second_id,
        pre_roll: Millis::PRE_ROLL_WINDOW,
    }));

    let mut swipe_machine = VoxSessionMachine::new();
    swipe_machine.swipe_up_lock(Millis::new(10), AppContextProfile::ChatMessaging, surr);
    assert!(matches!(
        swipe_machine.state(),
        VoxSessionState::Capturing {
            mode: TriggerMode::HandsFreeLocked,
            ..
        }
    ));
}

#[test]
fn universal_interruptibility_escape_and_trigger_resume_from_polishing_and_watch() {
    let mut machine = VoxSessionMachine::new();
    let surr = make_surrounding(true, false, None);

    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(0),
        context: AppContextProfile::ProseDocument,
        surrounding: surr.clone(),
    });
    let stale_id = machine.state().active_session_id().unwrap();
    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: stale_id,
        text: "partial thought".to_owned(),
    });
    machine.step(VoxEvent::TriggerUp {
        at: Millis::new(400),
    });
    assert!(matches!(machine.state(), VoxSessionState::Polishing { .. }));

    let resume_effects = machine.step(VoxEvent::TriggerDown {
        at: Millis::new(420),
        context: AppContextProfile::ProseDocument,
        surrounding: surr.clone(),
    });
    assert!(resume_effects.contains(&SideEffect::CancelInFlightWork {
        session_id: stale_id
    }));
    let resumed_id = match machine.state() {
        VoxSessionState::Capturing {
            id, partial_raw, ..
        } => {
            assert_ne!(*id, stale_id);
            assert_eq!(partial_raw, "partial thought");
            *id
        }
        other => panic!("expected resumed Capturing, got {other:?}"),
    };

    let stale_effects = machine.step(VoxEvent::PolishCompleted {
        session_id: stale_id,
        result: mock_polish_result("Stale text that must never commit!"),
    });
    assert!(stale_effects.is_empty());
    assert_eq!(machine.state().active_session_id(), Some(resumed_id));

    let t0 = Instant::now();
    let esc_effects = machine.step(VoxEvent::EscapePressed {
        at: Millis::new(450),
    });
    let esc_elapsed = t0.elapsed();
    assert!(
        esc_elapsed < Duration::from_millis(1),
        "EscapePressed must transition in < 1ms, took {esc_elapsed:?}"
    );
    assert_eq!(*machine.state(), VoxSessionState::Idle);
    assert!(esc_effects.contains(&SideEffect::ClearInlinePreedit));
    assert!(esc_effects.contains(&SideEffect::StopAudioCapture {
        session_id: resumed_id
    }));
    assert!(machine.next_session_id() > resumed_id);

    let dropped_after_esc = machine.step(VoxEvent::PartialTranscriptReady {
        session_id: resumed_id,
        text: "late packet".to_owned(),
    });
    assert!(dropped_after_esc.is_empty());
    assert_eq!(*machine.state(), VoxSessionState::Idle);
}

#[test]
fn mic_disconnected_mid_utterance_commits_captured_speech_and_surfaces_4s_notice() {
    let mut machine = VoxSessionMachine::new();
    let surr = make_surrounding(true, false, None);

    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(0),
        context: AppContextProfile::Email,
        surrounding: surr,
    });
    let sid = machine.state().active_session_id().unwrap();
    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: sid,
        text: "first eight seconds before airpods battery died".to_owned(),
    });

    let unplug_effects = machine.step(VoxEvent::MicDisconnected {
        at: Millis::new(8_000),
    });
    assert!(unplug_effects.contains(&SideEffect::StopAudioCapture { session_id: sid }));
    assert!(unplug_effects.contains(&SideEffect::SealUtteranceForFinalAsr { session_id: sid }));

    machine.step(VoxEvent::FinalTranscriptReady {
        session_id: sid,
        transcript: RawTranscript::from_plain_text("", true),
    });
    let commit_effects = machine.step(VoxEvent::PolishCompleted {
        session_id: sid,
        result: mock_polish_result("First eight seconds before AirPods battery died."),
    });
    assert!(commit_effects.contains(&SideEffect::CommitPolishedText {
        text: "First eight seconds before AirPods battery died.".to_owned(),
        replace_selection: false,
    }));

    machine.step(VoxEvent::CommitSucceeded {
        session_id: sid,
        at: Millis::new(8_030),
    });
    match machine.state() {
        VoxSessionState::Notice { kind, expires_at } => {
            assert_eq!(*kind, NoticeKind::MicDisconnectedCommittedPartial);
            assert_eq!(*expires_at, Millis::new(12_030));
        }
        other => panic!("expected 4s MicDisconnectedCommittedPartial Notice, got {other:?}"),
    }

    let hud = HudViewModel::project(machine.state(), Millis::new(9_000), None, false);
    assert!(hud.visible);
    assert!(hud.ghost_text.contains("Mic disconnected"));

    machine.step(VoxEvent::TimerExpired {
        at: Millis::new(12_030),
    });
    assert_eq!(*machine.state(), VoxSessionState::Idle);
}

#[test]
fn password_secure_field_shield_emits_lock_and_suppresses_history_and_lexicon() {
    let mut machine = VoxSessionMachine::new();
    let surr = make_surrounding(true, true, None);

    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(100),
        context: AppContextProfile::TerminalCli,
        surrounding: surr,
    });
    let sid = machine.state().active_session_id().unwrap();
    let hud = HudViewModel::project(machine.state(), Millis::new(150), None, true);
    assert!(hud.secure_lock);

    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: sid,
        text: "correct horse battery staple".to_owned(),
    });
    machine.step(VoxEvent::TriggerUp {
        at: Millis::new(600),
    });
    machine.step(VoxEvent::FinalTranscriptReady {
        session_id: sid,
        transcript: RawTranscript::from_plain_text("correct horse battery staple", true),
    });
    machine.step(VoxEvent::PolishCompleted {
        session_id: sid,
        result: mock_polish_result("correct horse battery staple"),
    });
    machine.step(VoxEvent::CommitSucceeded {
        session_id: sid,
        at: Millis::new(620),
    });

    match machine.state() {
        VoxSessionState::CommittedWatch { secure_bypass, .. } => assert!(*secure_bypass),
        other => panic!("expected CommittedWatch with secure_bypass, got {other:?}"),
    }

    let obs_effects = machine.step(VoxEvent::SurroundingTextObserved {
        at: Millis::new(1_500),
        edited_text: "correct-horse-battery-staple".to_owned(),
    });
    assert!(
        obs_effects.is_empty(),
        "password field must never emit RecordCommitObservation"
    );
}

#[test]
fn two_stage_undo_within_4s_and_15s_post_commit_lexicon_watch() {
    let mut machine = VoxSessionMachine::new();
    let surr = make_surrounding(true, false, None);

    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(0),
        context: AppContextProfile::ChatMessaging,
        surrounding: surr.clone(),
    });
    let sid = machine.state().active_session_id().unwrap();
    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: sid,
        text: "uh send vox flow tomorrow at 3 wait no 4pm".to_owned(),
    });
    machine.step(VoxEvent::TriggerUp {
        at: Millis::new(700),
    });
    machine.step(VoxEvent::FinalTranscriptReady {
        session_id: sid,
        transcript: RawTranscript::from_plain_text(
            "uh send vox flow tomorrow at 3 wait no 4pm",
            true,
        ),
    });
    machine.step(VoxEvent::PolishCompleted {
        session_id: sid,
        result: mock_polish_result("Send Vox Flow tomorrow at 4:00 PM"),
    });
    machine.step(VoxEvent::CommitSucceeded {
        session_id: sid,
        at: Millis::new(1_000),
    });

    let edit_effects = machine.step(VoxEvent::SurroundingTextObserved {
        at: Millis::new(3_200),
        edited_text: "Send VoxFlow tomorrow at 4:00 PM".to_owned(),
    });
    assert_eq!(
        edit_effects,
        vec![SideEffect::RecordCommitObservation {
            observation: CommitObservation {
                session_id: sid,
                committed_at: Millis::new(1_000),
                observed_at: Millis::new(3_200),
                committed_text: "Send Vox Flow tomorrow at 4:00 PM".to_owned(),
                edited_text: "Send VoxFlow tomorrow at 4:00 PM".to_owned(),
                locale: "en-US".to_owned(),
            }
        }]
    );

    let undo1 = machine.step(VoxEvent::UndoRequested {
        at: Millis::new(4_800),
    });
    assert_eq!(
        undo1,
        vec![SideEffect::ReplaceCommittedWithRaw {
            polished_text: "Send Vox Flow tomorrow at 4:00 PM".to_owned(),
            raw_text: "uh send vox flow tomorrow at 3 wait no 4pm".to_owned(),
        }]
    );
    assert!(matches!(
        machine.state(),
        VoxSessionState::CommittedWatch {
            undo_stage: UndoStage::RevertedToRaw,
            ..
        }
    ));

    let undo2 = machine.step(VoxEvent::UndoRequested {
        at: Millis::new(5_400),
    });
    assert_eq!(
        undo2,
        vec![SideEffect::ReplaceCommittedWithRaw {
            polished_text: "uh send vox flow tomorrow at 3 wait no 4pm".to_owned(),
            raw_text: String::new(),
        }]
    );
    assert_eq!(*machine.state(), VoxSessionState::Idle);

    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(6_000),
        context: AppContextProfile::ProseDocument,
        surrounding: surr,
    });
    let sid2 = machine.state().active_session_id().unwrap();
    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: sid2,
        text: "hello".to_owned(),
    });
    machine.step(VoxEvent::TriggerUp {
        at: Millis::new(6_500),
    });
    machine.step(VoxEvent::FinalTranscriptReady {
        session_id: sid2,
        transcript: RawTranscript::from_plain_text("hello", true),
    });
    machine.step(VoxEvent::PolishCompleted {
        session_id: sid2,
        result: mock_polish_result("Hello."),
    });
    machine.step(VoxEvent::CommitSucceeded {
        session_id: sid2,
        at: Millis::new(7_000),
    });

    let late_undo = machine.step(VoxEvent::UndoRequested {
        at: Millis::new(11_500),
    });
    assert!(late_undo.is_empty());

    machine.step(VoxEvent::TimerExpired {
        at: Millis::new(22_000),
    });
    assert_eq!(*machine.state(), VoxSessionState::Idle);
}

#[test]
fn hud_view_model_break_ui_monologue_graphemes_whisper_and_cough_guards() {
    let mut machine = VoxSessionMachine::new();
    let surr = make_surrounding(false, false, None);

    machine.step(VoxEvent::TriggerDown {
        at: Millis::new(0),
        context: AppContextProfile::CodeIde {
            language_hint: Some("rust".to_owned()),
        },
        surrounding: surr,
    });
    let sid = machine.state().active_session_id().unwrap();

    let mut monologue = String::new();
    for i in 1..=280 {
        monologue.push_str(&format!("token_{i}_双语测试 "));
    }
    monologue.push_str("kubernetes_cluster_autoscaler_max_node_provision_time_seconds tail_end");

    machine.step(VoxEvent::PartialTranscriptReady {
        session_id: sid,
        text: monologue,
    });
    machine.step(VoxEvent::AudioLevelUpdated {
        session_id: sid,
        rms_db: Decibels::WHISPER_THRESHOLD,
    });

    let hud = HudViewModel::project(machine.state(), Millis::new(69_000), None, false);
    assert_eq!(hud.geometry, HudCapsuleGeometry::GhostStream380x88);
    assert_eq!((hud.width_pt, hud.height_pt), (380, 88));
    assert!(hud.ghost_has_top_fade);
    assert!(hud.ghost_visual_lines <= 2);
    assert!(hud.ghost_text.ends_with("tail_end"));
    assert_eq!(hud.elapsed_tabular, "1:09");
    assert_eq!(format_tabular_elapsed(Millis::new(9_000)), "0:09");
    assert_eq!(format_tabular_elapsed(Millis::new(10_000)), "0:10");
    assert_eq!(format_tabular_elapsed(Millis::new(60_000)), "1:00");
    for bar in hud.bars {
        assert!(
            bar > 0.03 && bar <= 1.0,
            "whisper at -42 dBFS must visibly animate every bar: {bar}"
        );
    }

    machine.step(VoxEvent::AudioLevelUpdated {
        session_id: sid,
        rms_db: Decibels::ZERO_DBFS,
    });
    let cough_hud = HudViewModel::project(
        machine.state(),
        Millis::new(70_000),
        Some([1.8, -0.5, f32::NAN, 0.9, 1.0, 4.2, 0.0, 0.5, f32::INFINITY]),
        false,
    );
    for bar in cough_hud.bars {
        assert!((0.0..=1.0).contains(&bar));
    }

    let adversarial = "Đặng Thị Hồng Nhung o\u{031B}\u{0309} 说：请检查 🚀👩‍❤️‍👨👨‍👩‍👧‍👦🇺🇸🇨🇳 افتح ملف Cargo.toml الآن!";
    let clusters: Vec<&str> = grapheme_indices(adversarial).into_iter().map(|(_, s)| s).collect();
    assert!(clusters.contains(&"o\u{031B}\u{0309}"));
    assert!(clusters.contains(&"👩‍❤️‍👨"));
    assert!(clusters.contains(&"👨‍👩‍👧‍👦"));
    assert!(clusters.contains(&"🇺🇸"));
    assert!(clusters.contains(&"🇨🇳"));

    for max_b in 0..=adversarial.len() + 4 {
        let cut = truncate_utf8_grapheme_safe(adversarial, max_b);
        assert!(cut.len() <= max_b);
        let cut_clusters: Vec<&str> = grapheme_indices(cut).into_iter().map(|(_, s)| s).collect();
        assert_eq!(&clusters[..cut_clusters.len()], cut_clusters.as_slice());
    }

    let tail = tail_slice_ghost_preview(adversarial, 2, 24);
    assert!(tail.visual_lines <= 2);
    assert!(tail.text.ends_with("الآن!"));
}

struct MockVad;
impl VadEngine for MockVad {
    fn sample_rate(&self) -> SampleRateHz {
        SampleRateHz::PCM_16KHZ
    }
    fn frame_samples(&self) -> usize {
        512
    }
    fn reset(&mut self) {}
    fn process_frame(&mut self, pcm_f32: &[f32]) -> VoxResult<VadDecision> {
        let energy: f32 = pcm_f32.iter().map(|s| s * s).sum::<f32>() / (pcm_f32.len() as f32);
        let is_speech = energy > 1e-4;
        Ok(VadDecision {
            is_speech,
            speech_probability: if is_speech { 0.92 } else { 0.02 },
            utterance_ended: false,
        })
    }
}

struct MockAsr {
    samples_seen: usize,
}
impl SpeechEngine for MockAsr {
    fn set_hotwords(&mut self, _entries: &[LexiconEntry]) -> VoxResult<()> {
        Ok(())
    }
    fn reset_stream(&mut self) -> VoxResult<()> {
        self.samples_seen = 0;
        Ok(())
    }
    fn push_audio(
        &mut self,
        pcm_f32: &[f32],
        _sample_rate: SampleRateHz,
    ) -> VoxResult<Option<RawTranscript>> {
        self.samples_seen += pcm_f32.len();
        if self.samples_seen >= 4_800 {
            Ok(Some(RawTranscript::from_plain_text(
                "uh deploy voxflow now",
                false,
            )))
        } else {
            Ok(None)
        }
    }
    fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
        Ok(RawTranscript {
            text: format!("uh deploy voxflow ({}) samples", self.samples_seen),
            tokens: Vec::new(),
            detected_language: Some("en".to_owned()),
            audio_duration: Millis::new(600),
            decode_latency: Millis::new(14),
            is_final: true,
        })
    }
}

struct MockPolish;
impl PolishBackend for MockPolish {
    fn polish(&self, request: &PolishRequest) -> VoxResult<PolishResult> {
        let cleaned = request.raw.text.replace("uh ", "");
        Ok(mock_polish_result(&format!("Polished: {cleaned}")))
    }
}

#[derive(Default)]
struct SharedSinkState {
    preedit: String,
    committed: Vec<(String, bool)>,
    replacements: Vec<(String, String)>,
    hud_updates: usize,
    observations: Vec<CommitObservation>,
}

#[derive(Clone)]
struct MockHostSink(Arc<Mutex<SharedSinkState>>);

impl TextInjector for MockHostSink {
    fn update_preedit(&mut self, text: &str) -> VoxResult<()> {
        self.0.lock().unwrap().preedit = text.to_owned();
        Ok(())
    }
    fn clear_preedit(&mut self) -> VoxResult<()> {
        self.0.lock().unwrap().preedit.clear();
        Ok(())
    }
    fn commit_text(&mut self, text: &str, replace_selection: bool) -> VoxResult<InjectionOutcome> {
        self.0
            .lock()
            .unwrap()
            .committed
            .push((text.to_owned(), replace_selection));
        Ok(InjectionOutcome::CommittedNativeIme)
    }
}

impl OrchestratorObserver for MockHostSink {
    fn on_hud_update(&mut self, _snapshot: &HudViewModel) {
        self.0.lock().unwrap().hud_updates += 1;
    }
    fn on_replace_last_commit(&mut self, old_text: &str, new_text: &str) -> VoxResult<()> {
        self.0
            .lock()
            .unwrap()
            .replacements
            .push((old_text.to_owned(), new_text.to_owned()));
        Ok(())
    }
    fn on_clipboard_fallback(&mut self, _text: &str) -> VoxResult<()> {
        Ok(())
    }
    fn on_commit_observation(&mut self, observation: &CommitObservation) {
        self.0.lock().unwrap().observations.push(observation.clone());
    }
}

#[test]
fn orchestrator_preroll_300ms_and_full_pipeline_integration() {
    let sink_state = Arc::new(Mutex::new(SharedSinkState::default()));
    let sink = MockHostSink(Arc::clone(&sink_state));

    let mut orch = VoxOrchestrator::builder()
        .vad_engine(Box::new(MockVad))
        .speech_engine(Box::new(MockAsr { samples_seen: 0 }))
        .polish_backend(Box::new(MockPolish))
        .text_injector(Box::new(sink.clone()))
        .observer(Box::new(sink))
        .build();

    orch.set_lexicon(vec![LexiconEntry::simple("VoxFlow")])
        .unwrap();

    let preroll_speech = vec![0.12f32; 4_800];
    orch.feed_preroll_pcm(&preroll_speech, SampleRateHz::PCM_16KHZ);

    orch.trigger_down(
        Millis::new(1_000),
        AppContextProfile::ProseDocument,
        make_surrounding(true, false, None),
    )
    .unwrap();
    assert!(orch.is_mic_active());
    assert_eq!(sink_state.lock().unwrap().preedit, "uh deploy voxflow now");

    let live_speech = vec![0.15f32; 3_200];
    orch.push_audio(&live_speech, SampleRateHz::PCM_16KHZ, Millis::new(1_200))
        .unwrap();

    orch.trigger_up(Millis::new(1_450)).unwrap();
    assert!(!orch.is_mic_active());
    assert!(sink_state.lock().unwrap().preedit.is_empty());
    assert_eq!(orch.recent_history().len(), 1);
    assert_eq!(
        orch.recent_history()[0],
        "Polished: deploy voxflow (8000) samples"
    );

    orch.observe_surrounding_edit(
        Millis::new(2_500),
        "Polished: deploy VoxFlow (8000) samples".to_owned(),
    )
    .unwrap();
    assert_eq!(orch.observations().len(), 1);

    orch.undo(Millis::new(3_000)).unwrap();
    orch.undo(Millis::new(3_400)).unwrap();
    assert_eq!(*orch.state(), VoxSessionState::Idle);
    assert_eq!(sink_state.lock().unwrap().replacements.len(), 2);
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

fn run_deterministic_fuzz_seed(seed: u64, steps: usize) {
    let mut rng = XorShift64::new(seed);
    let mut machine = VoxSessionMachine::new();
    let mut shell = SimulatedHostShell::default();
    let mut now = Millis::new(1_000);

    for step_idx in 0..steps {
        let delta_ms = (rng.choose(900) as u64) + 5;
        now = now.saturating_add(Millis::new(delta_ms));

        let active_sid = machine
            .state()
            .active_session_id()
            .unwrap_or(SessionId::INITIAL);
        let candidate_sid = match rng.choose(4) {
            0 | 1 => active_sid,
            2 => SessionId::new(active_sid.as_u64().saturating_sub(1).max(1)),
            _ => active_sid.next().next(),
        };

        let inline_preedit = rng.next_bool();
        let is_secure = rng.choose(5) == 0;
        let selected = if rng.choose(6) == 0 {
            Some("selected target span")
        } else {
            None
        };
        let surr = make_surrounding(inline_preedit, is_secure, selected);
        let profile = match rng.choose(5) {
            0 => AppContextProfile::ProseDocument,
            1 => AppContextProfile::ChatMessaging,
            2 => AppContextProfile::TerminalCli,
            3 => AppContextProfile::Email,
            _ => AppContextProfile::CodeIde {
                language_hint: Some("rust".to_owned()),
            },
        };

        let event = match rng.choose(17) {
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
                silence_duration: Millis::new(if rng.next_bool() { 700 } else { 300 }),
                at: now,
            },
            9 => {
                let db = -65.0 + (rng.choose(65) as f32);
                VoxEvent::AudioLevelUpdated {
                    session_id: candidate_sid,
                    rms_db: Decibels::try_new(db).unwrap(),
                }
            }
            10 => VoxEvent::PartialTranscriptReady {
                session_id: candidate_sid,
                text: if rng.choose(5) == 0 {
                    String::new()
                } else {
                    format!("stream_{step_idx}_双语🚀")
                },
            },
            11 => VoxEvent::FinalTranscriptReady {
                session_id: candidate_sid,
                transcript: RawTranscript::from_plain_text(
                    if rng.choose(6) == 0 {
                        String::new()
                    } else {
                        format!("final_{step_idx}_raw")
                    },
                    true,
                ),
            },
            12 => VoxEvent::PolishCompleted {
                session_id: candidate_sid,
                result: mock_polish_result(if rng.choose(7) == 0 {
                    ""
                } else {
                    "Polished fuzz output."
                }),
            },
            13 => VoxEvent::CommitSucceeded {
                session_id: candidate_sid,
                at: now,
            },
            14 => VoxEvent::CommitRejectedFallbackCopied {
                session_id: candidate_sid,
                at: now,
            },
            15 => {
                if rng.next_bool() {
                    VoxEvent::UndoRequested { at: now }
                } else {
                    VoxEvent::SurroundingTextObserved {
                        at: now,
                        edited_text: format!("Edited fuzz output {step_idx}"),
                    }
                }
            }
            _ => {
                if rng.choose(3) == 0 {
                    VoxEvent::MicDisconnected { at: now }
                } else {
                    VoxEvent::TimerExpired { at: now }
                }
            }
        };

        let prev_state = machine.state().clone();
        let prev_was_secure = machine.active_is_secure_field();
        let prev_next_id = machine.next_session_id().as_u64();
        let use_native_ime = rng.choose(4) != 0;
        let concurrent_copy = if !use_native_ime && rng.next_bool() {
            Some("user-ctrl-c-during-paste")
        } else {
            None
        };

        let t0 = Instant::now();
        let effects = machine.step(event.clone());
        let elapsed = t0.elapsed();

        if let Err(violation) = shell.apply_and_verify(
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
            panic!(
                "formal invariant violated at seed={seed:#x} step={step_idx}: {violation:?}\nprev={prev_state:?}\nevent={event:?}\nnext={:?}\neffects={effects:?}",
                machine.state()
            );
        }
    }
}

#[test]
fn deterministic_2000_step_fuzz_proves_all_five_formal_invariants() {
    run_deterministic_fuzz_seed(0x564F_5846_4C4F_5701, 2_000);
    run_deterministic_fuzz_seed(0x2026_1226_CAFE_BEEF, 2_000);
    run_deterministic_fuzz_seed(0xA11C_E5E5_0000_0042, 2_000);
}

struct Windowed256msSileroMockVad;
impl VadEngine for Windowed256msSileroMockVad {
    fn sample_rate(&self) -> SampleRateHz {
        SampleRateHz::PCM_16KHZ
    }
    fn frame_samples(&self) -> usize {
        512
    }
    fn reset(&mut self) {}
    fn process_frame(&mut self, _pcm_f32: &[f32]) -> VoxResult<VadDecision> {
        Ok(VadDecision {
            is_speech: false,
            speech_probability: 0.05,
            utterance_ended: false,
        })
    }
}

#[test]
fn short_sub_256ms_ptt_speech_commits_while_quiet_fan_noise_cancels() {
    let sink_state = Arc::new(Mutex::new(SharedSinkState::default()));
    let sink = MockHostSink(Arc::clone(&sink_state));

    let mut orch = VoxOrchestrator::builder()
        .vad_engine(Box::new(Windowed256msSileroMockVad))
        .speech_engine(Box::new(MockAsr { samples_seen: 0 }))
        .polish_backend(Box::new(MockPolish))
        .text_injector(Box::new(sink.clone()))
        .observer(Box::new(sink))
        .build();

    orch.trigger_down(
        Millis::new(1_000),
        AppContextProfile::ProseDocument,
        make_surrounding(true, false, None),
    )
    .unwrap();
    let fan_noise = vec![0.002f32; 3_200];
    orch.push_audio(&fan_noise, SampleRateHz::PCM_16KHZ, Millis::new(1_150))
        .unwrap();
    orch.trigger_up(Millis::new(1_300)).unwrap();
    assert_eq!(orch.state(), &VoxSessionState::Idle);
    assert!(sink_state.lock().unwrap().committed.is_empty());

    orch.trigger_down(
        Millis::new(2_000),
        AppContextProfile::ProseDocument,
        make_surrounding(true, false, None),
    )
    .unwrap();
    let short_speech = vec![0.03f32; 3_200];
    orch.push_audio(&short_speech, SampleRateHz::PCM_16KHZ, Millis::new(2_180))
        .unwrap();
    orch.trigger_up(Millis::new(2_320)).unwrap();
    assert_eq!(sink_state.lock().unwrap().committed.len(), 1);
    assert_eq!(
        sink_state.lock().unwrap().committed[0].0,
        "Polished: deploy voxflow (3200) samples"
    );
}

#[test]
fn orchestrator_qwen_polish_mode_bypass_raw_short_circuits_polish_backend() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use voxflow_core::{PolishBackend, PolishRequest, QwenPolishMode};

    struct CountingPolish(Arc<AtomicUsize>);
    impl PolishBackend for CountingPolish {
        fn polish(&self, request: &PolishRequest) -> VoxResult<voxflow_core::PolishResult> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(mock_polish_result(&format!(
                "REFINED[{}]",
                request.raw.text.trim()
            )))
        }
    }

    let polish_calls = Arc::new(AtomicUsize::new(0));
    let sink_state = Arc::new(Mutex::new(SharedSinkState::default()));
    let sink = MockHostSink(Arc::clone(&sink_state));

    let mut orch = VoxOrchestrator::builder()
        .speech_engine(Box::new(MockAsr { samples_seen: 0 }))
        .polish_backend(Box::new(CountingPolish(Arc::clone(&polish_calls))))
        .text_injector(Box::new(sink.clone()))
        .observer(Box::new(sink))
        .build();

    assert_eq!(orch.qwen_polish_mode(), QwenPolishMode::Auto);

    let speech_pcm = vec![0.08f32; 3_200];
    orch.trigger_down(
        Millis::new(1_000),
        AppContextProfile::ProseDocument,
        make_surrounding(true, false, None),
    )
    .unwrap();
    orch.push_audio(&speech_pcm, SampleRateHz::PCM_16KHZ, Millis::new(1_100))
        .unwrap();
    orch.trigger_up(Millis::new(1_400)).unwrap();
    assert_eq!(polish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        sink_state.lock().unwrap().committed.last().unwrap().0,
        "REFINED[uh deploy voxflow (3200) samples]"
    );

    orch.set_qwen_polish_mode(QwenPolishMode::BypassRaw);
    assert_eq!(orch.qwen_polish_mode(), QwenPolishMode::BypassRaw);

    orch.trigger_down(
        Millis::new(2_000),
        AppContextProfile::ProseDocument,
        make_surrounding(true, false, None),
    )
    .unwrap();
    orch.push_audio(&speech_pcm, SampleRateHz::PCM_16KHZ, Millis::new(2_100))
        .unwrap();
    orch.trigger_up(Millis::new(2_400)).unwrap();
    assert_eq!(
        polish_calls.load(Ordering::SeqCst),
        1,
        "BypassRaw must bypass PolishBackend::polish completely"
    );
    assert_eq!(
        sink_state.lock().unwrap().committed.last().unwrap().0,
        "uh deploy voxflow (3200) samples"
    );
}
