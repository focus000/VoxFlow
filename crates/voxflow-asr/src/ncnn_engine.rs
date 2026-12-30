use std::time::Instant;

use voxflow_hw::{auto_profile, ModelBundlePaths, RuntimeProfile};
use voxflow_ncnn_sys::{
    ExecOptions, SafeQwen3Asr, SafeSenseVoice, SafeSileroVad, SafeZipformer, VF_LANG_AUTO,
};
use voxflow_types::{
    AsrModelSelection, LexiconEntry, Millis, RawTranscript, SampleRateHz, SpeechEngine, VoxError,
    VoxResult,
};

use crate::guards::{is_speech_free, verify_and_trim_echo, DEFAULT_SPEECH_FREE_FLOOR};

fn resample_linear_to_16k(pcm: &[f32], src_rate: SampleRateHz) -> Vec<f32> {
    if pcm.is_empty() {
        return Vec::new();
    }
    let src_hz = src_rate.as_u32();
    if src_hz == 16_000 {
        return pcm.to_vec();
    }
    let ratio = 16_000.0_f64 / f64::from(src_hz);
    let out_len = ((pcm.len() as f64) * ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = (i as f64) / ratio;
        let idx0 = (src_pos as usize).min(pcm.len() - 1);
        let idx1 = (idx0 + 1).min(pcm.len() - 1);
        let frac = (src_pos - idx0 as f64) as f32;
        out.push(pcm[idx0] * (1.0 - frac) + pcm[idx1] * frac);
    }
    out
}

/// Dual-path `Tencent/ncnn` neural speech engine combining:
/// - **Stage 0**: `Silero VAD` pre-ASR `speechFree` hallucination filter (`< 0.15 ms/frame`).
/// - **Path A**: `StreamingZipformer` live partial ghost-text preview + Aho-Corasick hotword biasing.
/// - **Path B**: `SenseVoiceSmall-INT8` non-autoregressive SANM+CTC or `Qwen3-ASR` (`0.6B`/`1.7B`) multimodal final utterance pass.
pub struct NcnnSpeechEngine {
    profile: RuntimeProfile,
    bundle_paths: Option<ModelBundlePaths>,
    model_selection: AsrModelSelection,
    vad_guard: SafeSileroVad,
    zipformer: Option<SafeZipformer>,
    sense_voice: Option<SafeSenseVoice>,
    qwen3_asr_0_6b: Option<SafeQwen3Asr>,
    qwen3_asr_1_7b: Option<SafeQwen3Asr>,
    active_lexicon: Vec<LexiconEntry>,
    utterance_pcm_16k: Vec<f32>,
    vad_cursor: usize,
    first_speech_sample: Option<usize>,
    last_speech_end_sample: usize,
    max_speech_prob: f32,
    speech_free_floor: f32,
    last_partial_text: String,
    language_id: i32,
    use_itn: bool,
}

impl NcnnSpeechEngine {
    /// Silently auto-profiles host hardware, discovers local `models/`, and initializes both
    /// `StreamingZipformer` (Path A) and `SenseVoiceSmall-INT8` (Path B).
    pub fn auto_new() -> VoxResult<Self> {
        let (_, profile) = auto_profile()?;
        Self::from_profile(profile)
    }

    /// Initializes the dual-path engine using auto-discovered model bundles for `profile`.
    pub fn from_profile(profile: RuntimeProfile) -> VoxResult<Self> {
        let paths = ModelBundlePaths::auto_discover(&profile)?;
        Self::from_bundle(profile, &paths)
    }

