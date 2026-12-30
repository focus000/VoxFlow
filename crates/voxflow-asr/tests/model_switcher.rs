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
}
