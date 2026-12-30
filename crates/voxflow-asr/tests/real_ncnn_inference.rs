use std::time::Instant;

use voxflow_asr::{
    NcnnSileroVad, NcnnSpeechEngine, PcmWav, SpeechEngine, VadEngine,
};
use voxflow_hw::{
    auto_profile, ComputeBackend, HardwareCapabilities, HardwareCapabilitiesExt, HardwareTier,
    ModelBundlePaths, RuntimeProfile, RuntimeProfileExt,
};
use voxflow_types::{LexiconEntry, SampleRateHz};

fn median_us(samples: &mut [u128]) -> f64 {
    samples.sort_unstable();
    let mid = samples.len() / 2;
    (samples[mid] as f64) / 1_000.0
}

fn resolve_workspace_or_host_bundles(profile: &RuntimeProfile) -> ModelBundlePaths {
    let ws_models = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
    if ws_models.join("silero-vad/silero.ncnn.param").is_file() {
        ModelBundlePaths::resolve(&ws_models, profile)
    } else {
        ModelBundlePaths::auto_discover(profile).expect("discover models")
    }
}

#[test]
fn silero_vad_distinguishes_silence_from_real_human_speech() {
    let (_, profile) = auto_profile().expect("auto_profile");
    let bundles = resolve_workspace_or_host_bundles(&profile);
    let mut vad = NcnnSileroVad::from_bundle(&profile, &bundles).expect("load Silero VAD");

    let silence_frame = [0.0_f32; 512];
    for _ in 0..5 {
        let dec = vad.process_frame(&silence_frame).expect("vad on silence");
        assert!(
            dec.speech_probability < 0.10,
            "silence probability must be < 0.10, got {}",
            dec.speech_probability
        );
        assert!(!dec.is_speech);
    }

    let en_wav = PcmWav::read_from_path(&bundles.models_root.join("sense-voice-int8/test_wavs/en.wav"))
        .expect("read en.wav");
    assert_eq!(en_wav.sample_rate, SampleRateHz::PCM_16KHZ);

    vad.reset();
    let mut max_speech_prob = 0.0_f32;
    let mut speech_frame_hits = 0usize;
    let mut saw_utterance_end = false;
    for chunk in en_wav.samples.chunks_exact(512) {
        let dec = vad.process_frame(chunk).expect("vad on en.wav frame");
        if dec.speech_probability > max_speech_prob {
            max_speech_prob = dec.speech_probability;
        }
        if dec.is_speech {
            speech_frame_hits += 1;
        }
        if dec.utterance_ended {
            saw_utterance_end = true;
        }
    }

    for _ in 0..20 {
        let dec = vad.process_frame(&silence_frame).expect("trailing silence");
        if dec.utterance_ended {
            saw_utterance_end = true;
            break;
        }
    }

    println!(
        "[VAD] silence_prob < 0.10 | en.wav max_speech_prob={max_speech_prob:.4}, speech_frames={speech_frame_hits}, utterance_ended={saw_utterance_end}"
    );
    assert!(
        max_speech_prob > 0.70,
        "real speech peak probability must exceed 0.70, got {max_speech_prob}"
    );
    assert!(speech_frame_hits >= 10);
    assert!(saw_utterance_end);
}

