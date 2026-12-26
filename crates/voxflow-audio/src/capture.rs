use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use voxflow_types::{Decibels, Millis, SampleRateHz, VoxError, VoxResult};

use crate::dsp::VoxtConditioningChain;
use crate::resampler::PolyphaseResampler;
use crate::ring::PcmPreRollRing;
use crate::waveform::{WaveformBarAnalyzer, WAVEFORM_BAR_COUNT};

/// Identifies whether live audio originates from a hardware `cpal` soundcard or a headless mock source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureBackendKind {
    HardwareCpal { device_name: String },
    HeadlessMock { reason: String },
}

/// Shared state updated by the real-time or mock audio capture pipeline.
pub struct SharedAudioFrontEnd {
    pub ring: PcmPreRollRing,
    analyzer: Mutex<WaveformBarAnalyzer>,
    last_rms_db: Mutex<Decibels>,
    device_lost: AtomicBool,
}

impl SharedAudioFrontEnd {
    /// Creates a shared audio front-end with the specified `pre_roll` (`300..=600 ms`).
    pub fn try_new(pre_roll: Millis) -> VoxResult<Arc<Self>> {
        let ring = PcmPreRollRing::try_new(
            SampleRateHz::PCM_16KHZ,
            pre_roll,
            Millis::from_secs(30),
        )?;
        Ok(Arc::new(Self {
            ring,
            analyzer: Mutex::new(WaveformBarAnalyzer::new(SampleRateHz::PCM_16KHZ)),
            last_rms_db: Mutex::new(Decibels::SILENCE_FLOOR),
            device_lost: AtomicBool::new(false),
        }))
    }

    /// Arms capture at `t = 0 ms`, rewinding by the configured pre-roll window.
    pub fn arm_capture(&self) -> usize {
        self.ring.arm_capture()
    }

    /// Returns the latest conditioned RMS level in `dBFS`.
    pub fn latest_rms_db(&self) -> Decibels {
        *self.last_rms_db.lock().expect("rms mutex poisoned")
    }

    /// Advances the 9-bar critically-damped waveform spring by `dt_secs` (`60/120 Hz`).
    pub fn step_waveform_bars(&self, dt_secs: f32) -> [f32; WAVEFORM_BAR_COUNT] {
        self.analyzer
            .lock()
            .expect("waveform mutex poisoned")
            .step_frame(dt_secs)
    }

    /// Returns `true` if the underlying hardware microphone reported a stream error/disconnect.
    pub fn is_device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Acquire)
    }

    fn record_conditioned_16k(&self, conditioned_16k: &[f32], rms_db: Decibels) {
        self.ring.push_samples(conditioned_16k);
        if let Ok(mut guard) = self.last_rms_db.try_lock() {
            *guard = rms_db;
        }
        if let Ok(mut analyzer) = self.analyzer.try_lock() {
            analyzer.ingest_pcm(conditioned_16k);
        }
    }
}

/// Deterministic headless audio injector used when no hardware soundcard exists or in unit tests.
pub struct MockAudioSource {
    front_end: Arc<SharedAudioFrontEnd>,
    resampler: PolyphaseResampler,
    conditioning: VoxtConditioningChain,
}

impl MockAudioSource {
    /// Creates a headless mock source accepting interleaved frames at `input_rate` and `channels`.
    pub fn try_new(
        front_end: Arc<SharedAudioFrontEnd>,
        input_rate: SampleRateHz,
        channels: u16,
    ) -> VoxResult<Self> {
        let resampler =
            PolyphaseResampler::try_new(input_rate, channels, SampleRateHz::PCM_16KHZ)?;
        let conditioning = VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);
        Ok(Self {
            front_end,
            resampler,
            conditioning,
        })
    }

    /// Feeds interleaved PCM frames through resampler -> Butterworth/AGC/Limiter -> pre-roll ring.
    pub fn push_interleaved(&mut self, samples: &[f32]) -> Decibels {
        let mut mono_16k = Vec::new();
        self.resampler.process_interleaved(samples, &mut mono_16k);
        let rms_db = self.conditioning.process_in_place(&mut mono_16k);
        self.front_end.record_conditioned_16k(&mono_16k, rms_db);
        rms_db
    }
}

/// Active audio capture handle wrapping either a live `cpal::Stream` (Linux ALSA/Pulse/PipeWire,
/// Windows WASAPI) or a graceful headless mock fallback when no hardware soundcard is attached.
pub struct AudioCaptureEngine {
    kind: CaptureBackendKind,
    front_end: Arc<SharedAudioFrontEnd>,
    _stream: Option<cpal::Stream>,
    mock: Option<Mutex<MockAudioSource>>,
}

