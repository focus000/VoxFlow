use std::time::Instant;

use voxflow_hw::{auto_profile, ModelBundlePaths, RuntimeProfile};
use voxflow_ncnn_sys::{
    DecodedTranscript, ExecOptions, SafeQwen3Asr, SafeSenseVoice, SafeSileroVad, SafeZipformer,
    VF_LANG_AUTO,
};
use voxflow_types::{
    AsrModelSelection, LexiconEntry, Millis, RawTranscript, SampleRateHz, SpeechEngine, VoxError,
    VoxResult,
};

use crate::guards::{is_speech_free, verify_and_trim_echo, DEFAULT_SPEECH_FREE_FLOOR};
use crate::piece_chunker::{join_transcript_pieces, ReadyAudioPiece, VadPieceAccumulator};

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

/// First-principles non-streaming `Tencent/ncnn` speech engine combining:
/// - **Stage 0**: `Silero VAD` pre-ASR `speechFree` guard + `VadPieceAccumulator` (`> 14 s` pause chunking).
/// - **Pareto ASR Vertices**: `SenseVoiceSmall-INT8` (`< 100 ms` SANM+CTC), `Qwen3-ASR-0.6B-INT8` (`1.1 GiB`),
///   and `Qwen3-ASR-1.7B-INT8` (`2.6 GiB` peak open-weight bilingual accuracy).
/// - **Optional Legacy Benchmark Path**: `StreamingZipformer` loaded strictly on demand when `NcnnZipformerBilingual` is selected.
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
    piece_acc: VadPieceAccumulator,
    completed_pieces: Vec<RawTranscript>,
    speech_free_floor: f32,
    last_partial_text: String,
    language_id: i32,
    use_itn: bool,
}

impl NcnnSpeechEngine {
    /// Silently auto-profiles host hardware, discovers local `models/`, and initializes the non-streaming ASR engine.
    pub fn auto_new() -> VoxResult<Self> {
        let (_, profile) = auto_profile()?;
        Self::from_profile(profile)
    }

    /// Initializes the non-streaming engine using auto-discovered model bundles for `profile`.
    pub fn from_profile(profile: RuntimeProfile) -> VoxResult<Self> {
        let paths = ModelBundlePaths::auto_discover(&profile)?;
        Self::from_bundle(profile, &paths)
    }