    /// Initializes the dual-path engine from explicit [`ModelBundlePaths`].
    pub fn from_bundle(profile: RuntimeProfile, paths: &ModelBundlePaths) -> VoxResult<Self> {
        let stream_opt = ExecOptions::for_streaming(&profile);
        let batch_opt = ExecOptions::for_batch_final(&profile);
        let mut vad_opt = stream_opt;
        vad_opt.num_threads = 1;

        let vad_guard =
            SafeSileroVad::load(&paths.silero_vad_param, &paths.silero_vad_bin, vad_opt)?;

        let zipformer = if paths.zipformer_encoder_bin.is_file()
            && paths.zipformer_decoder_bin.is_file()
            && paths.zipformer_joiner_bin.is_file()
        {
            Some(SafeZipformer::load(
                &paths.zipformer_encoder_param,
                &paths.zipformer_encoder_bin,
                &paths.zipformer_decoder_param,
                &paths.zipformer_decoder_bin,
                &paths.zipformer_joiner_param,
                &paths.zipformer_joiner_bin,
                &paths.zipformer_tokens,
                4,
                stream_opt,
            )?)
        } else {
            None
        };

        let use_zipformer_as_final = profile.final_model_id.starts_with("streaming-zipformer");
        let sense_voice = if use_zipformer_as_final || !paths.sense_voice_bin.is_file() {
            None
        } else {
            Some(SafeSenseVoice::load(
                &paths.sense_voice_param,
                &paths.sense_voice_bin,
                &paths.sense_voice_tokens,
                batch_opt,
            )?)
        };

        let mut qwen3_asr_0_6b = None;
        let mut qwen3_asr_1_7b = None;
        if zipformer.is_none() && sense_voice.is_none() {
            if paths.has_qwen3_asr_0_6b() {
                qwen3_asr_0_6b = Some(SafeQwen3Asr::load(&paths.qwen3_asr_0_6b_dir(), batch_opt)?);
            } else if paths.has_qwen3_asr_1_7b() {
                qwen3_asr_1_7b = Some(SafeQwen3Asr::load(&paths.qwen3_asr_1_7b_dir(), batch_opt)?);
            } else {
                return Err(VoxError::ModelLoad {
                    model_id: "voxflow-asr-bundle".to_owned(),
                    detail: format!(
                        "no ASR model bundle found under {}",
                        paths.models_root.display()
                    ),
                });
            }
        }

        Ok(Self {
            profile,
            bundle_paths: Some(paths.clone()),
            model_selection: AsrModelSelection::Auto,
            vad_guard,
            zipformer,
            sense_voice,
            qwen3_asr_0_6b,
            qwen3_asr_1_7b,
            active_lexicon: Vec::new(),
            utterance_pcm_16k: Vec::with_capacity(16_000 * 15),
            vad_cursor: 0,
            first_speech_sample: None,
            last_speech_end_sample: 0,
            max_speech_prob: 0.0,
            speech_free_floor: DEFAULT_SPEECH_FREE_FLOOR,
            last_partial_text: String::new(),
            language_id: VF_LANG_AUTO,
            use_itn: true,
        })
    }

    /// Initializes a Path-B-only (`SenseVoiceSmall-INT8` + `Silero VAD`) engine instance.
    pub fn sense_voice_only(profile: RuntimeProfile, paths: &ModelBundlePaths) -> VoxResult<Self> {
        let batch_opt = ExecOptions::for_batch_final(&profile);
        let mut vad_opt = ExecOptions::for_streaming(&profile);
        vad_opt.num_threads = batch_opt.num_threads;

        let vad_guard =
            SafeSileroVad::load(&paths.silero_vad_param, &paths.silero_vad_bin, vad_opt)?;
        let sense_voice = Some(SafeSenseVoice::load(
            &paths.sense_voice_param,
            &paths.sense_voice_bin,
            &paths.sense_voice_tokens,
            batch_opt,
        )?);

        Ok(Self {
            profile,
            bundle_paths: Some(paths.clone()),
            model_selection: AsrModelSelection::NcnnSenseVoiceInt8,
            vad_guard,
            zipformer: None,
            sense_voice,
            qwen3_asr_0_6b: None,
            qwen3_asr_1_7b: None,
            active_lexicon: Vec::new(),
            utterance_pcm_16k: Vec::with_capacity(16_000 * 15),
            vad_cursor: 0,
            first_speech_sample: None,
            last_speech_end_sample: 0,
            max_speech_prob: 0.0,
            speech_free_floor: DEFAULT_SPEECH_FREE_FLOOR,
            last_partial_text: String::new(),
            language_id: VF_LANG_AUTO,
            use_itn: true,
        })
    }