impl AudioCaptureEngine {
    /// Opens the system default microphone via `cpal`, falling back gracefully to [`MockAudioSource`]
    /// if the host has no input device or soundcard driver (such as headless CI containers).
    pub fn open_default_or_mock(pre_roll: Millis) -> VoxResult<Self> {
        let front_end = SharedAudioFrontEnd::try_new(pre_roll)?;
        match Self::try_open_cpal(Arc::clone(&front_end)) {
            Ok((device_name, stream)) => Ok(Self {
                kind: CaptureBackendKind::HardwareCpal { device_name },
                front_end,
                _stream: Some(stream),
                mock: None,
            }),
            Err(reason) => {
                let mock =
                    MockAudioSource::try_new(Arc::clone(&front_end), SampleRateHz::PCM_16KHZ, 1)?;
                Ok(Self {
                    kind: CaptureBackendKind::HeadlessMock { reason },
                    front_end,
                    _stream: None,
                    mock: Some(Mutex::new(mock)),
                })
            }
        }
    }

    /// Returns whether this engine bound a hardware `cpal` stream or headless mock fallback.
    pub fn backend_kind(&self) -> &CaptureBackendKind {
        &self.kind
    }

    /// Returns the shared lock-free ring and waveform analyzer front-end.
    pub fn front_end(&self) -> &Arc<SharedAudioFrontEnd> {
        &self.front_end
    }

    /// Injects synthetic or `.wav` 16 kHz mono frames when running in headless mock mode.
    pub fn push_mock_16khz_mono(&self, samples: &[f32]) -> VoxResult<Decibels> {
        let mock = self.mock.as_ref().ok_or_else(|| VoxError::AudioStream {
            detail: "push_mock_16khz_mono is only available on HeadlessMock backend".to_owned(),
        })?;
        let mut guard = mock.lock().expect("mock audio mutex poisoned");
        Ok(guard.push_interleaved(samples))
    }

    fn try_open_cpal(front_end: Arc<SharedAudioFrontEnd>) -> Result<(String, cpal::Stream), String> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| "no default audio input device detected".to_owned())?;
        let device_name = device
            .name()
            .unwrap_or_else(|_| "Default Input".to_owned());
        let supported_cfg = device
            .default_input_config()
            .map_err(|e| format!("failed querying default input config: {e}"))?;

        let sample_format = supported_cfg.sample_format();
        let config: cpal::StreamConfig = supported_cfg.into();
        let input_rate = SampleRateHz::try_new(config.sample_rate.0)
            .map_err(|e| format!("invalid device sample rate: {e}"))?;
        let channels = config.channels;

        let mut resampler =
            PolyphaseResampler::try_new(input_rate, channels, SampleRateHz::PCM_16KHZ)
                .map_err(|e| e.to_string())?;
        let mut conditioning = VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);
        let mut mono_16k_buf = Vec::with_capacity(2048);

        let err_front = Arc::clone(&front_end);
        let err_fn = move |_err: cpal::StreamError| {
            err_front.device_lost.store(true, Ordering::Release);
        };

        let stream = match sample_format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    mono_16k_buf.clear();
                    resampler.process_interleaved(data, &mut mono_16k_buf);
                    let rms_db = conditioning.process_in_place(&mut mono_16k_buf);
                    front_end.record_conditioned_16k(&mono_16k_buf, rms_db);
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(data.iter().map(|&s| (s as f32) / 32768.0));
                        mono_16k_buf.clear();
                        resampler.process_interleaved(&f32_in, &mut mono_16k_buf);
                        let rms_db = conditioning.process_in_place(&mut mono_16k_buf);
                        front_end.record_conditioned_16k(&mono_16k_buf, rms_db);
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::U16 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[u16], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(data.iter().map(|&s| ((s as f32) - 32768.0) / 32768.0));
                        mono_16k_buf.clear();
                        resampler.process_interleaved(&f32_in, &mut mono_16k_buf);
                        let rms_db = conditioning.process_in_place(&mut mono_16k_buf);
                        front_end.record_conditioned_16k(&mono_16k_buf, rms_db);
                    },
                    err_fn,
                    None,
                )
            }
            other => {
                return Err(format!("unsupported cpal sample format: {other:?}"));
            }
        }
        .map_err(|e| format!("failed building cpal input stream: {e}"))?;

        stream
            .play()
            .map_err(|e| format!("failed starting cpal input stream: {e}"))?;

        Ok((device_name, stream))
    }
}
