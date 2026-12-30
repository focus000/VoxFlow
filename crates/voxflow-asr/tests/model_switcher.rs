use voxflow_asr::{AsrModelSelection, NcnnSpeechEngine, PcmWav, SpeechEngine};
use voxflow_hw::{auto_profile, ComputeBackend, HardwareTier, ModelBundlePaths};
use voxflow_types::{LexiconEntry, SampleRateHz};

#[test]
fn runtime_asr_model_selection_switches_across_pareto_non_streaming_models() {
    let (_, mut profile) = auto_profile().expect("auto_profile");
    if profile.backend == ComputeBackend::CoreMlAne {
        profile.tier = HardwareTier::CHighSimdCpu;
        profile.backend = ComputeBackend::NcnnCpuSimd;
    }
    profile.streaming_model_id = String::new();
    profile.final_model_id = "sense-voice-int8".to_owned();

    let ws_models = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
    let bundles = if ws_models.join("silero-vad/silero.ncnn.param").is_file() {
        ModelBundlePaths::resolve(&ws_models, &profile)
    } else {
        ModelBundlePaths::auto_discover(&profile).expect("discover models")
    };
    let en_wav =
        PcmWav::read_from_path(&bundles.models_root.join("sense-voice-int8/test_wavs/en.wav"))
            .expect("read en.wav");
    let zh_wav =
        PcmWav::read_from_path(&bundles.models_root.join("sense-voice-int8/test_wavs/zh.wav"))
            .expect("read zh.wav");

    let mut engine =
        NcnnSpeechEngine::from_bundle(profile.clone(), &bundles).expect("load non-streaming engine");
    assert_eq!(engine.model_selection(), AsrModelSelection::Auto);

    for chunk in en_wav.samples.chunks(1_600) {
        assert!(engine.push_audio(chunk, en_wav.sample_rate).unwrap().is_none());
    }
    let sv_tx = engine.finish_utterance().expect("finish via Auto SenseVoice");
    assert_eq!(sv_tx.detected_language.as_deref(), Some("en"));
    assert!(sv_tx.text.to_lowercase().contains("chief") && sv_tx.text.to_lowercase().contains("gold"));

    if bundles.has_streaming_zipformer() {
        engine
            .set_model_selection(AsrModelSelection::NcnnZipformerBilingual)
            .expect("switch to optional NcnnZipformerBilingual");
        assert_eq!(
            engine.model_selection(),
            AsrModelSelection::NcnnZipformerBilingual
        );
        let mut saw_partial = false;
        for chunk in en_wav.samples.chunks(1_600) {
            if engine.push_audio(chunk, en_wav.sample_rate).unwrap().is_some() {
                saw_partial = true;
            }
        }
        let zf_tx = engine.finish_utterance().expect("finish via Zipformer");
        assert!(saw_partial);
        assert_eq!(zf_tx.detected_language, None);
        assert_ne!(zf_tx.text, sv_tx.text);

        engine
            .set_model_selection(AsrModelSelection::NcnnSenseVoiceInt8)
            .expect("switch back to NcnnSenseVoiceInt8");
        for chunk in en_wav.samples.chunks(1_600) {
            assert!(
                engine
                    .push_audio(chunk, en_wav.sample_rate)
                    .unwrap()
                    .is_none(),
                "switching back to non-streaming SenseVoice must stop streaming partials"
            );
        }
        let sv_back = engine.finish_utterance().unwrap();
        assert_eq!(sv_back.text, sv_tx.text);
    }

    if bundles.has_qwen3_asr_0_6b() {
        engine
            .set_model_selection(AsrModelSelection::NcnnQwen3Asr0_6bInt8)
            .expect("switch to NcnnQwen3Asr0_6bInt8");
        engine
            .set_hotwords(&[
                LexiconEntry::simple("VoxFlow"),
                LexiconEntry::simple("CoreML"),
            ])
            .expect("set hotwords on Qwen3-ASR-0.6B");

        let silence_2s = vec![0.0_f32; 16_000 * 2];
        for frame in silence_2s.chunks(1_600) {
            assert!(engine.push_audio(frame, SampleRateHz::PCM_16KHZ).unwrap().is_none());
        }
        let silent_qwen = engine.finish_utterance().expect("finish silence on Qwen3-ASR");
        assert!(silent_qwen.text.is_empty());

        for chunk in en_wav.samples.chunks(1_600) {
            assert!(engine.push_audio(chunk, en_wav.sample_rate).unwrap().is_none());
        }
        let qwen_en = engine
            .finish_utterance()
            .expect("finish en.wav via Qwen3-ASR-0.6B-INT8");
        println!(
            "[Qwen3-ASR-0.6B-INT8 EN] lang={:?} latency={} text='{}'",
            qwen_en.detected_language, qwen_en.decode_latency, qwen_en.text
        );
        assert_eq!(qwen_en.detected_language.as_deref(), Some("en"));
        let qwen_en_low = qwen_en.text.to_lowercase();
        assert!(qwen_en_low.contains("chief") && qwen_en_low.contains("gold"));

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
        assert!(matches!(qwen_zh.detected_language.as_deref(), Some("zh" | "yue")));
        assert!(!qwen_zh.text.is_empty());
    }

    if bundles.has_qwen3_asr_1_7b() {
        engine
            .set_model_selection(AsrModelSelection::NcnnQwen3Asr1_7bInt8)
            .expect("switch to NcnnQwen3Asr1_7bInt8");
        engine
            .set_hotwords(&[
                LexiconEntry::simple("chieftain"),
                LexiconEntry::simple("VoxFlow"),
            ])
            .expect("set hotwords on Qwen3-ASR-1.7B");

        engine
            .push_audio(&en_wav.samples, en_wav.sample_rate)
            .expect("push en.wav to 1.7B");
        let qwen17_en = engine
            .finish_utterance()
            .expect("finish en.wav via Qwen3-ASR-1.7B-INT8");
        println!(
            "[Qwen3-ASR-1.7B-INT8 EN] lang={:?} latency={} text='{}'",
            qwen17_en.detected_language, qwen17_en.decode_latency, qwen17_en.text
        );
        assert_eq!(qwen17_en.detected_language.as_deref(), Some("en"));
        assert!(
            qwen17_en.text.to_lowercase().contains("chieftain")
                && qwen17_en.text.to_lowercase().contains("gold"),
            "Qwen3-ASR-1.7B-INT8 must resolve 'chieftain' accurately, got '{}'",
            qwen17_en.text
        );

        engine.set_language_id(voxflow_ncnn_sys::VF_LANG_ZH);
        engine
            .push_audio(&zh_wav.samples, zh_wav.sample_rate)
            .expect("push zh.wav to 1.7B");
        let qwen17_zh = engine
            .finish_utterance()
            .expect("finish zh.wav via Qwen3-ASR-1.7B-INT8");
        println!(
            "[Qwen3-ASR-1.7B-INT8 ZH] lang={:?} latency={} text='{}'",
            qwen17_zh.detected_language, qwen17_zh.decode_latency, qwen17_zh.text
        );
        assert_eq!(qwen17_zh.detected_language.as_deref(), Some("zh"));
        assert!(
            qwen17_zh.text.contains("开放时间") || qwen17_zh.text.contains("開放時間"),
            "unexpected Qwen3-ASR-1.7B-INT8 ZH transcript: '{}'",
            qwen17_zh.text
        );
        engine.set_language_id(voxflow_ncnn_sys::VF_LANG_AUTO);
    }

    if bundles.has_qwen3_asr_1_7b() || bundles.has_qwen3_asr_0_6b() {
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
