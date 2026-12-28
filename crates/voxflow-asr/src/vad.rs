use std::path::Path;

use voxflow_hw::{auto_profile, ModelBundlePaths, RuntimeProfile};
use voxflow_ncnn_sys::{ExecOptions, SafeSileroVad};
use voxflow_types::{SampleRateHz, VadDecision, VadEngine, VoxResult};

/// Stage-0 `Silero VAD` neural voice activity detector running on `Tencent/ncnn` (`512` samples = `32 ms` @ 16 kHz).
pub struct NcnnSileroVad {
    inner: SafeSileroVad,
    threshold: f32,
    min_speech_frames: u32,
    min_silence_frames: u32,
    triggered: bool,
    consecutive_speech_frames: u32,
    consecutive_silence_frames: u32,
}

impl NcnnSileroVad {
    /// Auto-profiles host hardware and loads `models/silero-vad/silero.ncnn.{param,bin}`.
    pub fn auto_new() -> VoxResult<Self> {
        let (_, profile) = auto_profile()?;
        Self::from_profile(&profile)
    }

    /// Loads Silero VAD using the zero-config model bundle directory for `profile`.
    pub fn from_profile(profile: &RuntimeProfile) -> VoxResult<Self> {
        let paths = ModelBundlePaths::auto_discover(profile)?;
        Self::from_bundle(profile, &paths)
    }

    /// Loads Silero VAD from pre-resolved [`ModelBundlePaths`].
    pub fn from_bundle(profile: &RuntimeProfile, paths: &ModelBundlePaths) -> VoxResult<Self> {
        let mut opt = ExecOptions::for_streaming(profile);
        opt.num_threads = 1;
        Self::from_paths(&paths.silero_vad_param, &paths.silero_vad_bin, opt)
    }

    /// Loads Silero VAD from explicit `.ncnn.param` and `.ncnn.bin` file paths.
    pub fn from_paths(param_path: &Path, bin_path: &Path, opt: ExecOptions) -> VoxResult<Self> {
        let inner = SafeSileroVad::load(param_path, bin_path, opt)?;
        Ok(Self {
            inner,
            threshold: 0.50,
            min_speech_frames: 2,
            min_silence_frames: 14,
            triggered: false,
            consecutive_speech_frames: 0,
            consecutive_silence_frames: 0,
        })
    }

    /// Overrides the active speech probability threshold (default `0.50`).
    #[must_use]
    pub fn with_threshold(mut self, threshold: f32) -> Self {
        self.threshold = threshold.clamp(0.05, 0.95);
        self
    }

    /// Overrides the consecutive 32 ms silence frames required to signal `utterance_ended` (default `14` = `448 ms`).
    #[must_use]
    pub fn with_min_silence_frames(mut self, frames: u32) -> Self {
        self.min_silence_frames = frames.max(1);
        self
    }
}

impl VadEngine for NcnnSileroVad {
    fn sample_rate(&self) -> SampleRateHz {
        SampleRateHz::PCM_16KHZ
    }

    fn frame_samples(&self) -> usize {
        512
    }

    fn reset(&mut self) {
        let _ = self.inner.reset();
        self.triggered = false;
        self.consecutive_speech_frames = 0;
        self.consecutive_silence_frames = 0;
    }

    fn process_frame(&mut self, pcm_f32: &[f32]) -> VoxResult<VadDecision> {
        let prob = self.inner.process_frame(pcm_f32)?;
        let release_threshold = (self.threshold - 0.15).max(0.15);
        let mut utterance_ended = false;

        if prob >= self.threshold {
            self.consecutive_speech_frames = self.consecutive_speech_frames.saturating_add(1);
            self.consecutive_silence_frames = 0;
            if self.consecutive_speech_frames >= self.min_speech_frames {
                self.triggered = true;
            }
        } else if self.triggered && prob >= release_threshold {
            self.consecutive_silence_frames = 0;
        } else {
            self.consecutive_speech_frames = 0;
            if self.triggered {
                self.consecutive_silence_frames = self.consecutive_silence_frames.saturating_add(1);
                if self.consecutive_silence_frames >= self.min_silence_frames {
                    self.triggered = false;
                    self.consecutive_silence_frames = 0;
                    utterance_ended = true;
                }
            }
        }

        let is_speech = prob >= self.threshold || self.triggered;
        Ok(VadDecision {
            is_speech,
            speech_probability: prob,
            utterance_ended,
        })
    }
}