    /// Initializes a Path-A-only (`StreamingZipformer` + `Silero VAD`) engine instance.
    pub fn zipformer_only(profile: RuntimeProfile, paths: &ModelBundlePaths) -> VoxResult<Self> {
        let stream_opt = ExecOptions::for_streaming(&profile);
        let mut vad_opt = stream_opt;
        vad_opt.num_threads = 1;

        let vad_guard =
            SafeSileroVad::load(&paths.silero_vad_param, &paths.silero_vad_bin, vad_opt)?;
        let zipformer = Some(SafeZipformer::load(
            &paths.zipformer_encoder_param,
            &paths.zipformer_encoder_bin,
            &paths.zipformer_decoder_param,
            &paths.zipformer_decoder_bin,
            &paths.zipformer_joiner_param,
            &paths.zipformer_joiner_bin,
            &paths.zipformer_tokens,
            4,
            stream_opt,
        )?);

        Ok(Self {
            profile,
            bundle_paths: Some(paths.clone()),
            model_selection: AsrModelSelection::NcnnZipformerBilingual,
            vad_guard,
            zipformer,
            sense_voice: None,
            qwen3_asr_0_6b: None,
            qwen3_asr_1_7b: None,
            active_lexicon: Vec::new(),
            utterance_pcm_16k: Vec::with_capacity(16_000 * 15),
            vad_cursor: 0,
            first_speech_sample: None,
            last_speech_end_sample: 0,
            max_speech_prob: 0.0,
            speech_free_floor: DEFAULT_SPEECH_FREE_FLOOR,
            last_partial_text: String::new(),
            language_id: VF_LANG_AUTO,
            use_itn: true,
        })
    }

    /// Returns the active [`RuntimeProfile`] governing thread counts and Vulkan/SIMD dispatch.
    pub const fn runtime_profile(&self) -> &RuntimeProfile {
        &self.profile
    }

    /// Overrides the `speechFree` non-speech VAD probability floor (default `0.20`).
    #[must_use]
    pub fn with_speech_free_floor(mut self, floor: f32) -> Self {
        self.speech_free_floor = floor.clamp(0.0, 0.95);
        self
    }

    /// Sets the SenseVoice language prompt ID (`VF_LANG_AUTO = 0` by default).
    pub fn set_language_id(&mut self, language_id: i32) {
        self.language_id = language_id;
    }

    /// Returns the active [`AsrModelSelection`] routing policy.
    pub const fn model_selection(&self) -> AsrModelSelection {
        self.model_selection
    }

