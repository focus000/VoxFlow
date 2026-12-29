use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(feature = "cpal-backend")]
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
    #[cfg(feature = "cpal-backend")]
    _stream: Option<cpal::Stream>,
    mock: Option<Mutex<MockAudioSource>>,
}

impl AudioCaptureEngine {
    /// Opens the system default microphone via `cpal`, falling back gracefully to [`MockAudioSource`]
    /// if the host has no input device or soundcard driver (such as headless CI containers).
    pub fn open_default_or_mock(pre_roll: Millis) -> VoxResult<Self> {
        let front_end = SharedAudioFrontEnd::try_new(pre_roll)?;
        #[cfg(feature = "cpal-backend")]
        {
            match Self::try_open_cpal(Arc::clone(&front_end)) {
                Ok((device_name, stream)) => Ok(Self {
                    kind: CaptureBackendKind::HardwareCpal { device_name },
                    front_end,
                    _stream: Some(stream),
                    mock: None,
                }),
                Err(reason) => {
                    let mock = MockAudioSource::try_new(
                        Arc::clone(&front_end),
                        SampleRateHz::PCM_16KHZ,
                        1,
                    )?;
                    Ok(Self {
                        kind: CaptureBackendKind::HeadlessMock { reason },
                        front_end,
                        _stream: None,
                        mock: Some(Mutex::new(mock)),
                    })
                }
            }
        }
        #[cfg(not(feature = "cpal-backend"))]
        {
            let _ = &front_end.device_lost;
            let mock =
                MockAudioSource::try_new(Arc::clone(&front_end), SampleRateHz::PCM_16KHZ, 1)?;
            Ok(Self {
                kind: CaptureBackendKind::HeadlessMock {
                    reason: "cpal-backend feature disabled".to_owned(),
                },
                front_end,
                mock: Some(Mutex::new(mock)),
            })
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

    #[cfg(feature = "cpal-backend")]
    fn try_open_cpal(front_end: Arc<SharedAudioFrontEnd>) -> Result<(String, cpal::Stream), String> {
        let host = cpal::default_host();
        let candidates = Self::candidate_input_devices(&host)?;
        let mut last_err = String::from("no usable audio input device detected");

        for (device_name, device) in candidates {
            match Self::try_open_device(&device, &device_name, Arc::clone(&front_end)) {
                Ok(stream) => return Ok((device_name, stream)),
                Err(err) => {
                    last_err = format!("{device_name}: {err}");
                }
            }
        }

        Err(last_err)
    }

    #[cfg(feature = "cpal-backend")]
    fn candidate_input_devices(host: &cpal::Host) -> Result<Vec<(String, cpal::Device)>, String> {
        let requested = std::env::var("VOXFLOW_AUDIO_DEVICE")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());

        let is_skipped_macos_continuity = |name: &str| -> bool {
            cfg!(target_os = "macos") && name.to_ascii_lowercase().contains("iphone")
        };

        // cpal::Host::input_devices() calls AudioUnitSetProperty across every AudioDeviceID on macOS,
        // stalling 60+ seconds whenever any dormant Continuity Capture iPhone ('ccwd'/'ccwl') exists.
        let mut enumerated: Vec<(String, cpal::Device)> = Vec::new();
        if !cfg!(target_os = "macos") || requested.is_some() {
            if let Ok(devices) = host.input_devices() {
                for dev in devices {
                    let name = dev.name().unwrap_or_else(|_| "Input Device".to_owned());
                    if name.eq_ignore_ascii_case("null") {
                        continue;
                    }
                    if requested.is_none() && is_skipped_macos_continuity(&name) {
                        continue;
                    }
                    enumerated.push((name, dev));
                }
            }
        }

        if let Some(filter) = requested {
            let filter_lower = filter.to_ascii_lowercase();
            let matched: Vec<(String, cpal::Device)> = enumerated
                .into_iter()
                .filter(|(name, _)| name.to_ascii_lowercase().contains(&filter_lower))
                .collect();
            if matched.is_empty() {
                return Err(format!(
                    "no input device matching VOXFLOW_AUDIO_DEVICE='{filter}'"
                ));
            }
            return Ok(matched);
        }

        let mut ordered: Vec<(String, cpal::Device)> = Vec::new();
        let mut push_unique = |name: String, dev: cpal::Device| {
            if !name.eq_ignore_ascii_case("null")
                && !ordered.iter().any(|(existing, _)| existing == &name)
            {
                ordered.push((name, dev));
            }
        };

        if cfg!(target_os = "linux") {
            for preferred in ["pipewire", "pulse", "default"] {
                if let Some(pos) = enumerated
                    .iter()
                    .position(|(n, _)| n.eq_ignore_ascii_case(preferred))
                {
                    let (name, dev) = enumerated.remove(pos);
                    push_unique(name, dev);
                }
            }
        }

        if let Some(def_dev) = host.default_input_device() {
            let name = def_dev
                .name()
                .unwrap_or_else(|_| "Default Input".to_owned());
            if !is_skipped_macos_continuity(&name) {
                push_unique(name, def_dev);
            }
        }

        enumerated.sort_by_key(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            if lower.contains("mic") {
                0_u8
            } else if lower.contains("default") {
                1_u8
            } else {
                2_u8
            }
        });
        for (name, dev) in enumerated {
            push_unique(name, dev);
        }

        if ordered.is_empty() {
            return Err("no default audio input device detected".to_owned());
        }
        Ok(ordered)
    }

