#![forbid(unsafe_code)]

//! Lock-free 16 kHz PCM capture ring buffer (`300..=600 ms` pre-roll), polyphase windowed-sinc
//! resampler, Voxt-grade DSP conditioning chain (80 Hz 4th-order Butterworth HPF, speech-gated
//! `-23 dBFS` AGC, `-1 dBFS` soft-knee peak limiter), 9-band spring-damped waveform analyzer,
//! zero-dependency RIFF `.wav` codec, and `cpal` live capture backend.

pub mod capture;
pub mod dsp;
pub mod resampler;
pub mod ring;
pub mod wav;
pub mod waveform;

pub use capture::{AudioCaptureEngine, CaptureBackendKind, MockAudioSource, SharedAudioFrontEnd};
pub use dsp::{
    compute_rms, AgcConfig, ButterworthHpf80Hz, SoftKneeLimiter, SpeechGatedAgc,
    VoxtConditioningChain,
};
pub use resampler::PolyphaseResampler;
pub use ring::{PcmPreRollRing, MAX_PRE_ROLL_MS, MIN_PRE_ROLL_MS};
pub use voxflow_types::{Decibels, Millis, SampleRateHz};
pub use wav::{
    decode_wav_bytes, encode_wav_bytes, read_wav_16khz_mono, read_wav_file, write_wav_file,
    WavAudio, WavSampleFormat,
};
pub use waveform::{WaveformBarAnalyzer, WAVEFORM_BAR_COUNT};

#[cfg(test)]
mod tests {
    use super::*;
    use core::f32::consts::PI;

    fn generate_sine(freq_hz: f32, sample_rate_hz: u32, duration_ms: u32, amplitude: f32) -> Vec<f32> {
        let count = ((sample_rate_hz as u64 * duration_ms as u64) / 1000) as usize;
        (0..count)
            .map(|n| {
                let t = n as f32 / sample_rate_hz as f32;
                amplitude * (2.0 * PI * freq_hz * t).sin()
            })
            .collect()
    }

    #[test]
    fn butterworth_80hz_attenuates_25hz_rumble_over_18db_and_keeps_300hz_flat() {
        let mut hpf_25 = ButterworthHpf80Hz::new(SampleRateHz::PCM_16KHZ);
        let raw_25 = generate_sine(25.0, 16_000, 1_000, 0.5);
        let mut filtered_25 = raw_25.clone();
        hpf_25.process_in_place(&mut filtered_25);

        let settle = 4_000;
        let in_rms_25 = compute_rms(&raw_25[settle..]);
        let out_rms_25 = compute_rms(&filtered_25[settle..]);
        let drop_db_25 = 20.0 * (in_rms_25 / out_rms_25).log10();
        assert!(
            drop_db_25 > 18.0,
            "expected > 18 dB attenuation at 25 Hz, measured {drop_db_25:.2} dB"
        );

        let mut hpf_300 = ButterworthHpf80Hz::new(SampleRateHz::PCM_16KHZ);
        let raw_300 = generate_sine(300.0, 16_000, 1_000, 0.5);
        let mut filtered_300 = raw_300.clone();
        hpf_300.process_in_place(&mut filtered_300);

        let in_rms_300 = compute_rms(&raw_300[settle..]);
        let out_rms_300 = compute_rms(&filtered_300[settle..]);
        let ripple_db_300 = (20.0 * (out_rms_300 / in_rms_300).log10()).abs();
        println!(
            "Butterworth 80Hz HPF: 25Hz_attenuation={drop_db_25:.2}dB, 300Hz_ripple={ripple_db_300:.5}dB"
        );
        assert!(
            ripple_db_300 < 0.5,
            "expected < 0.5 dB passband ripple at 300 Hz, measured {ripple_db_300:.4} dB"
        );
    }

    #[test]
    fn whisper_agc_boosts_minus_42dbfs_speech_and_gates_minus_55dbfs_hum_with_limiter() {
        let mut chain = VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);