    /// Switches the active recognizer routing policy at runtime, lazy-loading missing `ncnn` weights from `bundle_paths` when needed.
    pub fn set_model_selection(&mut self, selection: AsrModelSelection) -> VoxResult<()> {
        match selection {
            AsrModelSelection::Auto
            | AsrModelSelection::CoreMlSenseVoiceAne
            | AsrModelSelection::AppleOnDeviceSpeech => {
                if self.zipformer.is_none() {
                    if let Some(paths) = &self.bundle_paths {
                        if paths.zipformer_encoder_bin.is_file() {
                            self.ensure_zipformer_loaded()?;
                        }
                    }
                }
                if self.sense_voice.is_none()
                    && !self
                        .profile
                        .final_model_id
                        .starts_with("streaming-zipformer")
                {
                    if let Some(paths) = &self.bundle_paths {
                        if paths.sense_voice_bin.is_file() {
                            self.ensure_sense_voice_loaded()?;
                        }
                    }
                }
            }
            AsrModelSelection::NcnnSenseVoiceInt8 => {
                self.ensure_sense_voice_loaded()?;
            }
            AsrModelSelection::NcnnZipformerBilingual => {
                self.ensure_zipformer_loaded()?;
            }
            AsrModelSelection::NcnnQwen3Asr0_6bInt8 => {
                self.ensure_qwen3_asr_0_6b_loaded()?;
                if self.zipformer.is_none() {
                    if let Some(paths) = &self.bundle_paths {
                        if paths.zipformer_encoder_bin.is_file() {
                            let _ = self.ensure_zipformer_loaded();
                        }
                    }
                }
            }
            AsrModelSelection::NcnnQwen3Asr1_7bInt8 => {
                self.ensure_qwen3_asr_1_7b_loaded()?;
                if self.zipformer.is_none() {
                    if let Some(paths) = &self.bundle_paths {
                        if paths.zipformer_encoder_bin.is_file() {
                            let _ = self.ensure_zipformer_loaded();
                        }
                    }
                }
            }
        }
        self.model_selection = selection;
        Ok(())
    }

    fn ensure_qwen3_asr_0_6b_loaded(&mut self) -> VoxResult<()> {
        if self.qwen3_asr_0_6b.is_some() {
            return Ok(());
        }
        let paths = self.bundle_paths.as_ref().ok_or_else(|| VoxError::ModelLoad {
            model_id: "qwen3-asr-0.6b-int8".to_owned(),
            detail: "no ModelBundlePaths stored for lazy Qwen3-ASR-0.6B-INT8 load".to_owned(),
        })?;
        let dir = paths.qwen3_asr_0_6b_dir();
        if !ModelBundlePaths::is_valid_qwen3_asr_dir(&dir) {
            return Err(VoxError::ModelLoad {
                model_id: "qwen3-asr-0.6b-int8".to_owned(),
                detail: format!(
                    "Qwen3-ASR-0.6B-INT8 bundle missing in {} (run ./scripts/fetch-models.sh --extra qwen3-asr-0.6b-int8)",
                    dir.display()
                ),
            });
        }
        let mut opt = ExecOptions::for_batch_final(&self.profile);
        opt.use_vulkan_compute = false;
        self.qwen3_asr_0_6b = Some(SafeQwen3Asr::load(&dir, opt)?);
        Ok(())
    }

    fn ensure_qwen3_asr_1_7b_loaded(&mut self) -> VoxResult<()> {
        if self.qwen3_asr_1_7b.is_some() {
            return Ok(());
        }
        let paths = self.bundle_paths.as_ref().ok_or_else(|| VoxError::ModelLoad {
            model_id: "qwen3-asr-1.7b-int8".to_owned(),
            detail: "no ModelBundlePaths stored for lazy Qwen3-ASR-1.7B-INT8 load".to_owned(),
        })?;
        let dir = paths.qwen3_asr_1_7b_dir();
        if !ModelBundlePaths::is_valid_qwen3_asr_dir(&dir) {
            return Err(VoxError::ModelLoad {
                model_id: "qwen3-asr-1.7b-int8".to_owned(),
                detail: format!(
                    "Qwen3-ASR-1.7B-INT8 bundle missing in {} (run ./scripts/fetch-models.sh --extra qwen3-asr-1.7b-int8)",
                    dir.display()
                ),
            });
        }
        let mut opt = ExecOptions::for_batch_final(&self.profile);
        opt.use_vulkan_compute = false;
        self.qwen3_asr_1_7b = Some(SafeQwen3Asr::load(&dir, opt)?);
        Ok(())
    }

