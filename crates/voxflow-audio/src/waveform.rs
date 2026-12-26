use core::f64::consts::PI;
use voxflow_types::{Decibels, SampleRateHz};

/// Number of perceptual frequency bars rendered in the VoxFlow capsule HUD.
pub const WAVEFORM_BAR_COUNT: usize = 9;

const BAND_CENTERS_HZ: [f64; WAVEFORM_BAR_COUNT] = [
    105.0, 185.0, 325.0, 570.0, 1000.0, 1750.0, 3050.0, 5100.0, 7200.0,
];

const BAND_PERCEPTUAL_GAIN_DB: [f32; WAVEFORM_BAR_COUNT] = [
    0.0, 0.5, 1.0, 1.5, 2.0, 3.0, 4.5, 6.0, 7.5,
];

#[derive(Debug, Clone, Copy)]
struct BandpassBiquad {
    b0: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl BandpassBiquad {
    fn new(sample_rate_hz: f64, center_hz: f64, q: f64) -> Self {
        let clamped_fc = center_hz.clamp(40.0, sample_rate_hz * 0.46);
        let w0 = 2.0 * PI * (clamped_fc / sample_rate_hz);
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);

        let b0 = alpha;
        let b2 = -alpha;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;

        let inv_a0 = 1.0 / a0;
        Self {
            b0: b0 * inv_a0,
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
        self.z1 = -self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// Perceptual 9-band (`80 Hz – 8 kHz`) 60/120 Hz critically-damped spring waveform bar
/// analyzer outputting `[f32; 9]` strictly clamped to `[0.0, 1.0]`.
#[derive(Debug, Clone)]
pub struct WaveformBarAnalyzer {
    filters: [BandpassBiquad; WAVEFORM_BAR_COUNT],
    positions: [f32; WAVEFORM_BAR_COUNT],
    velocities: [f32; WAVEFORM_BAR_COUNT],
    targets: [f32; WAVEFORM_BAR_COUNT],
    omega_n: f32,
}

impl WaveformBarAnalyzer {
    /// Creates a 9-band perceptual analyzer tuned for `sample_rate` with a `0.14 s`
    /// critically-damped spring response (`dampingRatio = 1.0`).
    pub fn new(sample_rate: SampleRateHz) -> Self {
        Self::with_response_seconds(sample_rate, 0.14)
    }

    /// Creates a 9-band perceptual analyzer with custom critically-damped `response_secs`.
    pub fn with_response_seconds(sample_rate: SampleRateHz, response_secs: f32) -> Self {
        let fs = sample_rate.as_u32() as f64;
        let filters = core::array::from_fn(|idx| BandpassBiquad::new(fs, BAND_CENTERS_HZ[idx], 1.35));
        let safe_resp = response_secs.max(0.02);
        let omega_n = (2.0 * core::f32::consts::PI) / safe_resp;
        Self {
            filters,
            positions: [0.0; WAVEFORM_BAR_COUNT],
            velocities: [0.0; WAVEFORM_BAR_COUNT],
            targets: [0.0; WAVEFORM_BAR_COUNT],
            omega_n,
        }
    }

    /// Returns the center frequencies (`Hz`) of all 9 perceptual speech bands.
    pub const fn band_centers_hz() -> [f64; WAVEFORM_BAR_COUNT] {
        BAND_CENTERS_HZ
    }

    /// Updates band energy targets from a new PCM chunk and advances the spring by `dt_secs`
    /// (e.g. `1.0 / 60.0` or `1.0 / 120.0`), returning clamped `[0.0, 1.0]` bar heights.
    pub fn analyze_and_step(&mut self, pcm_f32: &[f32], dt_secs: f32) -> [f32; WAVEFORM_BAR_COUNT] {
        self.ingest_pcm(pcm_f32);
        self.step_frame(dt_secs)
    }

    /// Updates the 9 perceptual target bar levels from `pcm_f32` without stepping spring time.
    pub fn ingest_pcm(&mut self, pcm_f32: &[f32]) {
        if pcm_f32.is_empty() {
            self.targets = [0.0; WAVEFORM_BAR_COUNT];
            return;
        }
        let mut sum_sq = [0.0_f64; WAVEFORM_BAR_COUNT];
        for &sample in pcm_f32 {
            let x = if sample.is_finite() {
                sample as f64
            } else {
                0.0
            };
            for band in 0..WAVEFORM_BAR_COUNT {
                let y = self.filters[band].process_sample(x);
                sum_sq[band] += y * y;
            }
        }
        let inv_n = 1.0 / (pcm_f32.len() as f64);
        for band in 0..WAVEFORM_BAR_COUNT {
            let band_rms = (sum_sq[band] * inv_n).sqrt() as f32;
            let raw_db = Decibels::from_rms(band_rms).as_f32();
            let weighted_db = if raw_db <= -60.0 {
                raw_db
            } else {
                (raw_db + BAND_PERCEPTUAL_GAIN_DB[band]).clamp(-96.0, 0.0)
            };
            let db = Decibels::try_new(weighted_db).unwrap_or(Decibels::SILENCE_FLOOR);
            self.targets[band] = db.normalized_meter_level().clamp(0.0, 1.0);
        }
    }

    /// Steps the 9 critically-damped springs by `dt_secs` (`60 Hz` or `120 Hz` tick)
    /// and returns `[f32; 9]` strictly clamped to `[0.0, 1.0]`.
    pub fn step_frame(&mut self, dt_secs: f32) -> [f32; WAVEFORM_BAR_COUNT] {
        let dt = if dt_secs.is_finite() && dt_secs > 0.0 {
            dt_secs.min(0.25)
        } else {
            1.0 / 60.0
        };
        let w = self.omega_n;
        let exp_term = (-w * dt).exp();

        for i in 0..WAVEFORM_BAR_COUNT {
            let target = self.targets[i];
            let d0 = self.positions[i] - target;
            let v0 = self.velocities[i];
            let c = v0 + w * d0;
            let next_pos = target + (d0 + c * dt) * exp_term;
            let next_vel = (v0 - w * c * dt) * exp_term;

            self.positions[i] = next_pos.clamp(0.0, 1.0);
            self.velocities[i] = if next_vel.is_finite() { next_vel } else { 0.0 };
        }

        self.positions
    }

    /// Returns the most recent clamped `[0.0, 1.0]` bar positions.
    pub const fn current_bars(&self) -> [f32; WAVEFORM_BAR_COUNT] {
        self.positions
    }

    /// Resets filter states, velocities, and bar heights to zero.
    pub fn reset(&mut self) {
        for filter in &mut self.filters {
            filter.reset();
        }
        self.positions = [0.0; WAVEFORM_BAR_COUNT];
        self.velocities = [0.0; WAVEFORM_BAR_COUNT];
        self.targets = [0.0; WAVEFORM_BAR_COUNT];
    }
}