        let hum_amp = 10.0_f32.powf(-55.0 / 20.0) * core::f32::consts::SQRT_2;
        let mut hum = generate_sine(220.0, 16_000, 400, hum_amp);
        let hum_in_db = Decibels::from_rms(compute_rms(&hum)).as_f32();
        let hum_out_db = chain.process_in_place(&mut hum).as_f32();
        assert!(
            (hum_out_db - hum_in_db).abs() < 0.5,
            "background hum below -50 dBFS must not be boosted: in={hum_in_db:.2} out={hum_out_db:.2}"
        );

        chain.reset();
        let whisper_amp = 10.0_f32.powf(-42.0 / 20.0) * core::f32::consts::SQRT_2;
        let mut whisper = generate_sine(440.0, 16_000, 600, whisper_amp);
        let whisper_in_db = Decibels::from_rms(compute_rms(&whisper[1600..])).as_f32();
        chain.process_in_place(&mut whisper);
        let whisper_out_db = Decibels::from_rms(compute_rms(&whisper[1600..])).as_f32();
        let boost_db = whisper_out_db - whisper_in_db;
        println!(
            "SpeechGatedAgc: hum_delta={:.3}dB, whisper_in={whisper_in_db:.2}dBFS -> whisper_out={whisper_out_db:.2}dBFS (+{boost_db:.2}dB)",
            hum_out_db - hum_in_db
        );
        assert!(
            boost_db > 10.5 && boost_db <= 12.5,
            "expected ~+12 dB whisper boost at -42 dBFS, got {boost_db:.2} dB (in={whisper_in_db:.2}, out={whisper_out_db:.2})"
        );