    fn ensure_sense_voice_loaded(&mut self) -> VoxResult<()> {
        if self.sense_voice.is_some() {
            return Ok(());
        }
        let paths = self.bundle_paths.as_ref().ok_or_else(|| VoxError::ModelLoad {
            model_id: "sense-voice-int8".to_owned(),
            detail: "no ModelBundlePaths stored for lazy SenseVoiceSmall-INT8 load".to_owned(),
        })?;
        let batch_opt = ExecOptions::for_batch_final(&self.profile);
        let sv = SafeSenseVoice::load(
            &paths.sense_voice_param,
            &paths.sense_voice_bin,
            &paths.sense_voice_tokens,
            batch_opt,
        )?;
        self.sense_voice = Some(sv);
        Ok(())
    }

    fn ensure_zipformer_loaded(&mut self) -> VoxResult<()> {
        if self.zipformer.is_some() {
            return Ok(());
        }
        let paths = self.bundle_paths.as_ref().ok_or_else(|| VoxError::ModelLoad {
            model_id: "streaming-zipformer".to_owned(),
            detail: "no ModelBundlePaths stored for lazy StreamingZipformer load".to_owned(),
        })?;
        let stream_opt = ExecOptions::for_streaming(&self.profile);
        let mut zf = SafeZipformer::load(
            &paths.zipformer_encoder_param,
            &paths.zipformer_encoder_bin,
            &paths.zipformer_decoder_param,
            &paths.zipformer_decoder_bin,
            &paths.zipformer_joiner_param,
            &paths.zipformer_joiner_bin,
            &paths.zipformer_tokens,
            4,
            stream_opt,
        )?;
        if !self.active_lexicon.is_empty() {
            let pairs = Self::build_hotword_pairs(&self.active_lexicon);
            zf.set_hotwords(&pairs)?;
        }
        if !self.utterance_pcm_16k.is_empty() {
            let _ = zf.push_audio(&self.utterance_pcm_16k, 16_000)?;
        }
        self.zipformer = Some(zf);
        Ok(())
    }

    fn build_hotword_pairs(entries: &[LexiconEntry]) -> Vec<(String, f32)> {
        let mut pairs = Vec::new();
        for entry in entries {
            let score = if entry.boost_score > 0.0 {
                entry.boost_score
            } else {
                2.0
            };
            let c = entry.canonical.trim();
            if !c.is_empty() {
                pairs.push((c.to_owned(), score));
            }
            for alias in &entry.aliases {
                let a = alias.trim();
                if !a.is_empty() {
                    pairs.push((a.to_owned(), score));
                }
            }
        }
        pairs
    }

    /// Returns the peak Silero VAD speech probability observed in the active utterance buffer so far.
    pub const fn max_observed_speech_probability(&self) -> f32 {
        self.max_speech_prob
    }

    fn advance_vad_guard(&mut self, flush_partial_tail: bool) -> VoxResult<()> {
        while self.vad_cursor + 512 <= self.utterance_pcm_16k.len() {
            let start = self.vad_cursor;
            let end = start + 512;
            let prob = self.vad_guard.process_frame(&self.utterance_pcm_16k[start..end])?;
            if prob > self.max_speech_prob {
                self.max_speech_prob = prob;
            }
            if prob >= self.speech_free_floor {
                if self.first_speech_sample.is_none() {
                    self.first_speech_sample = Some(start);
                }
                self.last_speech_end_sample = end;
            }
            self.vad_cursor = end;
        }

        if flush_partial_tail && self.vad_cursor < self.utterance_pcm_16k.len() {
            let start = self.vad_cursor;
            let mut padded = [0.0_f32; 512];
            let rem = &self.utterance_pcm_16k[start..];
            padded[..rem.len()].copy_from_slice(rem);
            let prob = self.vad_guard.process_frame(&padded)?;
            if prob > self.max_speech_prob {
                self.max_speech_prob = prob;
            }
            if prob >= self.speech_free_floor {
                if self.first_speech_sample.is_none() {
                    self.first_speech_sample = Some(start);
                }
                self.last_speech_end_sample = self.utterance_pcm_16k.len();
            }
            self.vad_cursor = self.utterance_pcm_16k.len();
        }
        Ok(())
    }

