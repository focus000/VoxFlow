use voxflow_types::{Millis, RawTranscript, TokenSpan};

use crate::guards::is_speech_free;

pub const VAD_FRAME_SAMPLES_16K: usize = 512;
pub const MIN_PIECE_ACTIVE_SAMPLES_16K: usize = 16_000 * 14;
pub const MAX_PIECE_ACTIVE_SAMPLES_16K: usize = 16_000 * 26;
pub const SAFETY_SEARCH_START_SAMPLES_16K: usize = 16_000 * 18;
pub const NATURAL_PAUSE_PROB_CEILING: f32 = 0.35;
pub const NATURAL_PAUSE_MIN_FRAMES: usize = 12;
pub const ONSET_PAD_SAMPLES_16K: usize = 6_400;
pub const OFFSET_PAD_SAMPLES_16K: usize = 6_400;
pub const MAX_IDLE_SILENCE_SAMPLES_16K: usize = 16_000 * 16;
pub const CROSSFADE_SAMPLES_16K: usize = 64;

/// Contiguous VAD-trimmed `16 kHz` mono PCM slice ready for a single non-streaming ASR pass.
#[derive(Debug, Clone)]
pub struct ReadyAudioPiece {
    pub pcm_16k: Vec<f32>,
    pub offset_ms: u64,
    pub max_speech_prob: f32,
}

/// Single-owner `16 kHz` audio accumulator that slices long utterances (`> 14 s`) on `>= 384 ms`
/// Silero VAD pauses so pure non-streaming ASR finishes within `< 1 s` of trigger release.
#[derive(Debug, Clone)]
pub struct VadPieceAccumulator {
    pcm_16k: Vec<f32>,
    vad_cursor: usize,
    frame_probs: Vec<f32>,
    first_speech_sample: Option<usize>,
    last_speech_end_sample: usize,
    piece_max_prob: f32,
    utterance_max_prob: f32,
    consecutive_pause_frames: usize,
    committed_samples_16k: u64,
    total_pushed_samples_16k: u64,
}

impl Default for VadPieceAccumulator {
    fn default() -> Self {
        Self::new()
    }
}

impl VadPieceAccumulator {
    pub fn new() -> Self {
        Self {
            pcm_16k: Vec::with_capacity(16_000 * 16),
            vad_cursor: 0,
            frame_probs: Vec::with_capacity(512),
            first_speech_sample: None,
            last_speech_end_sample: 0,
            piece_max_prob: 0.0,
            utterance_max_prob: 0.0,
            consecutive_pause_frames: 0,
            committed_samples_16k: 0,
            total_pushed_samples_16k: 0,
        }
    }

    pub fn clear(&mut self) {
        self.pcm_16k.clear();
        self.vad_cursor = 0;
        self.frame_probs.clear();
        self.first_speech_sample = None;
        self.last_speech_end_sample = 0;
        self.piece_max_prob = 0.0;
        self.utterance_max_prob = 0.0;
        self.consecutive_pause_frames = 0;
        self.committed_samples_16k = 0;
        self.total_pushed_samples_16k = 0;
    }

    pub const fn max_observed_speech_probability(&self) -> f32 {
        self.utterance_max_prob
    }

    pub const fn total_audio_duration(&self) -> Millis {
        Millis::new(self.total_pushed_samples_16k.saturating_mul(1_000) / 16_000)
    }

    pub fn buffered_pcm_16k(&self) -> &[f32] {
        &self.pcm_16k
    }

    pub fn push_samples_16k(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        self.total_pushed_samples_16k = self
            .total_pushed_samples_16k
            .saturating_add(samples.len() as u64);
        self.pcm_16k.extend(
            samples
                .iter()
                .map(|&s| if s.is_finite() { s } else { 0.0 }),
        );
    }