        let mut cough_spike = generate_sine(500.0, 16_000, 200, 1.5);
        chain.process_in_place(&mut cough_spike);
        let ceiling = chain.limiter.ceiling_linear();
        for &s in &cough_spike {
            assert!(
                s.abs() <= ceiling + 1.0e-5,
                "soft-knee limiter exceeded -1 dBFS ceiling ({ceiling}): got {s}"
            );
        }
    }

    #[test]
    fn pre_roll_ring_preserves_600ms_initial_consonants_with_zero_clipping() {
        let ring = PcmPreRollRing::try_new(
            SampleRateHz::PCM_16KHZ,
            Millis::new(600),
            Millis::from_secs(5),
        )
        .expect("create 600ms pre-roll ring");

        let total_pre_samples = 16_000 + 9_600;
        let stream: Vec<f32> = (0..total_pre_samples).map(|i| (i as f32) * 1.0e-5).collect();
        for chunk in stream.chunks(512) {
            ring.push_samples(chunk);
        }

        let rewound = ring.arm_capture();
        assert_eq!(rewound, 9_600, "600 ms at 16 kHz must rewind exactly 9,600 samples");

        let post_onset: Vec<f32> = (total_pre_samples..total_pre_samples + 1_600)
            .map(|i| (i as f32) * 1.0e-5)
            .collect();
        ring.push_samples(&post_onset);

        let mut captured = vec![0.0_f32; 9_600 + 1_600];
        let popped = ring.pop_samples(&mut captured);
        assert_eq!(popped, 11_200);

        let expected_start = 16_000;
        for (offset, &sample) in captured.iter().enumerate() {
            let expected = ((expected_start + offset) as f32) * 1.0e-5;
            assert!(
                (sample - expected).abs() < 1.0e-9,
                "mismatch at sample {offset}: got {sample}, expected {expected}"
            );
        }
    }

    #[test]
    fn polyphase_resampler_converts_48khz_stereo_and_44_1khz_mono_to_16khz() {
        let mut stereo_48k = Vec::with_capacity(48_000 * 2);
        for n in 0..48_000 {
            let t = n as f32 / 48_000.0;
            let s = 0.6 * (2.0 * PI * 1_000.0 * t).sin();
            stereo_48k.push(s);
            stereo_48k.push(s);
        }

        let mut resampler =
            PolyphaseResampler::try_new(SampleRateHz::PCM_48KHZ, 2, SampleRateHz::PCM_16KHZ)
                .unwrap();
        let mut mono_16k = Vec::new();
        for chunk in stereo_48k.chunks(960) {
            resampler.process_interleaved(chunk, &mut mono_16k);
        }
        assert!(
            (mono_16k.len() as isize - 16_000).abs() <= 2,
            "expected ~16,000 samples from 1s 48 kHz stereo, got {}",
            mono_16k.len()
        );
        let rms = compute_rms(&mono_16k[1_000..15_000]);
        let expected_rms = 0.6 / core::f32::consts::SQRT_2;
        assert!(
            (rms - expected_rms).abs() < 0.015,
            "1 kHz sine amplitude must survive 48k->16k resampling cleanly: got {rms}, expected {expected_rms}"
        );

        let mono_44_1k = generate_sine(440.0, 44_100, 500, 0.5);
        let mut resampler_44 =
            PolyphaseResampler::try_new(SampleRateHz::PCM_44_1KHZ, 1, SampleRateHz::PCM_16KHZ)
                .unwrap();
        let mut out_44 = Vec::new();
        for chunk in mono_44_1k.chunks(441) {
            resampler_44.process_interleaved(chunk, &mut out_44);
        }
        assert!(
            (out_44.len() as isize - 8_000).abs() <= 3,
            "expected ~8,000 samples from 0.5s 44.1 kHz, got {}",
            out_44.len()
        );
    }

    #[test]
    fn nine_bar_waveform_analyzer_animates_whisper_and_clamps_clipping() {
        let mut analyzer = WaveformBarAnalyzer::new(SampleRateHz::PCM_16KHZ);
        let whisper_amp = 10.0_f32.powf(-42.0 / 20.0) * core::f32::consts::SQRT_2;
        let whisper_1khz = generate_sine(1_000.0, 16_000, 300, whisper_amp);

        let mut bars = [0.0_f32; WAVEFORM_BAR_COUNT];
        for chunk in whisper_1khz.chunks(266) {
            bars = analyzer.analyze_and_step(chunk, 1.0 / 60.0);
        }
        assert!(
            bars[4] > 0.15,
            "1 kHz whisper at -42 dBFS must visibly raise middle formant bar, got {:?}",
            bars
        );

        let loud = generate_sine(1_000.0, 16_000, 300, 4.0);
        for chunk in loud.chunks(133) {
            bars = analyzer.analyze_and_step(chunk, 1.0 / 120.0);
            for &b in &bars {
                assert!((0.0..=1.0).contains(&b), "bar out of [0.0, 1.0] bounds: {b}");
            }
        }
    }

    #[test]
    fn wav_pcm16_and_float32_roundtrip_plus_headless_capture_fallback() {
        let orig = generate_sine(440.0, 16_000, 100, 0.4);
        let pcm16_bytes =
            encode_wav_bytes(&orig, SampleRateHz::PCM_16KHZ, 1, WavSampleFormat::Pcm16Le).unwrap();
        let decoded16 = decode_wav_bytes(&pcm16_bytes).unwrap();
        assert_eq!(decoded16.sample_rate, SampleRateHz::PCM_16KHZ);
        assert_eq!(decoded16.channels, 1);
        assert_eq!(decoded16.samples.len(), orig.len());
        for (&a, &b) in orig.iter().zip(decoded16.samples.iter()) {
            assert!((a - b).abs() < 1.0e-4);
        }

        let f32_bytes =
            encode_wav_bytes(&orig, SampleRateHz::PCM_16KHZ, 1, WavSampleFormat::Float32Le)
                .unwrap();
        let decoded32 = decode_wav_bytes(&f32_bytes).unwrap();
        assert_eq!(decoded32.samples, orig);

        let obama_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/test-wavs/Obama.wav");
        if obama_path.exists() {
            let samples_16k = read_wav_16khz_mono(&obama_path).expect("decode real Obama.wav");
            assert!(samples_16k.len() > 16_000, "Obama.wav must contain > 1s of 16 kHz audio");
        }

        let engine = AudioCaptureEngine::open_default_or_mock(Millis::new(600))
            .expect("open cpal or graceful headless mock");
        if matches!(engine.backend_kind(), CaptureBackendKind::HeadlessMock { .. }) {
            let db = engine.push_mock_16khz_mono(&orig).expect("push mock audio");
            assert!(db.as_f32() > -40.0);
            assert!(engine.front_end().ring.available_samples() >= orig.len());
        }
    }
}
