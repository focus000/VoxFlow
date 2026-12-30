use voxflow_asr::{AsrModelSelection, NcnnSpeechEngine, PcmWav, SpeechEngine};
use voxflow_hw::{auto_profile, ComputeBackend, HardwareTier, ModelBundlePaths};

#[test]
fn runtime_asr_model_selection_switches_between_auto_sensevoice_and_zipformer() {
    let (_, mut profile) = auto_profile().expect("auto_profile");
    if profile.backend == ComputeBackend::CoreMlAne {
        profile.tier = HardwareTier::CHighSimdCpu;
        profile.backend = ComputeBackend::NcnnCpuSimd;
    }
    profile.streaming_model_id = "streaming-zipformer-small".to_owned();
    profile.final_model_id = "sense-voice-int8".to_owned();

    let bundles = ModelBundlePaths::auto_discover(&profile).expect("discover models");
    let en_wav =
        PcmWav::read_from_path(&bundles.models_root.join("sense-voice-int8/test_wavs/en.wav"))
            .expect("read en.wav");

    let mut engine =
        NcnnSpeechEngine::from_bundle(profile.clone(), &bundles).expect("load dual-path engine");
    assert_eq!(engine.model_selection(), AsrModelSelection::Auto);

    engine
        .set_model_selection(AsrModelSelection::NcnnZipformerBilingual)
        .expect("switch to NcnnZipformerBilingual");
    assert_eq!(
        engine.model_selection(),
        AsrModelSelection::NcnnZipformerBilingual
    );
    for chunk in en_wav.samples.chunks(1_600) {
        let _ = engine.push_audio(chunk, en_wav.sample_rate).unwrap();
    }
    let zf_tx = engine.finish_utterance().expect("finish via Zipformer");
    let zf_low = zf_tx.text.to_lowercase();
    assert!(
        zf_low.contains("chief") && zf_low.contains("boy") && zf_low.contains("pieces"),
        "expected English Zipformer transcript, got '{}'",
        zf_tx.text
    );
    assert_eq!(
        zf_tx.detected_language, None,
        "StreamingZipformer final decode must bypass SenseVoice language tagger"
    );

    engine
        .set_model_selection(AsrModelSelection::NcnnSenseVoiceInt8)
        .expect("switch to NcnnSenseVoiceInt8");
    assert_eq!(
        engine.model_selection(),
        AsrModelSelection::NcnnSenseVoiceInt8
    );
    for chunk in en_wav.samples.chunks(1_600) {
        let _ = engine.push_audio(chunk, en_wav.sample_rate).unwrap();
    }
    let sv_tx = engine.finish_utterance().expect("finish via SenseVoice");
    assert_eq!(sv_tx.detected_language.as_deref(), Some("en"));
    assert!(sv_tx.text.to_lowercase().contains("chief") && sv_tx.text.to_lowercase().contains("gold"));
    assert_ne!(zf_tx.text, sv_tx.text);

    let mut lazy_zf =
        NcnnSpeechEngine::sense_voice_only(profile.clone(), &bundles).expect("sense_voice_only");
    assert_eq!(
        lazy_zf.model_selection(),
        AsrModelSelection::NcnnSenseVoiceInt8
    );
    lazy_zf
        .set_model_selection(AsrModelSelection::NcnnZipformerBilingual)
        .expect("lazy-load Zipformer from bundle_paths");
    let mut saw_partial = false;
    for chunk in en_wav.samples.chunks(1_600) {
        if lazy_zf
            .push_audio(chunk, en_wav.sample_rate)
            .unwrap()
            .is_some()
        {
            saw_partial = true;
        }
    }
    let lazy_zf_final = lazy_zf.finish_utterance().unwrap();
    assert!(saw_partial);
    assert_eq!(lazy_zf_final.detected_language, None);
    assert!(!lazy_zf_final.text.is_empty());

    let mut lazy_sv =
        NcnnSpeechEngine::zipformer_only(profile, &bundles).expect("zipformer_only");
    assert_eq!(
        lazy_sv.model_selection(),
        AsrModelSelection::NcnnZipformerBilingual
    );
    lazy_sv
        .set_model_selection(AsrModelSelection::NcnnSenseVoiceInt8)
        .expect("lazy-load SenseVoice from bundle_paths");
    lazy_sv
        .push_audio(&en_wav.samples, en_wav.sample_rate)
        .unwrap();
    let lazy_sv_final = lazy_sv.finish_utterance().unwrap();
    assert_eq!(lazy_sv_final.detected_language.as_deref(), Some("en"));

    if bundles.has_qwen3_asr_0_6b() {
        engine
            .set_model_selection(AsrModelSelection::NcnnQwen3Asr0_6bInt8)
            .expect("switch to NcnnQwen3Asr0_6bInt8");
        assert_eq!(
            engine.model_selection(),
            AsrModelSelection::NcnnQwen3Asr0_6bInt8
        );

        let silence_2s = vec![0.0_f32; 16_000 * 2];
        for frame in silence_2s.chunks(1_600) {
            assert!(
                engine
                    .push_audio(frame, voxflow_types::SampleRateHz::PCM_16KHZ)
                    .unwrap()
                    .is_none()
            );
        }
        let silent_qwen = engine.finish_utterance().expect("finish silence on Qwen3-ASR");
        assert!(silent_qwen.text.is_empty());

        let mut saw_qwen_partial = false;
        for chunk in en_wav.samples.chunks(1_600) {
            if engine.push_audio(chunk, en_wav.sample_rate).unwrap().is_some() {
                saw_qwen_partial = true;
            }
        }
        let qwen_en = engine
            .finish_utterance()
            .expect("finish en.wav via Qwen3-ASR-0.6B-INT8");
        println!(
            "[Qwen3-ASR-0.6B-INT8 EN] saw_partial={saw_qwen_partial} lang={:?} latency={} text='{}'",
            qwen_en.detected_language, qwen_en.decode_latency, qwen_en.text
        );
        assert!(
            saw_qwen_partial,
            "StreamingZipformer must continue providing live ghost-text partials when Qwen3-ASR is selected"
        );
        assert_eq!(qwen_en.detected_language.as_deref(), Some("en"));
        let qwen_en_low = qwen_en.text.to_lowercase();
        assert!(
            qwen_en_low.contains("chief") && qwen_en_low.contains("gold"),
            "expected accurate English Qwen3-ASR transcript, got '{}'",
            qwen_en.text
        );

        let zh_wav =
            PcmWav::read_from_path(&bundles.models_root.join("sense-voice-int8/test_wavs/zh.wav"))
                .expect("read zh.wav");
        engine
            .push_audio(&zh_wav.samples, zh_wav.sample_rate)
            .expect("push zh.wav");
        let qwen_zh = engine
            .finish_utterance()
            .expect("finish zh.wav via Qwen3-ASR-0.6B-INT8");
        println!(
            "[Qwen3-ASR-0.6B-INT8 ZH] lang={:?} latency={} text='{}'",
            qwen_zh.detected_language, qwen_zh.decode_latency, qwen_zh.text
        );
        assert!(
            matches!(qwen_zh.detected_language.as_deref(), Some("zh" | "yue")),
            "expected Chinese detected_language from Qwen3-ASR, got {:?}",
            qwen_zh.detected_language
        );
        assert!(!qwen_zh.text.is_empty());

        let mut qwen_only_paths = bundles.clone();
        qwen_only_paths.sense_voice_bin =
            bundles.models_root.join("nonexistent-sv/model.ncnn.bin");
        qwen_only_paths.zipformer_encoder_bin =
            bundles.models_root.join("nonexistent-zf/encoder.ncnn.bin");
        let mut qwen_only_engine =
            NcnnSpeechEngine::from_bundle(engine.runtime_profile().clone(), &qwen_only_paths)
                .expect("from_bundle must succeed when only Qwen3-ASR bundle exists");
        qwen_only_engine
            .push_audio(&en_wav.samples, en_wav.sample_rate)
            .unwrap();
        let qwen_only_tx = qwen_only_engine.finish_utterance().unwrap();
        assert!(qwen_only_tx.text.to_lowercase().contains("chief"));

        let mut zero_asr_paths = qwen_only_paths;
        zero_asr_paths.models_root = bundles.models_root.join("nonexistent-empty-root");
        assert!(
            NcnnSpeechEngine::from_bundle(engine.runtime_profile().clone(), &zero_asr_paths)
                .is_err(),
            "from_bundle must fail when zero ASR bundles exist"
        );
    }
}
