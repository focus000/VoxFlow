use core::f64::consts::PI;
use voxflow_types::{Decibels, SampleRateHz};

#[derive(Debug, Clone, Copy)]
struct BiquadSection {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl BiquadSection {
    fn highpass(sample_rate_hz: f64, cutoff_hz: f64, q: f64) -> Self {
        let w0 = 2.0 * PI * (cutoff_hz / sample_rate_hz).clamp(1.0e-5, 0.49);
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);

        let b0 = (1.0 + cos_w0) * 0.5;
        let b1 = -(1.0 + cos_w0);
        let b2 = (1.0 + cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;

        let inv_a0 = 1.0 / a0;
        Self {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process_sample(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    fn settle_dc(&mut self, dc: f64) {
        self.z1 = (self.b1 + self.b2) * dc;
        self.z2 = self.b2 * dc;
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// 80 Hz 4th-order Butterworth IIR high-pass filter using two cascaded RBJ biquad
/// sections in `f64` Transposed Direct Form II to attenuate desk, wind, and HVAC rumble.
#[derive(Debug, Clone)]
pub struct ButterworthHpf80Hz {
    stage1: BiquadSection,
    stage2: BiquadSection,
    settled: bool,
}

impl ButterworthHpf80Hz {
    /// Constructs an 80 Hz 4th-order Butterworth high-pass filter for `sample_rate`.
    pub fn new(sample_rate: SampleRateHz) -> Self {
        Self::with_cutoff(sample_rate, 80.0)
    }

    /// Constructs a 4th-order Butterworth high-pass filter with custom `cutoff_hz`.
    pub fn with_cutoff(sample_rate: SampleRateHz, cutoff_hz: f64) -> Self {
        let fs = sample_rate.as_u32() as f64;
        let q1 = 1.0 / (2.0 * (PI / 8.0).cos());
        let q2 = 1.0 / (2.0 * (3.0 * PI / 8.0).cos());
        Self {
            stage1: BiquadSection::highpass(fs, cutoff_hz, q1),
            stage2: BiquadSection::highpass(fs, cutoff_hz, q2),
            settled: false,
        }
    }

    /// Pre-settles filter states on the mean of the first sub-window to eliminate DC step ringing.
    pub fn pre_settle(&mut self, initial_samples: &[f32]) {
        if initial_samples.is_empty() {
            return;
        }
        let n = initial_samples.len().min(320);
        let mean: f64 = initial_samples[..n]
            .iter()
            .map(|&s| if s.is_finite() { s as f64 } else { 0.0 })
            .sum::<f64>()
            / (n as f64);
        self.stage1.settle_dc(mean);
        self.stage2.settle_dc(0.0);
        self.settled = true;
    }

    /// Filters `samples` in place.
    pub fn process_in_place(&mut self, samples: &mut [f32]) {
        if !self.settled && !samples.is_empty() {
            self.pre_settle(samples);
        }
        for sample in samples.iter_mut() {
            let x = if sample.is_finite() {
                *sample as f64
            } else {
                0.0
            };
            let y1 = self.stage1.process_sample(x);
            let y2 = self.stage2.process_sample(y1);
            *sample = y2 as f32;
        }
    }

    /// Resets biquad delay lines.
    pub fn reset(&mut self) {
        self.stage1.reset();
        self.stage2.reset();
        self.settled = false;
    }
}

/// Configuration parameters for [`SpeechGatedAgc`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgcConfig {
    pub target_dbfs: f32,
    pub max_boost_db: f32,
    pub max_cut_db: f32,
    pub loud_threshold_dbfs: f32,
    pub noise_gate_dbfs: f32,
}

impl Default for AgcConfig {
    fn default() -> Self {
        Self {
            target_dbfs: -23.0,
            max_boost_db: 12.0,
            max_cut_db: 6.0,
            loud_threshold_dbfs: -12.0,
            noise_gate_dbfs: -50.0,
        }
    }
}

/// Speech-gated automatic gain controller targeting `-23 dBFS` (`+12 dB` max boost,
/// `-50 dBFS` noise-floor gate) so `-42 dBFS` whispered speech is boosted cleanly without
/// pumping low-level room hum.
#[derive(Debug, Clone)]
pub struct SpeechGatedAgc {
    config: AgcConfig,
    current_gain_db: f32,
    noise_floor_db: f32,
    speech_onset_seen: bool,
    silence_hold_samples: usize,
    max_hold_samples: usize,
    rise_coeff: f32,
    fall_coeff: f32,
    subframe_samples: usize,
}

impl SpeechGatedAgc {
    /// Creates a speech-gated AGC configured for `sample_rate`.
    pub fn new(sample_rate: SampleRateHz, config: AgcConfig) -> Self {
        let fs = sample_rate.as_u32() as f32;
        let subframe_samples = ((fs * 0.020) as usize).max(32);
        let max_hold_samples = (fs * 0.240) as usize;
        let rise_coeff = (-1.0 / (0.250 * fs)).exp();
        let fall_coeff = (-1.0 / (0.080 * fs)).exp();

        Self {
            config,
            current_gain_db: 0.0,
            noise_floor_db: -72.0,
            speech_onset_seen: false,
            silence_hold_samples: 0,
            max_hold_samples,
            rise_coeff,
            fall_coeff,
            subframe_samples,
        }
    }

    /// Returns the instantaneous applied gain in decibels.
    pub const fn current_gain_db(&self) -> f32 {
        self.current_gain_db
    }

    /// Returns the estimated background noise floor in dBFS.
    pub const fn noise_floor_db(&self) -> f32 {
        self.noise_floor_db
    }

    /// Applies speech-gated adaptive gain to `samples` in place and returns post-AGC RMS level.
    pub fn process_in_place(&mut self, samples: &mut [f32]) -> Decibels {
        if samples.is_empty() {
            return Decibels::SILENCE_FLOOR;
        }

        for chunk in samples.chunks_mut(self.subframe_samples) {
            let rms = compute_rms(chunk);
            let frame_db = Decibels::from_rms(rms).as_f32();
            let is_speech = frame_db > self.config.noise_gate_dbfs;

            let target_gain_db = if is_speech {
                self.silence_hold_samples = 0;
                let desired = if frame_db < self.config.target_dbfs {
                    let raw_boost = (self.config.target_dbfs - frame_db)
                        .min(self.config.max_boost_db);
                    let noise_headroom =
                        (self.config.noise_gate_dbfs - self.noise_floor_db).max(0.0);
                    raw_boost.min(noise_headroom)
                } else if frame_db > self.config.loud_threshold_dbfs {
                    -((frame_db - self.config.loud_threshold_dbfs).min(self.config.max_cut_db))
                } else {
                    0.0
                };

                let snapped = if desired.abs() < 0.5 { 0.0 } else { desired };
                if !self.speech_onset_seen {
                    self.speech_onset_seen = true;
                    self.current_gain_db = snapped;
                }
                snapped
            } else {
                if frame_db > -90.0 {
                    if frame_db < self.noise_floor_db {
                        self.noise_floor_db = 0.80 * self.noise_floor_db + 0.20 * frame_db;
                    } else {
                        self.noise_floor_db = 0.96 * self.noise_floor_db + 0.04 * frame_db;
                    }
                }
                self.silence_hold_samples =
                    self.silence_hold_samples.saturating_add(chunk.len());
                if self.silence_hold_samples <= self.max_hold_samples && self.speech_onset_seen {
                    self.current_gain_db
                } else {
                    0.0
                }
            };

            for sample in chunk.iter_mut() {
                let coeff = if target_gain_db > self.current_gain_db {
                    self.rise_coeff
                } else {
                    self.fall_coeff
                };
                self.current_gain_db =
                    coeff * self.current_gain_db + (1.0 - coeff) * target_gain_db;
                let linear_gain = db_to_linear(self.current_gain_db);
                *sample *= linear_gain;
            }
        }

        Decibels::from_rms(compute_rms(samples))
    }

    /// Resets AGC tracking state.
    pub fn reset(&mut self) {
        self.current_gain_db = 0.0;
        self.noise_floor_db = -72.0;
        self.speech_onset_seen = false;
        self.silence_hold_samples = 0;
    }
}

/// Zero-lookahead `-1 dBFS` soft-knee peak limiter with `50 ms` exponential release.
#[derive(Debug, Clone)]
pub struct SoftKneeLimiter {
    ceiling_linear: f32,
    knee_start_linear: f32,
    release_coeff: f32,
    envelope_gain: f32,
}

impl SoftKneeLimiter {
    /// Creates a soft-knee peak limiter with `ceiling_dbfs` (nominally `-1.0 dBFS`).
    pub fn new(sample_rate: SampleRateHz, ceiling_dbfs: f32) -> Self {
        let fs = sample_rate.as_u32() as f32;
        let ceiling_linear = db_to_linear(ceiling_dbfs);
        let knee_start_linear = db_to_linear(ceiling_dbfs - 3.0);
        let release_coeff = (-1.0 / (0.050 * fs)).exp();
        Self {
            ceiling_linear,
            knee_start_linear,
            release_coeff,
            envelope_gain: 1.0,
        }
    }

    /// Returns the linear peak ceiling (`0.89125` at `-1.0 dBFS`).
    pub const fn ceiling_linear(&self) -> f32 {
        self.ceiling_linear
    }

    /// Limits `samples` in place, guaranteeing `|sample| <= ceiling_linear()`.
    pub fn process_in_place(&mut self, samples: &mut [f32]) {
        let head = (self.ceiling_linear - self.knee_start_linear).max(1.0e-5);
        for sample in samples.iter_mut() {
            let x = if sample.is_finite() { *sample } else { 0.0 };
            let abs_x = x.abs();
            let needed_gain = if abs_x <= self.knee_start_linear {
                1.0
            } else {
                let compressed =
                    self.knee_start_linear + head * ((abs_x - self.knee_start_linear) / head).tanh();
                (compressed / abs_x).min(1.0)
            };

            if needed_gain < self.envelope_gain {
                self.envelope_gain = needed_gain;
            } else {
                self.envelope_gain =
                    self.release_coeff * self.envelope_gain + (1.0 - self.release_coeff) * needed_gain;
            }

            let y = x * self.envelope_gain;
            *sample = y.clamp(-self.ceiling_linear, self.ceiling_linear);
        }
    }

    /// Resets gain reduction envelope back to unity.
    pub fn reset(&mut self) {
        self.envelope_gain = 1.0;
    }
}

/// Complete Voxt-grade conditioning chain: 80 Hz 4th-order Butterworth HPF ->
/// Speech-Gated `-23 dBFS` AGC -> `-1 dBFS` Soft-Knee Peak Limiter.
#[derive(Debug, Clone)]
pub struct VoxtConditioningChain {
    pub hpf: ButterworthHpf80Hz,
    pub agc: SpeechGatedAgc,
    pub limiter: SoftKneeLimiter,
}

impl VoxtConditioningChain {
    /// Creates the default 16 kHz conditioning chain (`80 Hz` HPF, `-23 dBFS` AGC, `-1 dBFS` limiter).
    pub fn new(sample_rate: SampleRateHz) -> Self {
        Self {
            hpf: ButterworthHpf80Hz::new(sample_rate),
            agc: SpeechGatedAgc::new(sample_rate, AgcConfig::default()),
            limiter: SoftKneeLimiter::new(sample_rate, -1.0),
        }
    }

    /// Conditions `samples` in place and returns the conditioned RMS level in `dBFS`.
    pub fn process_in_place(&mut self, samples: &mut [f32]) -> Decibels {
        self.hpf.process_in_place(samples);
        self.agc.process_in_place(samples);
        self.limiter.process_in_place(samples);
        Decibels::from_rms(compute_rms(samples))
    }

    /// Resets all filter and gain envelopes.
    pub fn reset(&mut self) {
        self.hpf.reset();
        self.agc.reset();
        self.limiter.reset();
    }
}

/// Computes root-mean-square linear amplitude of `samples`.
pub fn compute_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0_f64;
    for &s in samples {
        if s.is_finite() {
            let v = s as f64;
            sum_sq += v * v;
        }
    }
    ((sum_sq / (samples.len() as f64)).sqrt()) as f32
}

#[inline]
fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db * 0.05)
}