#[test]
fn non_streaming_sensevoice_and_vad_piece_chunker_transcribe_real_wavs_under_80ms() {
    let (caps, mut profile) = auto_profile().expect("auto_profile");
    if profile.backend == ComputeBackend::CoreMlAne {
        profile.tier = HardwareTier::CHighSimdCpu;
        profile.backend = ComputeBackend::NcnnCpuSimd;
    }
    profile.streaming_model_id = String::new();
    profile.final_model_id = "sense-voice-int8".to_owned();
    assert!(matches!(
        profile.backend,
        ComputeBackend::NcnnCpuSimd
            | ComputeBackend::NcnnHybridVulkanCpu { .. }
            | ComputeBackend::NcnnVulkan { .. }
    ));

    let bundles = resolve_workspace_or_host_bundles(&profile);
    let mut engine =
        NcnnSpeechEngine::from_bundle(profile.clone(), &bundles).expect("load non-streaming engine");

    let silence_3s = vec![0.0_f32; 16_000 * 3];
    for frame in silence_3s.chunks(1_280) {
        let partial = engine
            .push_audio(frame, SampleRateHz::PCM_16KHZ)
            .expect("push silence");
        assert!(partial.is_none(), "speechFree must suppress ghost text on silence");
    }
    let silent_final = engine.finish_utterance().expect("finish silence");
    assert!(
        silent_final.text.is_empty(),
        "speechFree guard must return empty transcript on silence, got '{}'",
        silent_final.text
    );

    let en_wav =
        PcmWav::read_from_path(&bundles.models_root.join("sense-voice-int8/test_wavs/en.wav"))
            .expect("read en.wav");
    let zh_wav =
        PcmWav::read_from_path(&bundles.models_root.join("sense-voice-int8/test_wavs/zh.wav"))
            .expect("read zh.wav");
    let yue11_path = bundles.models_root.join("sense-voice-int8/test_wavs/yue-11.wav");
    let short_speech_wav = if yue11_path.is_file() {
        PcmWav::read_from_path(&yue11_path).expect("read yue-11.wav")
    } else {
        let take = zh_wav.samples.len().min(43_040);
        PcmWav {
            sample_rate: zh_wav.sample_rate,
            samples: zh_wav.samples[..take].to_vec(),
        }
    };

    let mut en_partials = Vec::new();
    for chunk in en_wav.samples.chunks(1_280) {
        if let Some(p) = engine
            .push_audio(chunk, en_wav.sample_rate)
            .expect("push en chunk")
        {
            en_partials.push(p.text);
        }
    }
    assert!(
        en_partials.is_empty(),
        "pure non-streaming Auto mode must emit zero partial preedits during capture"
    );
    let en_final = engine.finish_utterance().expect("finish en.wav");
    println!(
        "[EN Non-Streaming] final='{}' lang={:?} tokens={} dur={} decode={}",
        en_final.text,
        en_final.detected_language,
        en_final.tokens.len(),
        en_final.audio_duration,
        en_final.decode_latency
    );
    let en_lower = en_final.text.to_lowercase();
    assert!(
        en_lower.contains("chief")
            && en_lower.contains("boy")
            && en_lower.contains("pieces")
            && en_lower.contains("gold"),
        "unexpected English SenseVoice transcript: '{}'",
        en_final.text
    );
    assert_eq!(
        en_final.detected_language.as_deref(),
        Some("en"),
        "expected English detected_language tag from SenseVoice, got {:?}",
        en_final.detected_language
    );
    assert!(!en_final.tokens.is_empty());

    let find_speech_5s = |samples: &[f32]| -> (usize, Vec<f32>) {
        let mut vad = NcnnSileroVad::from_bundle(&profile, &bundles).expect("vad for window scan");
        let mut run = 0usize;
        for (frame_idx, frame) in samples.chunks_exact(512).enumerate() {
            let dec = vad.process_frame(frame).unwrap();
            if dec.speech_probability > 0.85 {
                run += 1;
                if run >= 20 {
                    let start_sample = frame_idx.saturating_sub(22) * 512;
                    let end_sample = (start_sample + 16_000 * 5).min(samples.len());
                    return (start_sample / 16_000, samples[start_sample..end_sample].to_vec());
                }
            } else {
                run = 0;
            }
        }
        (0, samples[..samples.len().min(16_000 * 5)].to_vec())
    };

    let obama_wav =
        PcmWav::read_from_path(&bundles.models_root.join("test-wavs/Obama.wav"))
            .expect("read Obama.wav");
    let (obama_sec, obama_clip) = find_speech_5s(&obama_wav.samples);
    engine.set_language_id(voxflow_ncnn_sys::VF_LANG_EN);
    engine.push_audio(&obama_clip, obama_wav.sample_rate).expect("push Obama 5s speech clip");
    let obama_tx = engine.finish_utterance().expect("finish Obama 5s speech clip");
    println!(
        "[Obama @{}s..{}s] final='{}' lang={:?} decode={}",
        obama_sec,
        obama_sec + 5,
        obama_tx.text,
        obama_tx.detected_language,
        obama_tx.decode_latency
    );

    let lei_jun_wav =
        PcmWav::read_from_path(&bundles.models_root.join("test-wavs/lei-jun-test.wav"))
            .expect("read lei-jun-test.wav");
    let (lei_sec, lei_clip) = find_speech_5s(&lei_jun_wav.samples);
    engine.set_language_id(voxflow_ncnn_sys::VF_LANG_AUTO);
    engine.push_audio(&lei_clip, lei_jun_wav.sample_rate).expect("push lei-jun 5s speech clip");
    let lei_tx = engine.finish_utterance().expect("finish lei-jun 5s speech clip");
    println!(
        "[LeiJun @{}s..{}s] final='{}' lang={:?} decode={}",
        lei_sec,
        lei_sec + 5,
        lei_tx.text,
        lei_tx.detected_language,
        lei_tx.decode_latency
    );
    assert!(!obama_tx.text.is_empty(), "Obama speech window transcript must be non-empty");
    assert!(!lei_tx.text.is_empty(), "Lei Jun speech window transcript must be non-empty");

    let obama_35s_start = (obama_sec * 16_000).min(obama_wav.samples.len());
    let obama_35s_end = (obama_35s_start + 16_000 * 35).min(obama_wav.samples.len());
    if obama_35s_end > obama_35s_start + 480_000 {
        let mut long_sv =
            NcnnSpeechEngine::sense_voice_only(profile.clone(), &bundles).expect("load long sv");
        long_sv.set_language_id(voxflow_ncnn_sys::VF_LANG_EN);
        for chunk in obama_wav.samples[obama_35s_start..obama_35s_end].chunks(4_000) {
            let partial = long_sv
                .push_audio(chunk, obama_wav.sample_rate)
                .expect("push 35s Obama speech window");
            assert!(partial.is_none());
        }
        let background_pieces = long_sv.finalized_piece_count();
        let long_tx = long_sv.finish_utterance().expect("decode 35s multi-chunk Obama speech");
        println!(
            "[Obama 35s VAD-piece-chunked] background_pieces={background_pieces} tail_decode={} text='{}'",
            long_tx.decode_latency, long_tx.text
        );
        assert!(
            background_pieces >= 1,
            "expected >= 1 background VAD-chunked piece during 35s speech, got {background_pieces}"
        );
        assert!(
            long_tx.text.split_whitespace().count() >= 25,
            "expected multi-chunk >30s SenseVoice transcript with >=25 words, got '{}'",
            long_tx.text
        );
    }

    engine
        .set_hotwords(&[
            LexiconEntry::simple("开放"),
            LexiconEntry::simple("VoxFlow"),
        ])
        .expect("set hotwords");

    for chunk in zh_wav.samples.chunks(1_280) {
        let partial = engine
            .push_audio(chunk, zh_wav.sample_rate)
            .expect("push zh chunk");
        assert!(partial.is_none());
    }
    let zh_final = engine.finish_utterance().expect("finish zh.wav");
    println!(
        "[ZH Non-Streaming] final='{}' lang={:?} tokens={} dur={} decode={}",
        zh_final.text,
        zh_final.detected_language,
        zh_final.tokens.len(),
        zh_final.audio_duration,
        zh_final.decode_latency
    );
    assert!(!zh_final.text.is_empty());
    assert!(
        matches!(zh_final.detected_language.as_deref(), Some("zh" | "yue")),
        "expected Chinese language tag on zh.wav, got {:?}",
        zh_final.detected_language
    );

    if bundles.has_streaming_zipformer() {
        let mut zf_only =
            NcnnSpeechEngine::zipformer_only(profile.clone(), &bundles).expect("load zipformer_only");
        for chunk in zh_wav.samples.chunks(2_560) {
            let _ = zf_only.push_audio(chunk, zh_wav.sample_rate).unwrap();
        }
        let zf_final = zf_only.finish_utterance().expect("zipformer final");
        println!("[Zipformer-Legacy-Bench] zh.wav -> '{}'", zf_final.text);
        assert!(!zf_final.text.is_empty());
    }

    let mut sv_only =
        NcnnSpeechEngine::sense_voice_only(profile.clone(), &bundles).expect("load sense_voice_only");

    sv_only
        .push_audio(&short_speech_wav.samples, short_speech_wav.sample_rate)
        .unwrap();
    let warm_short = sv_only.finish_utterance().unwrap();
    assert!(!warm_short.text.is_empty());

    let trials = 7usize;
    let mut short_lat_us = Vec::with_capacity(trials);
    let mut zh_lat_us = Vec::with_capacity(trials);
    let mut short_text = String::new();

    for _ in 0..trials {
        sv_only
            .push_audio(&short_speech_wav.samples, short_speech_wav.sample_rate)
            .unwrap();
        let t0 = Instant::now();
        let tx = sv_only.finish_utterance().unwrap();
        short_lat_us.push(t0.elapsed().as_micros());
        assert!(!tx.text.is_empty());
        short_text = tx.text;

        sv_only
            .push_audio(&zh_wav.samples, zh_wav.sample_rate)
            .unwrap();
        let t1 = Instant::now();
        let tx_zh = sv_only.finish_utterance().unwrap();
        zh_lat_us.push(t1.elapsed().as_micros());
        assert_eq!(tx_zh.text, zh_final.text);
    }

    let short_dur_s = short_speech_wav.samples.len() as f64 / 16_000.0;
    let zh_dur_s = zh_wav.samples.len() as f64 / 16_000.0;

    let short_med_ms = median_us(&mut short_lat_us);
    let short_min_ms = (short_lat_us[0] as f64) / 1_000.0;
    let short_max_ms = (*short_lat_us.last().unwrap() as f64) / 1_000.0;

    let zh_med_ms = median_us(&mut zh_lat_us);
    let zh_min_ms = (zh_lat_us[0] as f64) / 1_000.0;
    let zh_max_ms = (*zh_lat_us.last().unwrap() as f64) / 1_000.0;

    println!(
        "[BENCH AVX-512 INT8 | {} ({} cores)] short ({short_dur_s:.2}s): median={short_med_ms:.2}ms (min={short_min_ms:.2}ms, max={short_max_ms:.2}ms, RTF={:.4}) text='{short_text}'",
        caps.cpu_brand,
        caps.physical_big_cores,
        (short_med_ms / 1_000.0) / short_dur_s
    );
    println!(
        "[BENCH AVX-512 INT8 | {} ({} cores)] zh.wav ({zh_dur_s:.2}s): median={zh_med_ms:.2}ms (min={zh_min_ms:.2}ms, max={zh_max_ms:.2}ms, RTF={:.4})",
        caps.cpu_brand,
        caps.physical_big_cores,
        (zh_med_ms / 1_000.0) / zh_dur_s
    );

    if !cfg!(debug_assertions) {
        let budget_ms = if caps.arch == voxflow_types::CpuArch::X86_64
            && (caps.simd.avx512_vnni || caps.simd.avx_vnni)
            && caps.physical_big_cores >= 4
        {
            80.0
        } else if caps.physical_big_cores <= 2 {
            350.0
        } else {
            160.0
        };
        assert!(
            short_med_ms < budget_ms,
            "short utterance SenseVoiceSmall-INT8 CPU median latency must be < {budget_ms:.0} ms, got {short_med_ms:.2} ms"
        );
    }

    let vk_caps = HardwareCapabilities::probe().expect("probe for Vulkan test");
    let vk_profile = RuntimeProfile::auto_select_with_options(&vk_caps, true);
    if matches!(vk_profile.backend, ComputeBackend::NcnnVulkan { .. }) {
        let mut vk_engine =
            NcnnSpeechEngine::sense_voice_only(vk_profile, &bundles).expect("load Vulkan SenseVoice");
        vk_engine
            .push_audio(&zh_wav.samples, zh_wav.sample_rate)
            .expect("push zh to Vulkan engine");
        let t_vk = Instant::now();
        let vk_tx = vk_engine.finish_utterance().expect("finish Vulkan SenseVoice");
        let vk_ms = t_vk.elapsed().as_secs_f64() * 1_000.0;
        println!(
            "[BENCH Vulkan CI] zh.wav: latency={vk_ms:.2}ms text='{}'",
            vk_tx.text
        );
        assert_eq!(
            vk_tx.text, zh_final.text,
            "Vulkan compute pipeline must produce identical UTF-8 transcript to CPU SIMD"
        );
    }
}
