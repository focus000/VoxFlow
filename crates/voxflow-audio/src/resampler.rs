use core::f64::consts::PI;
use voxflow_types::{SampleRateHz, VoxError, VoxResult};

const PHASES: usize = 128;
const TAPS_PER_PHASE: usize = 24;
const HALF_TAPS: usize = TAPS_PER_PHASE / 2;

/// Polyphase windowed-sinc resampler converting arbitrary single/multi-channel PCM
/// streams (such as 44.1 kHz or 48 kHz mono/stereo) into 16 kHz mono `f32`.
pub struct PolyphaseResampler {
    input_rate: SampleRateHz,
    output_rate: SampleRateHz,
    channels: usize,
    step: f64,
    phase_pos: f64,
    coeffs: Box<[[f32; TAPS_PER_PHASE]; PHASES]>,
    history: [f32; TAPS_PER_PHASE],
    mono_scratch: Vec<f32>,
    primed: bool,
}

impl PolyphaseResampler {
    /// Constructs a precomputed polyphase sinc filterbank for `input_rate -> output_rate`.
    pub fn try_new(
        input_rate: SampleRateHz,
        channels: u16,
        output_rate: SampleRateHz,
    ) -> VoxResult<Self> {
        if channels == 0 {
            return Err(VoxError::InvalidValue {
                field: "channels",
                reason: "audio channel count must be >= 1".to_owned(),
            });
        }
        let step = input_rate.as_u32() as f64 / output_rate.as_u32() as f64;
        let ratio = (output_rate.as_u32() as f64 / input_rate.as_u32() as f64).min(1.0);
        let cutoff = 0.46 * ratio;

        let mut coeffs = Box::new([[0.0_f32; TAPS_PER_PHASE]; PHASES]);
        let total_window = TAPS_PER_PHASE as f64;

        for (phase_idx, phase_row) in coeffs.iter_mut().enumerate() {
            let frac = phase_idx as f64 / PHASES as f64;
            let mut dc_sum = 0.0_f64;
            let mut raw_taps = [0.0_f64; TAPS_PER_PHASE];

            for (tap_idx, raw_tap) in raw_taps.iter_mut().enumerate() {
                let rel = (tap_idx as f64 - (HALF_TAPS as f64 - 1.0)) - frac;
                let win_pos = ((rel + HALF_TAPS as f64) / total_window).clamp(0.0, 1.0);
                let window = blackman_harris_4term(win_pos);
                let x = 2.0 * cutoff * rel;
                let sinc_val = if x.abs() < 1.0e-11 {
                    1.0
                } else {
                    (PI * x).sin() / (PI * x)
                };
                let coeff = 2.0 * cutoff * sinc_val * window;
                *raw_tap = coeff;
                dc_sum += coeff;
            }

            let inv_sum = if dc_sum.abs() > 1.0e-12 {
                1.0 / dc_sum
            } else {
                1.0
            };
            for (dst, &src) in phase_row.iter_mut().zip(raw_taps.iter()) {
                *dst = (src * inv_sum) as f32;
            }
        }

        Ok(Self {
            input_rate,
            output_rate,
            channels: channels as usize,
            step,
            phase_pos: 0.0,
            coeffs,
            history: [0.0; TAPS_PER_PHASE],
            mono_scratch: Vec::with_capacity(4096),
            primed: false,
        })
    }

    /// Resets filter history and fractional phase accumulator.
    pub fn reset(&mut self) {
        self.phase_pos = 0.0;
        self.history = [0.0; TAPS_PER_PHASE];
        self.primed = false;
    }

    /// Returns the input device sample rate.
    pub const fn input_rate(&self) -> SampleRateHz {
        self.input_rate
    }

    /// Returns the target output sample rate.
    pub const fn output_rate(&self) -> SampleRateHz {
        self.output_rate
    }

    /// Downmixes interleaved `input` frames to mono and appends resampled `output_rate`
    /// mono frames into `out`. Reuses internal scratch space after initial reserve.
    pub fn process_interleaved(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let frame_count = input.len() / self.channels;
        if frame_count == 0 {
            return;
        }

        if self.input_rate == self.output_rate && self.channels == 1 {
            out.extend(input.iter().map(|&s| if s.is_finite() { s } else { 0.0 }));
            return;
        }

        let needed_mono = TAPS_PER_PHASE + frame_count;
        if self.mono_scratch.capacity() < needed_mono {
            self.mono_scratch
                .reserve(needed_mono - self.mono_scratch.len());
        }
        self.mono_scratch.clear();
        self.mono_scratch.extend_from_slice(&self.history);

        let inv_ch = 1.0 / (self.channels as f32);
        for frame in input.chunks_exact(self.channels) {
            let mut sum = 0.0_f32;
            for &ch_sample in frame {
                if ch_sample.is_finite() {
                    sum += ch_sample;
                }
            }
            self.mono_scratch.push(sum * inv_ch);
        }

        if !self.primed {
            let first = self.mono_scratch[TAPS_PER_PHASE];
            for h in &mut self.mono_scratch[..TAPS_PER_PHASE] {
                *h = first;
            }
            self.primed = true;
        }

        if self.input_rate == self.output_rate {
            out.extend_from_slice(&self.mono_scratch[TAPS_PER_PHASE..]);
            let tail_start = self.mono_scratch.len() - TAPS_PER_PHASE;
            self.history
                .copy_from_slice(&self.mono_scratch[tail_start..]);
            return;
        }

        let max_start = frame_count as f64;
        let expected_out = ((max_start - self.phase_pos).max(0.0) / self.step).ceil() as usize + 1;
        out.reserve(expected_out);

        let mut pos = self.phase_pos;
        while pos < max_start {
            let base_idx = pos.floor() as usize;
            let frac = pos - (base_idx as f64);
            let scaled_phase = frac * (PHASES as f64);
            let phase_lo = (scaled_phase.floor() as usize).min(PHASES - 1);
            let phase_alpha = (scaled_phase - phase_lo as f64) as f32;

            let window_start = base_idx + 1;
            let samples = &self.mono_scratch[window_start..window_start + TAPS_PER_PHASE];
            let taps_lo = &self.coeffs[phase_lo];

            let mut acc_lo = 0.0_f32;
            for i in 0..TAPS_PER_PHASE {
                acc_lo += samples[i] * taps_lo[i];
            }

            let y = if phase_lo + 1 < PHASES {
                let taps_hi = &self.coeffs[phase_lo + 1];
                let mut acc_hi = 0.0_f32;
                for i in 0..TAPS_PER_PHASE {
                    acc_hi += samples[i] * taps_hi[i];
                }
                acc_lo + phase_alpha * (acc_hi - acc_lo)
            } else {
                acc_lo
            };

            out.push(y);
            pos += self.step;
        }

        self.phase_pos = pos - max_start;
        let tail_start = self.mono_scratch.len() - TAPS_PER_PHASE;
        self.history
            .copy_from_slice(&self.mono_scratch[tail_start..]);
    }
}

fn blackman_harris_4term(t: f64) -> f64 {
    const A0: f64 = 0.35875;
    const A1: f64 = 0.48829;
    const A2: f64 = 0.14128;
    const A3: f64 = 0.01168;
    let w = 2.0 * PI * t;
    A0 - A1 * w.cos() + A2 * (2.0 * w).cos() - A3 * (3.0 * w).cos()
}