    pub fn advance_vad<F>(&mut self, speech_free_floor: f32, mut eval_frame: F) -> Result<(), voxflow_types::VoxError>
    where
        F: FnMut(&[f32]) -> Result<f32, voxflow_types::VoxError>,
    {
        while self.vad_cursor + VAD_FRAME_SAMPLES_16K <= self.pcm_16k.len() {
            let start = self.vad_cursor;
            let end = start + VAD_FRAME_SAMPLES_16K;
            let raw_prob = eval_frame(&self.pcm_16k[start..end])?;
            let prob = if raw_prob.is_finite() {
                raw_prob.clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.record_frame_prob(start, end, prob, speech_free_floor);
            self.vad_cursor = end;
        }
        self.compact_leading_idle_silence();
        Ok(())
    }

    pub fn pop_ready_piece(&mut self, speech_free_floor: f32) -> Option<ReadyAudioPiece> {
        let first_sp = self.first_speech_sample?;
        let active_samples = self.vad_cursor.saturating_sub(first_sp);
        if active_samples < MIN_PIECE_ACTIVE_SAMPLES_16K {
            return None;
        }

        let total_frames = self.frame_probs.len();
        if self.consecutive_pause_frames >= NATURAL_PAUSE_MIN_FRAMES {
            let keep_tail_frames = self.consecutive_pause_frames / 2;
            let cut_frame = total_frames.saturating_sub(keep_tail_frames);
            if cut_frame > 0 {
                return self.extract_and_drain_prefix(cut_frame, speech_free_floor, false);
            }
        }

        if active_samples >= MAX_PIECE_ACTIVE_SAMPLES_16K {
            let first_sp_frame = first_sp / VAD_FRAME_SAMPLES_16K;
            let search_start_frame = (first_sp_frame
                + SAFETY_SEARCH_START_SAMPLES_16K / VAD_FRAME_SAMPLES_16K)
                .min(total_frames.saturating_sub(4));
            let search_end_frame = total_frames.saturating_sub(3);
            let mut best_center_frame = total_frames.saturating_sub(2).max(1);
            if search_start_frame < search_end_frame {
                let mut lowest_sum = f32::INFINITY;
                for f in search_start_frame..search_end_frame {
                    let window_sum =
                        self.frame_probs[f] + self.frame_probs[f + 1] + self.frame_probs[f + 2];
                    if window_sum < lowest_sum {
                        lowest_sum = window_sum;
                        best_center_frame = f + 1;
                    }
                }
            }
            return self.extract_and_drain_prefix(best_center_frame, speech_free_floor, true);
        }

        None
    }

    pub fn finish_tail<F>(
        &mut self,
        speech_free_floor: f32,
        mut eval_frame: F,
    ) -> Result<Option<ReadyAudioPiece>, voxflow_types::VoxError>
    where
        F: FnMut(&[f32]) -> Result<f32, voxflow_types::VoxError>,
    {
        self.advance_vad(speech_free_floor, &mut eval_frame)?;
        if self.vad_cursor < self.pcm_16k.len() {
            let start = self.vad_cursor;
            let rem = &self.pcm_16k[start..];
            let mut padded = [0.0_f32; VAD_FRAME_SAMPLES_16K];
            padded[..rem.len()].copy_from_slice(rem);
            let raw_prob = eval_frame(&padded)?;
            let prob = if raw_prob.is_finite() {
                raw_prob.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let end = self.pcm_16k.len();
            self.record_frame_prob(start, end, prob, speech_free_floor);
            self.vad_cursor = end;
        }

        if self.pcm_16k.is_empty() || is_speech_free(self.piece_max_prob, speech_free_floor) {
            return Ok(None);
        }

        let trim_start = self
            .first_speech_sample
            .unwrap_or(0)
            .saturating_sub(ONSET_PAD_SAMPLES_16K);
        let trim_end = if self.last_speech_end_sample > trim_start {
            (self.last_speech_end_sample + OFFSET_PAD_SAMPLES_16K).min(self.pcm_16k.len())
        } else {
            self.pcm_16k.len()
        };

        let abs_start = self.committed_samples_16k.saturating_add(trim_start as u64);
        let offset_ms = abs_start.saturating_mul(1_000) / 16_000;
        let slice = self.pcm_16k[trim_start..trim_end].to_vec();
        let max_prob = self.piece_max_prob;

        self.pcm_16k.clear();
        self.vad_cursor = 0;
        self.frame_probs.clear();
        self.first_speech_sample = None;
        self.last_speech_end_sample = 0;
        self.piece_max_prob = 0.0;
        self.consecutive_pause_frames = 0;

        Ok(Some(ReadyAudioPiece {
            pcm_16k: slice,
            offset_ms,
            max_speech_prob: max_prob,
        }))
    }

    fn record_frame_prob(&mut self, start: usize, end: usize, prob: f32, speech_free_floor: f32) {
        self.frame_probs.push(prob);
        if prob > self.piece_max_prob {
            self.piece_max_prob = prob;
        }
        if prob > self.utterance_max_prob {
            self.utterance_max_prob = prob;
        }
        if prob >= speech_free_floor {
            if self.first_speech_sample.is_none() {
                self.first_speech_sample = Some(start);
            }
            self.last_speech_end_sample = end;
        }
        if prob < NATURAL_PAUSE_PROB_CEILING {
            self.consecutive_pause_frames += 1;
        } else {
            self.consecutive_pause_frames = 0;
        }
    }

    fn compact_leading_idle_silence(&mut self) {
        if self.first_speech_sample.is_some() || self.vad_cursor <= MAX_IDLE_SILENCE_SAMPLES_16K {
            return;
        }
        let keep_frames = ONSET_PAD_SAMPLES_16K / VAD_FRAME_SAMPLES_16K;
        let drop_frames = self.frame_probs.len().saturating_sub(keep_frames);
        if drop_frames == 0 {
            return;
        }
        let drop_samples = drop_frames * VAD_FRAME_SAMPLES_16K;
        self.pcm_16k.drain(0..drop_samples);
        self.frame_probs.drain(0..drop_frames);
        self.vad_cursor = self.vad_cursor.saturating_sub(drop_samples);
        self.committed_samples_16k = self.committed_samples_16k.saturating_add(drop_samples as u64);
        self.consecutive_pause_frames = self.consecutive_pause_frames.min(self.frame_probs.len());
        self.piece_max_prob = self
            .frame_probs
            .iter()
            .copied()
            .fold(0.0_f32, f32::max);
    }

    fn extract_and_drain_prefix(
        &mut self,
        cut_frame: usize,
        speech_free_floor: f32,
        apply_safety_taper: bool,
    ) -> Option<ReadyAudioPiece> {
        let cut_sample = (cut_frame * VAD_FRAME_SAMPLES_16K).min(self.vad_cursor);
        if cut_sample == 0 {
            return None;
        }

        let mut prefix_first_sp: Option<usize> = None;
        let mut prefix_last_sp: usize = 0;
        let mut prefix_max_prob: f32 = 0.0;
        for (idx, &p) in self.frame_probs[..cut_frame].iter().enumerate() {
            if p > prefix_max_prob {
                prefix_max_prob = p;
            }
            if p >= speech_free_floor {
                let s = idx * VAD_FRAME_SAMPLES_16K;
                let e = s + VAD_FRAME_SAMPLES_16K;
                if prefix_first_sp.is_none() {
                    prefix_first_sp = Some(s);
                }
                prefix_last_sp = e;
            }
        }

        let trim_start = prefix_first_sp
            .unwrap_or(0)
            .saturating_sub(ONSET_PAD_SAMPLES_16K);
        let trim_end = if apply_safety_taper {
            cut_sample
        } else if prefix_last_sp > trim_start {
            (prefix_last_sp + OFFSET_PAD_SAMPLES_16K).min(cut_sample)
        } else {
            cut_sample
        };

        let abs_start = self.committed_samples_16k.saturating_add(trim_start as u64);
        let offset_ms = abs_start.saturating_mul(1_000) / 16_000;

        let mut piece_pcm = if trim_end > trim_start {
            self.pcm_16k[trim_start..trim_end].to_vec()
        } else {
            Vec::new()
        };

        if apply_safety_taper && !piece_pcm.is_empty() {
            apply_linear_fade_out(&mut piece_pcm, CROSSFADE_SAMPLES_16K);
        }

        self.pcm_16k.drain(0..cut_sample);
        self.frame_probs.drain(0..cut_frame);
        self.vad_cursor = self.vad_cursor.saturating_sub(cut_sample);
        self.committed_samples_16k = self.committed_samples_16k.saturating_add(cut_sample as u64);

        if apply_safety_taper && !self.pcm_16k.is_empty() {
            apply_linear_fade_in(&mut self.pcm_16k, CROSSFADE_SAMPLES_16K);
        }

        self.recompute_remaining_state(speech_free_floor);

        if piece_pcm.is_empty() || is_speech_free(prefix_max_prob, speech_free_floor) {
            return None;
        }

        Some(ReadyAudioPiece {
            pcm_16k: piece_pcm,
            offset_ms,
            max_speech_prob: prefix_max_prob,
        })
    }

    fn recompute_remaining_state(&mut self, speech_free_floor: f32) {
        self.first_speech_sample = None;
        self.last_speech_end_sample = 0;
        self.piece_max_prob = 0.0;
        self.consecutive_pause_frames = 0;

        for (idx, &p) in self.frame_probs.iter().enumerate() {
            if p > self.piece_max_prob {
                self.piece_max_prob = p;
            }
            if p >= speech_free_floor {
                let s = idx * VAD_FRAME_SAMPLES_16K;
                let e = s + VAD_FRAME_SAMPLES_16K;
                if self.first_speech_sample.is_none() {
                    self.first_speech_sample = Some(s);
                }
                self.last_speech_end_sample = e;
            }
            if p < NATURAL_PAUSE_PROB_CEILING {
                self.consecutive_pause_frames += 1;
            } else {
                self.consecutive_pause_frames = 0;
            }
        }
    }
}

fn apply_linear_fade_out(pcm: &mut [f32], fade_len: usize) {
    let n = pcm.len().min(fade_len);
    if n <= 1 {
        return;
    }
    let start = pcm.len() - n;
    let denom = n as f32;
    for i in 0..n {
        let gain = (n - 1 - i) as f32 / denom;
        pcm[start + i] *= gain;
    }
}

fn apply_linear_fade_in(pcm: &mut [f32], fade_len: usize) {
    let n = pcm.len().min(fade_len);
    if n <= 1 {
        return;
    }
    let denom = n as f32;
    for (i, sample) in pcm[..n].iter_mut().enumerate() {
        let gain = (i + 1) as f32 / denom;
        *sample *= gain;
    }
}

fn needs_ascii_space_between(left: &str, right: &str) -> bool {
    let Some(lc) = left.chars().next_back() else {
        return false;
    };
    let Some(rc) = right.chars().next() else {
        return false;
    };
    if lc.is_whitespace() || rc.is_whitespace() {
        return false;
    }
    let left_is_latin_end =
        lc.is_ascii_alphanumeric() || matches!(lc, '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']');
    let right_is_latin_start = rc.is_ascii_alphanumeric() || matches!(rc, '(' | '[' | '$' | '@');
    left_is_latin_end && right_is_latin_start
}

/// Concatenates finalized non-streaming utterance pieces with CJK/Latin-aware boundary spacing.
pub fn join_transcript_pieces(
    pieces: &[RawTranscript],
    total_audio_duration: Millis,
    final_decode_latency: Millis,
) -> RawTranscript {
    let mut text = String::new();
    let mut tokens: Vec<TokenSpan> = Vec::new();
    let mut detected_language: Option<String> = None;

    for piece in pieces {
        let trimmed = piece.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !text.is_empty() && needs_ascii_space_between(&text, trimmed) {
            text.push(' ');
        }
        text.push_str(trimmed);
        tokens.extend(piece.tokens.iter().cloned());
        if detected_language.is_none() {
            detected_language.clone_from(&piece.detected_language);
        }
    }

    RawTranscript {
        text,
        tokens,
        detected_language,
        audio_duration: total_audio_duration,
        decode_latency: final_decode_latency,
        is_final: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_utterance_under_14s_stays_single_pass_until_finish_tail() {
        let mut acc = VadPieceAccumulator::new();
        let speech_8s = vec![0.15_f32; 16_000 * 8];
        acc.push_samples_16k(&speech_8s);
        acc.advance_vad(0.20, |_| Ok(0.92)).unwrap();

        assert!(acc.pop_ready_piece(0.20).is_none());

        let silence_600ms = vec![0.0_f32; 9_600];
        acc.push_samples_16k(&silence_600ms);
        acc.advance_vad(0.20, |_| Ok(0.02)).unwrap();

        assert!(acc.pop_ready_piece(0.20).is_none());

        let tail = acc
            .finish_tail(0.20, |_| Ok(0.02))
            .unwrap()
            .expect("expected single non-streaming tail piece");
        assert!(tail.pcm_16k.len() >= 16_000 * 8);
        assert_eq!(tail.offset_ms, 0);
    }

    #[test]
    fn long_utterance_over_14s_splits_cleanly_at_384ms_pause() {
        let mut acc = VadPieceAccumulator::new();

        let speech_15s = vec![0.20_f32; 16_000 * 15];
        acc.push_samples_16k(&speech_15s);
        acc.advance_vad(0.20, |_| Ok(0.90)).unwrap();
        assert!(acc.pop_ready_piece(0.20).is_none());

        let pause_480ms = vec![0.0_f32; VAD_FRAME_SAMPLES_16K * 15];
        acc.push_samples_16k(&pause_480ms);
        acc.advance_vad(0.20, |_| Ok(0.03)).unwrap();

        let piece1 = acc
            .pop_ready_piece(0.20)
            .expect("15s speech + 480ms pause must seal piece 1");
        assert_eq!(piece1.offset_ms, 0);
        assert!(piece1.pcm_16k.len() >= 16_000 * 15);

        let speech_4s = vec![0.18_f32; 16_000 * 4];
        acc.push_samples_16k(&speech_4s);
        acc.advance_vad(0.20, |_| Ok(0.88)).unwrap();
        assert!(acc.pop_ready_piece(0.20).is_none());

        let piece2 = acc
            .finish_tail(0.20, |_| Ok(0.88))
            .unwrap()
            .expect("expected 4s tail piece");
        assert!(piece2.offset_ms >= 14_800);
        assert!(piece2.pcm_16k.len() >= 16_000 * 4);
    }

    #[test]
    fn nonstop_monologue_over_26s_triggers_quietest_valley_safety_split() {
        let mut acc = VadPieceAccumulator::new();
        let speech_27s = vec![0.25_f32; 16_000 * 27];
        acc.push_samples_16k(&speech_27s);

        let mut frame_idx = 0usize;
        acc.advance_vad(0.20, |_| {
            let p = if (620..=623).contains(&frame_idx) {
                0.38
            } else {
                0.95
            };
            frame_idx += 1;
            Ok(p)
        })
        .unwrap();

        let piece1 = acc
            .pop_ready_piece(0.20)
            .expect("27s nonstop speech must safety-split at quietest valley");
        let expected_cut_samples = 621 * VAD_FRAME_SAMPLES_16K;
        assert_eq!(piece1.pcm_16k.len(), expected_cut_samples);
        assert!(piece1.pcm_16k.last().copied().unwrap_or(1.0).abs() < 0.01);

        let tail = acc
            .finish_tail(0.20, |_| Ok(0.95))
            .unwrap()
            .expect("remaining ~7s tail must decode cleanly");
        assert!(tail.offset_ms >= 19_000);
    }

    #[test]
    fn join_transcript_pieces_respects_cjk_flush_and_latin_space_rules() {
        let p1 = RawTranscript::from_plain_text("今天我们升级了离线架构，".to_owned(), true);
        let p2 = RawTranscript::from_plain_text("延迟降到了百毫秒以内。".to_owned(), true);
        let zh = join_transcript_pieces(&[p1, p2], Millis::new(18_000), Millis::new(95));
        assert_eq!(zh.text, "今天我们升级了离线架构，延迟降到了百毫秒以内。");

        let e1 = RawTranscript::from_plain_text("First segment finished.".to_owned(), true);
        let e2 = RawTranscript::from_plain_text("Second segment started.".to_owned(), true);
        let en = join_transcript_pieces(&[e1, e2], Millis::new(19_000), Millis::new(80));
        assert_eq!(en.text, "First segment finished. Second segment started.");
    }
}