    #[cfg(feature = "cpal-backend")]
    fn select_input_config(
        device: &cpal::Device,
    ) -> Result<(cpal::SampleFormat, cpal::StreamConfig), String> {
        if cfg!(target_os = "macos") {
            let cfg = device
                .default_input_config()
                .map_err(|e| format!("failed querying default input config: {e}"))?;
            let fmt = cfg.sample_format();
            return Ok((fmt, cfg.into()));
        }

        if let Ok(configs) = device.supported_input_configs() {
            let mut best: Option<((u8, u16, u32), cpal::SampleFormat, cpal::StreamConfig)> = None;
            for range in configs {
                let channels = range.channels();
                if channels == 0 {
                    continue;
                }
                let fmt = range.sample_format();
                let fmt_rank = match fmt {
                    cpal::SampleFormat::F32 => 0_u8,
                    cpal::SampleFormat::I16 => 1_u8,
                    cpal::SampleFormat::I32 => 2_u8,
                    cpal::SampleFormat::U16 => 3_u8,
                    cpal::SampleFormat::F64 => 4_u8,
                    cpal::SampleFormat::U32 => 5_u8,
                    cpal::SampleFormat::I64 => 6_u8,
                    cpal::SampleFormat::U64 => 7_u8,
                    cpal::SampleFormat::I8 => 8_u8,
                    cpal::SampleFormat::U8 => 9_u8,
                    _ => continue,
                };
                let min_hz = range.min_sample_rate().0;
                let max_hz = range.max_sample_rate().0;
                let chosen_hz = if (min_hz..=max_hz).contains(&16_000) {
                    16_000
                } else if (min_hz..=max_hz).contains(&48_000) {
                    48_000
                } else if (min_hz..=max_hz).contains(&44_100) {
                    44_100
                } else {
                    16_000_u32.clamp(min_hz, max_hz)
                };
                if SampleRateHz::try_new(chosen_hz).is_err() {
                    continue;
                }
                let rate_rank = match chosen_hz {
                    16_000 => 0_u32,
                    48_000 => 1_u32,
                    44_100 => 2_u32,
                    other => 10_u32.saturating_add(other.abs_diff(16_000)),
                };
                let ch_rank = match channels {
                    1 => 0_u16,
                    2 => 1_u16,
                    other => other,
                };
                let key = (fmt_rank, ch_rank, rate_rank);
                if best.as_ref().is_none_or(|(best_key, _, _)| key < *best_key) {
                    let applied = range.with_sample_rate(cpal::SampleRate(chosen_hz));
                    best = Some((key, fmt, applied.into()));
                }
            }
            if let Some((_, fmt, cfg)) = best {
                return Ok((fmt, cfg));
            }
        }

        let fallback = device
            .default_input_config()
            .map_err(|e| format!("failed querying default input config: {e}"))?;
        let fmt = fallback.sample_format();
        Ok((fmt, fallback.into()))
    }

    #[cfg(feature = "cpal-backend")]
    fn try_open_device(
        device: &cpal::Device,
        _device_name: &str,
        front_end: Arc<SharedAudioFrontEnd>,
    ) -> Result<cpal::Stream, String> {
        let (sample_format, config) = Self::select_input_config(device)?;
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

        let mut ingest_f32 = move |interleaved_f32: &[f32]| {
            mono_16k_buf.clear();
            resampler.process_interleaved(interleaved_f32, &mut mono_16k_buf);
            let rms_db = conditioning.process_in_place(&mut mono_16k_buf);
            front_end.record_conditioned_16k(&mono_16k_buf, rms_db);
        };

        let stream = match sample_format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    ingest_f32(data);
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::F64 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[f64], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(data.iter().map(|&s| s as f32));
                        ingest_f32(&f32_in);
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(data.iter().map(|&s| (s as f32) / 32_768.0));
                        ingest_f32(&f32_in);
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
                        f32_in.extend(data.iter().map(|&s| ((s as f32) - 32_768.0) / 32_768.0));
                        ingest_f32(&f32_in);
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::I64 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[i64], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(data.iter().map(|&s| ((s as f64) / (i64::MAX as f64)) as f32));
                        ingest_f32(&f32_in);
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::U64 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[u64], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        let mid = (u64::MAX as f64) * 0.5;
                        f32_in.extend(data.iter().map(|&s| (((s as f64) - mid) / mid) as f32));
                        ingest_f32(&f32_in);
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::I32 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[i32], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(data.iter().map(|&s| (s as f64 / 2_147_483_648.0) as f32));
                        ingest_f32(&f32_in);
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::U32 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[u32], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(
                            data.iter()
                                .map(|&s| (((s as f64) - 2_147_483_648.0) / 2_147_483_648.0) as f32),
                        );
                        ingest_f32(&f32_in);
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::I8 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[i8], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(data.iter().map(|&s| (s as f32) / 128.0));
                        ingest_f32(&f32_in);
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::U8 => {
                let mut f32_in = Vec::with_capacity(4096);
                device.build_input_stream(
                    &config,
                    move |data: &[u8], _: &cpal::InputCallbackInfo| {
                        f32_in.clear();
                        f32_in.extend(data.iter().map(|&s| ((s as f32) - 128.0) / 128.0));
                        ingest_f32(&f32_in);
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

        Ok(stream)
    }
}