    /// Initializes the non-streaming engine from explicit [`ModelBundlePaths`].
    pub fn from_bundle(profile: RuntimeProfile, paths: &ModelBundlePaths) -> VoxResult<Self> {
        let stream_opt = ExecOptions::for_streaming(&profile);
        let batch_opt = ExecOptions::for_batch_final(&profile);
        let mut vad_opt = stream_opt;
        vad_opt.num_threads = 1;

        let vad_guard =
            SafeSileroVad::load(&paths.silero_vad_param, &paths.silero_vad_bin, vad_opt)?;

        let explicit_zipformer = profile.final_model_id.starts_with("streaming-zipformer")
            && !paths.sense_voice_bin.is_file();

        let sense_voice = if !explicit_zipformer && paths.sense_voice_bin.is_file() {
            Some(SafeSenseVoice::load(
                &paths.sense_voice_param,
                &paths.sense_voice_bin,
                &paths.sense_voice_tokens,
                batch_opt,
            )?)
        } else {
            None
        };

        let mut qwen3_asr_0_6b = None;
        let mut qwen3_asr_1_7b = None;
        let mut zipformer = None;

        if sense_voice.is_none() {
            let mut cpu_batch = batch_opt;
            cpu_batch.use_vulkan_compute = false;
            if paths.has_qwen3_asr_1_7b() {
                qwen3_asr_1_7b = Some(SafeQwen3Asr::load(&paths.qwen3_asr_1_7b_dir(), cpu_batch)?);
            } else if paths.has_qwen3_asr_0_6b() {
                qwen3_asr_0_6b = Some(SafeQwen3Asr::load(&paths.qwen3_asr_0_6b_dir(), cpu_batch)?);
            } else if paths.has_streaming_zipformer() {
                zipformer = Some(SafeZipformer::load(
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
            } else {
                return Err(VoxError::ModelLoad {
                    model_id: "voxflow-asr-bundle".to_owned(),
                    detail: format!(
                        "no non-streaming ASR model bundle found under {}",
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
            piece_acc: VadPieceAccumulator::new(),
            completed_pieces: Vec::new(),
            speech_free_floor: DEFAULT_SPEECH_FREE_FLOOR,
            last_partial_text: String::new(),
            language_id: VF_LANG_AUTO,
            use_itn: true,
        })
    }

    /// Initializes a `SenseVoiceSmall-INT8` + `Silero VAD` non-streaming engine instance.
    pub fn sense_voice_only(profile: RuntimeProfile, paths: &ModelBundlePaths) -> VoxResult<Self> {
        let batch_opt = ExecOptions::for_batch_final(&profile);
        let mut vad_opt = ExecOptions::for_streaming(&profile);
        vad_opt.num_threads = 1;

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
            piece_acc: VadPieceAccumulator::new(),
            completed_pieces: Vec::new(),
            speech_free_floor: DEFAULT_SPEECH_FREE_FLOOR,
            last_partial_text: String::new(),
            language_id: VF_LANG_AUTO,
            use_itn: true,
        })
    }

    /// Initializes an optional legacy `StreamingZipformer` + `Silero VAD` benchmark engine instance.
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
            piece_acc: VadPieceAccumulator::new(),
            completed_pieces: Vec::new(),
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

    /// Sets the language prompt ID (`VF_LANG_AUTO = 0` by default) across SenseVoice and Qwen3-ASR.
    pub fn set_language_id(&mut self, language_id: i32) {
        self.language_id = language_id;
        let _ = self.sync_qwen3_context_hints();
    }

    /// Returns the active [`AsrModelSelection`] routing policy.
    pub const fn model_selection(&self) -> AsrModelSelection {
        self.model_selection
    }

    /// Returns the number of background VAD-paused pieces already finalized in the active utterance.
    pub fn finalized_piece_count(&self) -> usize {
        self.completed_pieces.len()
    }

    /// Switches the active recognizer routing policy at runtime, lazy-loading missing `ncnn` weights from `bundle_paths`.
    pub fn set_model_selection(&mut self, selection: AsrModelSelection) -> VoxResult<()> {
        match selection {
            AsrModelSelection::Auto
            | AsrModelSelection::CoreMlSenseVoiceAne
            | AsrModelSelection::AppleOnDeviceSpeech => {
                if self.sense_voice.is_none()
                    && self.qwen3_asr_1_7b.is_none()
                    && self.qwen3_asr_0_6b.is_none()
                {
                    if let Some(paths) = self.bundle_paths.clone() {
                        if paths.sense_voice_bin.is_file() {
                            self.ensure_sense_voice_loaded()?;
                        } else if paths.has_qwen3_asr_1_7b() {
                            self.ensure_qwen3_asr_1_7b_loaded()?;
                        } else if paths.has_qwen3_asr_0_6b() {
                            self.ensure_qwen3_asr_0_6b_loaded()?;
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
            }
            AsrModelSelection::NcnnQwen3Asr1_7bInt8 => {
                self.ensure_qwen3_asr_1_7b_loaded()?;
            }
        }
        self.model_selection = selection;
        Ok(())
    }

    fn build_qwen3_context_string(entries: &[LexiconEntry], max_terms: usize) -> String {
        if entries.is_empty() || max_terms == 0 {
            return String::new();
        }
        let mut terms: Vec<&str> = Vec::with_capacity(entries.len().min(max_terms));
        for entry in entries {
            let canonical = entry.canonical.trim();
            if !canonical.is_empty() && !terms.contains(&canonical) {
                terms.push(canonical);
                if terms.len() >= max_terms {
                    break;
                }
            }
        }
        if terms.is_empty() {
            String::new()
        } else {
            format!("Hotwords: {}", terms.join(", "))
        }
    }

    fn sync_qwen3_context_hints(&mut self) -> VoxResult<()> {
        if let Some(qa06) = self.qwen3_asr_0_6b.as_mut() {
            let ctx = Self::build_qwen3_context_string(&self.active_lexicon, 30);
            qa06.set_context_hint(&ctx, self.language_id)?;
        }
        if let Some(qa17) = self.qwen3_asr_1_7b.as_mut() {
            let ctx = Self::build_qwen3_context_string(&self.active_lexicon, 200);
            qa17.set_context_hint(&ctx, self.language_id)?;
        }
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
        if matches!(self.profile.backend, voxflow_hw::ComputeBackend::NcnnVulkan { .. }) {
            opt.num_threads = opt.num_threads.max(4);
        }
        let mut loaded = SafeQwen3Asr::load(&dir, opt)?;
        let ctx = Self::build_qwen3_context_string(&self.active_lexicon, 30);
        loaded.set_context_hint(&ctx, self.language_id)?;
        self.qwen3_asr_0_6b = Some(loaded);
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
        if matches!(self.profile.backend, voxflow_hw::ComputeBackend::NcnnVulkan { .. }) {
            opt.num_threads = opt.num_threads.max(4);
        }
        let mut loaded = SafeQwen3Asr::load(&dir, opt)?;
        let ctx = Self::build_qwen3_context_string(&self.active_lexicon, 200);
        loaded.set_context_hint(&ctx, self.language_id)?;
        self.qwen3_asr_1_7b = Some(loaded);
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
            model_id: "streaming-zipformer-small".to_owned(),
            detail: "no ModelBundlePaths stored for lazy StreamingZipformer load".to_owned(),
        })?;
        if !paths.has_streaming_zipformer() {
            return Err(VoxError::ModelLoad {
                model_id: "streaming-zipformer-small".to_owned(),
                detail: format!(
                    "optional StreamingZipformer bundle missing under {} (run ./scripts/fetch-models.sh --extra streaming-zipformer-small)",
                    paths.models_root.display()
                ),
            });
        }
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
        let buffered = self.piece_acc.buffered_pcm_16k();
        if !buffered.is_empty() {
            let _ = zf.push_audio(buffered, 16_000)?;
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
        self.piece_acc.max_observed_speech_probability()
    }

    fn is_legacy_zipformer_active(&self) -> bool {
        matches!(
            self.model_selection,
            AsrModelSelection::NcnnZipformerBilingual
        ) || (matches!(self.model_selection, AsrModelSelection::Auto)
            && self.sense_voice.is_none()
            && self.qwen3_asr_1_7b.is_none()
            && self.qwen3_asr_0_6b.is_none()
            && self.zipformer.is_some())
    }

    fn decode_non_streaming_piece(&mut self, piece: &ReadyAudioPiece) -> VoxResult<RawTranscript> {
        let t0 = Instant::now();
        let use_qwen3_1_7b =
            matches!(self.model_selection, AsrModelSelection::NcnnQwen3Asr1_7bInt8)
                || (matches!(self.model_selection, AsrModelSelection::Auto)
                    && self.sense_voice.is_none()
                    && self.qwen3_asr_1_7b.is_some());
        let use_qwen3_0_6b =
            matches!(self.model_selection, AsrModelSelection::NcnnQwen3Asr0_6bInt8)
                || (matches!(self.model_selection, AsrModelSelection::Auto)
                    && self.sense_voice.is_none()
                    && self.qwen3_asr_1_7b.is_none()
                    && self.qwen3_asr_0_6b.is_some());

        let mut decoded: DecodedTranscript = if use_qwen3_1_7b {
            let qa = self
                .qwen3_asr_1_7b
                .as_mut()
                .ok_or_else(|| VoxError::Inference {
                    stage: "decode_piece",
                    detail: "Qwen3-ASR-1.7B-INT8 selected without loaded weights".to_owned(),
                })?;
            let mut tx = qa.decode(&piece.pcm_16k, 16_000, 192)?;
            if !self.active_lexicon.is_empty() && !tx.text.is_empty() {
                let lexicon_ref = &self.active_lexicon;
                let pcm_ref = &piece.pcm_16k;
                tx.text = verify_and_trim_echo(&tx.text, lexicon_ref, || {
                    qa.decode_unbiased(pcm_ref, 16_000, 192)
                        .ok()
                        .map(|u| u.text)
                });
            }
            tx
        } else if use_qwen3_0_6b {
            let qa = self
                .qwen3_asr_0_6b
                .as_mut()
                .ok_or_else(|| VoxError::Inference {
                    stage: "decode_piece",
                    detail: "Qwen3-ASR-0.6B-INT8 selected without loaded weights".to_owned(),
                })?;
            let mut tx = qa.decode(&piece.pcm_16k, 16_000, 192)?;
            if !self.active_lexicon.is_empty() && !tx.text.is_empty() {
                let lexicon_ref = &self.active_lexicon;
                let pcm_ref = &piece.pcm_16k;
                tx.text = verify_and_trim_echo(&tx.text, lexicon_ref, || {
                    qa.decode_unbiased(pcm_ref, 16_000, 192)
                        .ok()
                        .map(|u| u.text)
                });
            }
            tx
        } else if let Some(sv) = self.sense_voice.as_mut() {
            let mut tx = sv.decode(&piece.pcm_16k, 16_000, self.language_id, self.use_itn)?;
            if piece.offset_ms > 0 {
                let delta = Millis::new(piece.offset_ms);
                for span in &mut tx.tokens {
                    span.start_ms = span.start_ms.saturating_add(delta);
                    span.end_ms = span.end_ms.saturating_add(delta);
                }
            }
            tx
        } else {
            return Err(VoxError::Inference {
                stage: "decode_piece",
                detail: "no non-streaming ASR model loaded".to_owned(),
            });
        };

        let piece_duration =
            Millis::new((piece.pcm_16k.len() as u64).saturating_mul(1_000) / 16_000);
        let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);
        Ok(RawTranscript {
            text: std::mem::take(&mut decoded.text),
            tokens: std::mem::take(&mut decoded.tokens),
            detected_language: decoded.detected_language.take(),
            audio_duration: piece_duration,
            decode_latency,
            is_final: true,
        })
    }

    fn clear_utterance_buffers(&mut self) -> VoxResult<()> {
        self.piece_acc.clear();
        self.completed_pieces.clear();
        self.last_partial_text.clear();
        self.vad_guard.reset()?;
        Ok(())
    }
}

impl SpeechEngine for NcnnSpeechEngine {
    fn set_hotwords(&mut self, entries: &[LexiconEntry]) -> VoxResult<()> {
        self.active_lexicon = entries.to_vec();
        self.sync_qwen3_context_hints()?;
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
            self.piece_acc.push_samples_16k(pcm_f32);
        } else {
            let resampled = resample_linear_to_16k(pcm_f32, sample_rate);
            self.piece_acc.push_samples_16k(&resampled);
        }

        let vad_ref = &mut self.vad_guard;
        self.piece_acc
            .advance_vad(self.speech_free_floor, |frame| vad_ref.process_frame(frame))?;

        if self.is_legacy_zipformer_active() {
            let audio_duration = self.piece_acc.total_audio_duration();
            let max_prob = self.piece_acc.max_observed_speech_probability();
            let Some(zf) = &mut self.zipformer else {
                return Ok(None);
            };
            let t0 = Instant::now();
            let (updated, partial) = zf.push_audio(pcm_f32, sample_rate.as_u32())?;
            let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);

            if !updated
                || partial.text.is_empty()
                || partial.text == self.last_partial_text
                || is_speech_free(max_prob, self.speech_free_floor)
            {
                return Ok(None);
            }

            self.last_partial_text.clone_from(&partial.text);
            return Ok(Some(RawTranscript {
                text: partial.text,
                tokens: partial.tokens,
                detected_language: partial.detected_language,
                audio_duration,
                decode_latency,
                is_final: false,
            }));
        }

        while let Some(ready_piece) = self.piece_acc.pop_ready_piece(self.speech_free_floor) {
            let piece_tx = self.decode_non_streaming_piece(&ready_piece)?;
            if !piece_tx.text.trim().is_empty() {
                self.completed_pieces.push(piece_tx);
            }
        }

        Ok(None)
    }

    fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
        let t0 = Instant::now();
        let total_duration = self.piece_acc.total_audio_duration();

        if self.is_legacy_zipformer_active() {
            let vad_ref = &mut self.vad_guard;
            let tail_opt = self
                .piece_acc
                .finish_tail(self.speech_free_floor, |frame| vad_ref.process_frame(frame))?;
            let max_prob = self.piece_acc.max_observed_speech_probability();
            if tail_opt.is_none() || is_speech_free(max_prob, self.speech_free_floor) {
                if let Some(zf) = &mut self.zipformer {
                    zf.reset()?;
                }
                self.clear_utterance_buffers()?;
                return Ok(RawTranscript {
                    text: String::new(),
                    tokens: Vec::new(),
                    detected_language: None,
                    audio_duration: total_duration,
                    decode_latency: Millis::new(t0.elapsed().as_millis() as u64),
                    is_final: true,
                });
            }
            let zf = self.zipformer.as_mut().ok_or_else(|| VoxError::Inference {
                stage: "finish_utterance",
                detail: "StreamingZipformer selected without loaded weights".to_owned(),
            })?;
            let mut res = zf.finish()?;
            if !self.active_lexicon.is_empty() && !res.text.is_empty() {
                if let Some(tail) = tail_opt.as_ref() {
                    let pcm_ref = &tail.pcm_16k;
                    res.text = verify_and_trim_echo(&res.text, &self.active_lexicon, || {
                        zf.decode_full(pcm_ref, 16_000, false).ok().map(|u| u.text)
                    });
                }
            }
            zf.reset()?;
            let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);
            self.clear_utterance_buffers()?;
            return Ok(RawTranscript {
                text: res.text,
                tokens: res.tokens,
                detected_language: res.detected_language,
                audio_duration: total_duration,
                decode_latency,
                is_final: true,
            });
        }

        let vad_ref = &mut self.vad_guard;
        if let Some(tail_piece) = self
            .piece_acc
            .finish_tail(self.speech_free_floor, |frame| vad_ref.process_frame(frame))?
        {
            let tail_tx = self.decode_non_streaming_piece(&tail_piece)?;
            if !tail_tx.text.trim().is_empty() {
                self.completed_pieces.push(tail_tx);
            }
        }

        let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);
        let merged = join_transcript_pieces(&self.completed_pieces, total_duration, decode_latency);
        if let Some(zf) = &mut self.zipformer {
            let _ = zf.reset();
        }
        self.clear_utterance_buffers()?;
        Ok(merged)
    }
}