    fn clear_utterance_buffers(&mut self) -> VoxResult<()> {
        self.utterance_pcm_16k.clear();
        self.vad_cursor = 0;
        self.first_speech_sample = None;
        self.last_speech_end_sample = 0;
        self.max_speech_prob = 0.0;
        self.last_partial_text.clear();
        self.vad_guard.reset()?;
        Ok(())
    }
}

impl SpeechEngine for NcnnSpeechEngine {
    fn set_hotwords(&mut self, entries: &[LexiconEntry]) -> VoxResult<()> {
        self.active_lexicon = entries.to_vec();
        if let Some(zf) = &mut self.zipformer {
            let pairs = Self::build_hotword_pairs(entries);
            zf.set_hotwords(&pairs)?;
        }
        Ok(())
    }

    fn reset_stream(&mut self) -> VoxResult<()> {
        self.clear_utterance_buffers()?;
        if let Some(zf) = &mut self.zipformer {
            zf.reset()?;
        }
        Ok(())
    }

    fn push_audio(
        &mut self,
        pcm_f32: &[f32],
        sample_rate: SampleRateHz,
    ) -> VoxResult<Option<RawTranscript>> {
        if pcm_f32.is_empty() {
            return Ok(None);
        }

        if sample_rate == SampleRateHz::PCM_16KHZ {
            self.utterance_pcm_16k.extend_from_slice(pcm_f32);
        } else {
            let resampled = resample_linear_to_16k(pcm_f32, sample_rate);
            self.utterance_pcm_16k.extend_from_slice(&resampled);
        }

        self.advance_vad_guard(false)?;

        let audio_duration =
            Millis::new((self.utterance_pcm_16k.len() as u64).saturating_mul(1_000) / 16_000);

        let Some(zf) = &mut self.zipformer else {
            return Ok(None);
        };

        let t0 = Instant::now();
        let (updated, partial) = zf.push_audio(pcm_f32, sample_rate.as_u32())?;
        let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);

        if !updated
            || partial.text.is_empty()
            || partial.text == self.last_partial_text
            || is_speech_free(self.max_speech_prob, self.speech_free_floor)
        {
            return Ok(None);
        }

