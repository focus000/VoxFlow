#![forbid(unsafe_code)]

//! Canonical shared domain types, session statechart contracts, hardware profiles,
//! and pure boundary traits for VoxFlow.

pub mod bean;
pub mod debug;
pub mod error;
pub mod hardware;
pub mod primitives;
pub mod session;
pub mod speech_polish;
pub mod traits;

pub use bean::{
    BeanBindingCredentials, BeanCaptureMode, BeanMac, BeanPairingRecord, BeanPhaseTag,
    BeanTelemetry,
};
pub use debug::{
    AsrModelSelection, AudioCaptureSourceKind, BeanStreamDebugStats, PipelineOverrideConfig,
    QwenBackendSelection, QwenPolishMode,
};
pub use error::{VoxError, VoxResult};
pub use hardware::{
    AppleAneCaps, ComputeBackend, CpuArch, HardwareCapabilities, HardwareTier, PlatformOs,
    RuntimeProfile, SimdFeatures, VulkanDeviceType, VulkanGpuCaps,
};
pub use primitives::{Decibels, Millis, SampleRateHz, SessionId};
pub use session::{
    AppContextProfile, ChineseScriptVariant, NoticeKind, SideEffect, SurroundingContext,
    TriggerMode, UndoStage, VoxEvent, VoxSessionState,
};
pub use speech_polish::{
    CommitObservation, EvalCaseFixture, EvalLatencyBudget, EvalSuiteFixture, LexiconEntry,
    LexiconSource, PolishRequest, PolishResult, PolishTierUsed, RawTranscript, TokenSpan,
};
pub use traits::{
    ContextProvider, InjectionOutcome, PolishBackend, SpeechEngine, TextInjector, VadDecision,
    VadEngine,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_monotonic_and_serde_roundtrip() {
        let s1 = SessionId::INITIAL;
        let s2 = s1.next();
        assert_eq!(s1.as_u64(), 1);
        assert_eq!(s2.as_u64(), 2);
        assert!(s2 > s1);

        let json = serde_json::to_string(&s2).expect("serialize SessionId");
        assert_eq!(json, "2");
        let parsed: SessionId = serde_json::from_str(&json).expect("deserialize SessionId");
        assert_eq!(parsed, s2);
    }

    #[test]
    fn millis_saturating_arithmetic_and_constants() {
        let start = Millis::new(1_000);
        let up = Millis::new(1_180);
        assert!(up.elapsed_since(start) < Millis::PTT_HYSTERESIS);
        assert_eq!(Millis::ZERO.saturating_sub(Millis::new(50)), Millis::ZERO);
        assert_eq!(Millis::from_secs(4), Millis::UNDO_STAGE1_WINDOW);
    }

    #[test]
    fn sample_rate_rejects_zero_at_boundary_and_computes_frame_len() {
        assert!(SampleRateHz::try_new(0).is_err());
        assert!(serde_json::from_str::<SampleRateHz>("0").is_err());

        let sr = SampleRateHz::PCM_16KHZ;
        assert_eq!(sr.samples_for(Millis::new(32)), 512);
        assert_eq!(sr.samples_for(Millis::PRE_ROLL_WINDOW), 4_800);

        let roundtrip: SampleRateHz =
            serde_json::from_str(&serde_json::to_string(&sr).unwrap()).unwrap();
        assert_eq!(roundtrip, sr);
    }

    #[test]
    fn decibels_rejects_nan_and_maps_whisper_speech_visibly() {
        assert!(Decibels::try_new(f32::NAN).is_err());
        assert!(Decibels::try_new(f32::INFINITY).is_err());

        let silence = Decibels::from_rms(0.0);
        assert_eq!(silence, Decibels::SILENCE_FLOOR);
        assert_eq!(silence.normalized_meter_level(), 0.0);

        let whisper = Decibels::WHISPER_THRESHOLD;
        let level = whisper.normalized_meter_level();
        assert!(
            level > 0.20 && level < 0.35,
            "whisper at -42 dBFS must visibly move waveform bars, got {level}"
        );

        let full = Decibels::ZERO_DBFS.normalized_meter_level();
        assert!((full - 1.0).abs() < 1e-6);
    }

    #[test]
    fn lavapipe_software_vulkan_rejected_in_production() {
        assert!(VulkanDeviceType::Discrete.is_usable_accelerator(false));
        assert!(VulkanDeviceType::Integrated.is_usable_accelerator(false));
        assert!(!VulkanDeviceType::CpuSoftware.is_usable_accelerator(false));
        assert!(VulkanDeviceType::CpuSoftware.is_usable_accelerator(true));
        assert_eq!(
            VulkanDeviceType::from_ncnn_type(3),
            VulkanDeviceType::CpuSoftware
        );
    }

    #[test]
    fn idle_state_satisfies_zero_orphan_preedit_invariant() {
        let idle = VoxSessionState::Idle;
        assert!(!idle.has_active_preedit());
        assert_eq!(idle.active_session_id(), None);

        let capturing = VoxSessionState::Capturing {
            id: SessionId::INITIAL,
            mode: TriggerMode::PushToTalk,
            started_at: Millis::new(10),
            speech_detected: true,
            context: AppContextProfile::ChatMessaging,
            surrounding: SurroundingContext::default(),
            rms_db: Decibels::WHISPER_THRESHOLD,
            partial_raw: "sending deck".to_owned(),
        };
        assert!(capturing.has_active_preedit());
        assert_eq!(capturing.active_session_id(), Some(SessionId::INITIAL));
    }

    #[test]
    fn vf_eval_25_fixture_deserializes_all_25_cases() {
        let raw_json = include_str!("../../../eval/vf_eval_25.json");
        let suite: EvalSuiteFixture =
            serde_json::from_str(raw_json).expect("eval/vf_eval_25.json must parse cleanly");
        assert_eq!(suite.case_count, 25);
        assert_eq!(suite.cases.len(), 25);
        assert_eq!(suite.latency_budget_ms.post_asr_refinement_p95, 80);

        for (idx, case) in suite.cases.iter().enumerate() {
            let expected_id = format!("VF-EVAL-{:02}", idx + 1);
            assert_eq!(case.id, expected_id);
            assert!(!case.raw_transcript.is_empty(), "{} empty raw_transcript", case.id);
            assert!(!case.expected_exact.is_empty(), "{} empty expected_exact", case.id);
        }
    }

    #[test]
    fn lexicon_entry_deserializes_minimal_ffi_payload_with_defaults() {
        let json = r#"[
            {"canonical":"VoxFlow","aliases":["vox flow"],"boost_score":3.0,"observation_count":2},
            {"canonical":"CoreML"}
        ]"#;
        let entries: Vec<LexiconEntry> =
            serde_json::from_str(json).expect("minimal FFI LexiconEntry JSON must parse");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].canonical, "VoxFlow");
        assert_eq!(entries[0].aliases, vec!["vox flow".to_owned()]);
        assert!(entries[0].phonetic_keys.is_empty());
        assert_eq!(entries[0].pinyin_key, None);
        assert!((entries[0].boost_score - 3.0).abs() < 1e-6);
        assert_eq!(entries[0].observation_count, 2);
        assert_eq!(entries[0].source, LexiconSource::ManualUser);

        assert_eq!(entries[1].canonical, "CoreML");
        assert!(entries[1].aliases.is_empty());
        assert!((entries[1].boost_score - 2.0).abs() < 1e-6);
        assert_eq!(entries[1].observation_count, 1);
        assert_eq!(entries[1].source, LexiconSource::ManualUser);
    }
}