        self.last_partial_text = partial.text.clone();
        Ok(Some(RawTranscript {
            text: partial.text,
            tokens: partial.tokens,
            detected_language: partial.detected_language,
            audio_duration,
            decode_latency,
            is_final: false,
        }))
    }

    fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
        let t0 = Instant::now();
        self.advance_vad_guard(true)?;

        let audio_duration =
            Millis::new((self.utterance_pcm_16k.len() as u64).saturating_mul(1_000) / 16_000);

        if self.utterance_pcm_16k.is_empty()
            || is_speech_free(self.max_speech_prob, self.speech_free_floor)
        {
            if let Some(zf) = &mut self.zipformer {
                zf.reset()?;
            }
            self.clear_utterance_buffers()?;
            let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);
            return Ok(RawTranscript {
                text: String::new(),
                tokens: Vec::new(),
                detected_language: None,
                audio_duration,
                decode_latency,
                is_final: true,
            });
        }

        let onset_pad_samples = 6_400usize;
        let offset_pad_samples = 8_000usize;
        let trim_start = self
            .first_speech_sample
            .unwrap_or(0)
            .saturating_sub(onset_pad_samples);
        let trim_end = if self.last_speech_end_sample > trim_start {
            (self.last_speech_end_sample + offset_pad_samples).min(self.utterance_pcm_16k.len())
        } else {
            self.utterance_pcm_16k.len()
        };

        let prefer_zipformer_final =
            matches!(self.model_selection, AsrModelSelection::NcnnZipformerBilingual);
        let use_qwen3_0_6b = matches!(self.model_selection, AsrModelSelection::NcnnQwen3Asr0_6bInt8)
            || (matches!(self.model_selection, AsrModelSelection::Auto)
                && self.sense_voice.is_none()
                && self.zipformer.is_none()
                && self.qwen3_asr_0_6b.is_some());
        let use_qwen3_1_7b = matches!(self.model_selection, AsrModelSelection::NcnnQwen3Asr1_7bInt8)
            || (matches!(self.model_selection, AsrModelSelection::Auto)
                && self.sense_voice.is_none()
                && self.zipformer.is_none()
                && self.qwen3_asr_0_6b.is_none()
                && self.qwen3_asr_1_7b.is_some());

        let mut decoded = if use_qwen3_0_6b {
            let qa = self
                .qwen3_asr_0_6b
                .as_mut()
                .ok_or_else(|| VoxError::Inference {
                    stage: "finish_utterance",
                    detail: "Qwen3-ASR-0.6B-INT8 selected without loaded weights".to_owned(),
                })?;
            if let Some(zf) = &mut self.zipformer {
                zf.reset()?;
            }
            let mut tx = qa.decode(&self.utterance_pcm_16k[trim_start..trim_end], 16_000, 192)?;
            if !self.active_lexicon.is_empty() && !tx.text.is_empty() {
                let unbiased_confirmation = tx.text.clone();
                tx.text = verify_and_trim_echo(&tx.text, &self.active_lexicon, || {
                    Some(unbiased_confirmation)
                });
            }
            tx
        } else if use_qwen3_1_7b {
            let qa = self
                .qwen3_asr_1_7b
                .as_mut()
                .ok_or_else(|| VoxError::Inference {
                    stage: "finish_utterance",
                    detail: "Qwen3-ASR-1.7B-INT8 selected without loaded weights".to_owned(),
                })?;
            if let Some(zf) = &mut self.zipformer {
                zf.reset()?;
            }
            let mut tx = qa.decode(&self.utterance_pcm_16k[trim_start..trim_end], 16_000, 192)?;
            if !self.active_lexicon.is_empty() && !tx.text.is_empty() {
                let unbiased_confirmation = tx.text.clone();
                tx.text = verify_and_trim_echo(&tx.text, &self.active_lexicon, || {
                    Some(unbiased_confirmation)
                });
            }
            tx
        } else if !prefer_zipformer_final && self.sense_voice.is_some() {
            let sv = self.sense_voice.as_mut().expect("checked is_some");
            if let Some(zf) = &mut self.zipformer {
                zf.reset()?;
            }
            let offset_ms = (trim_start as u64).saturating_mul(1_000) / 16_000;
            let mut tx = sv.decode(
                &self.utterance_pcm_16k[trim_start..trim_end],
                16_000,
                self.language_id,
                self.use_itn,
            )?;
            if offset_ms > 0 {
                let delta = Millis::new(offset_ms);
                for span in &mut tx.tokens {
                    span.start_ms = span.start_ms.saturating_add(delta);
                    span.end_ms = span.end_ms.saturating_add(delta);
                }
            }
            tx
        } else if let Some(zf) = &mut self.zipformer {
            let mut res = zf.finish()?;
            if !self.active_lexicon.is_empty() && !res.text.is_empty() {
                let pcm_ref = &self.utterance_pcm_16k;
                res.text = verify_and_trim_echo(&res.text, &self.active_lexicon, || {
                    zf.decode_full(pcm_ref, 16_000, false).ok().map(|u| u.text)
                });
            }
            zf.reset()?;
            res
        } else {
            return Err(VoxError::Inference {
                stage: "finish_utterance",
                detail: "no final or streaming ASR model loaded".to_owned(),
            });
        };

        let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);
        self.clear_utterance_buffers()?;

        Ok(RawTranscript {
            text: std::mem::take(&mut decoded.text),
            tokens: std::mem::take(&mut decoded.tokens),
            detected_language: decoded.detected_language.take(),
            audio_duration,
            decode_latency,
            is_final: true,
        })
    }
}
