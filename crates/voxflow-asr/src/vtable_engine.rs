use std::ffi::c_void;
use std::time::Instant;

use voxflow_ncnn_sys::VF_NCNN_STATUS_OK;
use voxflow_types::{
    LexiconEntry, Millis, RawTranscript, SampleRateHz, SpeechEngine, VadDecision, VadEngine,
    VoxError, VoxResult,
};

use crate::guards::verify_and_trim_echo;

/// C99 callback table registered by macOS / iOS Swift `CoreMLANEBridge` (`Silero-VAD.mlmodelc`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfExternalVadVTable {
    pub ctx: *mut c_void,
    pub sample_rate_hz: u32,
    pub frame_samples: usize,
    pub reset_fn: Option<unsafe extern "C" fn(ctx: *mut c_void)>,
    pub process_frame_fn: unsafe extern "C" fn(
        ctx: *mut c_void,
        pcm_ptr: *const f32,
        sample_count: usize,
        out_is_speech: *mut u8,
        out_speech_prob: *mut f32,
        out_utterance_ended: *mut u8,
    ) -> i32,
    pub destroy_fn: Option<unsafe extern "C" fn(ctx: *mut c_void)>,
}

/// CoreML ANE / external C99 callback implementation of [`VadEngine`].
pub struct ExternalVTableVadEngine {
    vtable: VfExternalVadVTable,
    sample_rate: SampleRateHz,
}

unsafe impl Send for ExternalVTableVadEngine {}

impl ExternalVTableVadEngine {
    /// Wraps a C99 [`VfExternalVadVTable`] registered by Swift `CoreMLANEBridge`.
    pub fn new(vtable: VfExternalVadVTable) -> VoxResult<Self> {
        let sample_rate = SampleRateHz::try_new(if vtable.sample_rate_hz == 0 {
            16_000
        } else {
            vtable.sample_rate_hz
        })?;
        if vtable.frame_samples == 0 {
            return Err(VoxError::InvalidValue {
                field: "frame_samples",
                reason: "external VAD frame_samples must be > 0".to_owned(),
            });
        }
        Ok(Self {
            vtable,
            sample_rate,
        })
    }
}

impl VadEngine for ExternalVTableVadEngine {
    fn sample_rate(&self) -> SampleRateHz {
        self.sample_rate
    }

    fn frame_samples(&self) -> usize {
        self.vtable.frame_samples
    }

    fn reset(&mut self) {
        if let Some(reset_fn) = self.vtable.reset_fn {
            unsafe {
                reset_fn(self.vtable.ctx);
            }
        }
    }

    fn process_frame(&mut self, pcm_f32: &[f32]) -> VoxResult<VadDecision> {
        if pcm_f32.len() != self.vtable.frame_samples {
            return Err(VoxError::InvalidValue {
                field: "pcm_f32",
                reason: format!(
                    "expected {} samples, got {}",
                    self.vtable.frame_samples,
                    pcm_f32.len()
                ),
            });
        }
        let mut is_speech = 0u8;
        let mut prob = 0.0_f32;
        let mut ended = 0u8;
        let rc = unsafe {
            (self.vtable.process_frame_fn)(
                self.vtable.ctx,
                pcm_f32.as_ptr(),
                pcm_f32.len(),
                &mut is_speech,
                &mut prob,
                &mut ended,
            )
        };
        if rc != VF_NCNN_STATUS_OK {
            return Err(VoxError::Inference {
                stage: "external_ane_vad",
                detail: format!("external VAD callback failed with code {rc}"),
            });
        }
        Ok(VadDecision {
            is_speech: is_speech != 0,
            speech_probability: prob.clamp(0.0, 1.0),
            utterance_ended: ended != 0,
        })
    }
}

impl Drop for ExternalVTableVadEngine {
    fn drop(&mut self) {
        if let Some(destroy_fn) = self.vtable.destroy_fn {
            unsafe {
                destroy_fn(self.vtable.ctx);
            }
        }
    }
}

/// C99 callback table registered by macOS / iOS Swift `CoreMLANEBridge`
/// (`Parakeet-EOU-120M.mlmodelc` streaming + `SenseVoiceSmall-CoreML` final pass).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfExternalSpeechVTable {
    pub ctx: *mut c_void,
    pub set_hotwords_fn: Option<
        unsafe extern "C" fn(ctx: *mut c_void, utf8_lines: *const u8, byte_len: usize) -> i32,
    >,
    pub reset_fn: Option<unsafe extern "C" fn(ctx: *mut c_void) -> i32>,
    pub push_audio_fn: unsafe extern "C" fn(
        ctx: *mut c_void,
        pcm_ptr: *const f32,
        sample_count: usize,
        sample_rate_hz: u32,
        out_utf8_buf: *mut u8,
        out_buf_cap: usize,
        out_written_len: *mut usize,
    ) -> i32,
    pub finish_fn: unsafe extern "C" fn(
        ctx: *mut c_void,
        apply_hotwords: u8,
        out_utf8_buf: *mut u8,
        out_buf_cap: usize,
        out_written_len: *mut usize,
    ) -> i32,
    pub destroy_fn: Option<unsafe extern "C" fn(ctx: *mut c_void)>,
}

/// CoreML Apple Neural Engine (`ANE`) delegate implementation of [`SpeechEngine`].
pub struct ExternalVTableSpeechEngine {
    vtable: VfExternalSpeechVTable,
    active_lexicon: Vec<LexiconEntry>,
    scratch_utf8: Vec<u8>,
    total_samples_16k: u64,
    last_partial: String,
}

unsafe impl Send for ExternalVTableSpeechEngine {}

impl ExternalVTableSpeechEngine {
    /// Creates an Apple ANE / external C99 callback speech engine with a reusable UTF-8 transfer arena.
    pub fn new(vtable: VfExternalSpeechVTable) -> Self {
        Self {
            vtable,
            active_lexicon: Vec::new(),
            scratch_utf8: vec![0u8; 64 * 1024],
            total_samples_16k: 0,
            last_partial: String::new(),
        }
    }

    fn call_finish(&mut self, apply_hotwords: bool) -> VoxResult<String> {
        let mut written = 0usize;
        let rc = unsafe {
            (self.vtable.finish_fn)(
                self.vtable.ctx,
                u8::from(apply_hotwords),
                self.scratch_utf8.as_mut_ptr(),
                self.scratch_utf8.len(),
                &mut written,
            )
        };
        if rc != VF_NCNN_STATUS_OK {
            return Err(VoxError::Inference {
                stage: "external_ane_finish",
                detail: format!("external ANE finish callback failed with code {rc}"),
            });
        }
        let len = written.min(self.scratch_utf8.len());
        Ok(String::from_utf8_lossy(&self.scratch_utf8[..len])
            .trim()
            .to_owned())
    }
}

impl SpeechEngine for ExternalVTableSpeechEngine {
    fn set_hotwords(&mut self, entries: &[LexiconEntry]) -> VoxResult<()> {
        self.active_lexicon = entries.to_vec();
        if let Some(set_fn) = self.vtable.set_hotwords_fn {
            let mut serialized = String::new();
            for e in entries {
                let term = e.canonical.trim();
                if !term.is_empty() {
                    serialized.push_str(term);
                    serialized.push('\t');
                    serialized.push_str(&format!("{:.2}\n", e.boost_score));
                }
            }
            let rc = unsafe {
                set_fn(
                    self.vtable.ctx,
                    serialized.as_ptr(),
                    serialized.len(),
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "external_ane_set_hotwords",
                    detail: format!("external set_hotwords callback failed with code {rc}"),
                });
            }
        }
        Ok(())
    }

    fn reset_stream(&mut self) -> VoxResult<()> {
        self.total_samples_16k = 0;
        self.last_partial.clear();
        if let Some(reset_fn) = self.vtable.reset_fn {
            let rc = unsafe { reset_fn(self.vtable.ctx) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "external_ane_reset",
                    detail: format!("external reset callback failed with code {rc}"),
                });
            }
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
        let scaled_16k = (pcm_f32.len() as u64).saturating_mul(16_000) / u64::from(sample_rate.as_u32());
        self.total_samples_16k = self.total_samples_16k.saturating_add(scaled_16k);
        let audio_duration = Millis::new(self.total_samples_16k.saturating_mul(1_000) / 16_000);

        let t0 = Instant::now();
        let mut written = 0usize;
        let rc = unsafe {
            (self.vtable.push_audio_fn)(
                self.vtable.ctx,
                pcm_f32.as_ptr(),
                pcm_f32.len(),
                sample_rate.as_u32(),
                self.scratch_utf8.as_mut_ptr(),
                self.scratch_utf8.len(),
                &mut written,
            )
        };
        if rc != VF_NCNN_STATUS_OK {
            return Err(VoxError::Inference {
                stage: "external_ane_push_audio",
                detail: format!("external push_audio callback failed with code {rc}"),
            });
        }
        let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);
        if written == 0 {
            return Ok(None);
        }
        let len = written.min(self.scratch_utf8.len());
        let text = String::from_utf8_lossy(&self.scratch_utf8[..len])
            .trim()
            .to_owned();
        if text.is_empty() || text == self.last_partial {
            return Ok(None);
        }
        self.last_partial = text.clone();
        Ok(Some(RawTranscript {
            text,
            tokens: Vec::new(),
            detected_language: None,
            audio_duration,
            decode_latency,
            is_final: false,
        }))
    }

    fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
        let t0 = Instant::now();
        let audio_duration = Millis::new(self.total_samples_16k.saturating_mul(1_000) / 16_000);

        let mut text = self.call_finish(true)?;
        if !self.active_lexicon.is_empty() && !text.is_empty() {
            let lexicon_snapshot = self.active_lexicon.clone();
            text = verify_and_trim_echo(&text, &lexicon_snapshot, || self.call_finish(false).ok());
        }

        let decode_latency = Millis::new(t0.elapsed().as_millis() as u64);
        self.total_samples_16k = 0;
        self.last_partial.clear();

        Ok(RawTranscript {
            text,
            tokens: Vec::new(),
            detected_language: None,
            audio_duration,
            decode_latency,
            is_final: true,
        })
    }
}

impl Drop for ExternalVTableSpeechEngine {
    fn drop(&mut self) {
        if let Some(destroy_fn) = self.vtable.destroy_fn {
            unsafe {
                destroy_fn(self.vtable.ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockAneCtx {
        pushed_samples: usize,
    }

    unsafe extern "C" fn mock_push(
        ctx: *mut c_void,
        _pcm: *const f32,
        count: usize,
        _sr: u32,
        out_buf: *mut u8,
        out_cap: usize,
        out_written: *mut usize,
    ) -> i32 {
        let st = &mut *(ctx as *mut MockAneCtx);
        st.pushed_samples += count;
        let msg = b"shipping voxflow";
        let n = msg.len().min(out_cap);
        std::ptr::copy_nonoverlapping(msg.as_ptr(), out_buf, n);
        *out_written = n;
        0
    }

    unsafe extern "C" fn mock_finish(
        _ctx: *mut c_void,
        apply_hotwords: u8,
        out_buf: *mut u8,
        out_cap: usize,
        out_written: *mut usize,
    ) -> i32 {
        let msg: &[u8] = if apply_hotwords != 0 {
            b"Shipping VoxFlow today. Anemll, FluidAudio."
        } else {
            b"Shipping VoxFlow today."
        };
        let n = msg.len().min(out_cap);
        std::ptr::copy_nonoverlapping(msg.as_ptr(), out_buf, n);
        *out_written = n;
        0
    }

    #[test]
    fn external_vtable_speech_engine_streams_partials_and_trims_hotword_echo() {
        let mut ctx = MockAneCtx { pushed_samples: 0 };
        let vtable = VfExternalSpeechVTable {
            ctx: (&mut ctx as *mut MockAneCtx).cast::<c_void>(),
            set_hotwords_fn: None,
            reset_fn: None,
            push_audio_fn: mock_push,
            finish_fn: mock_finish,
            destroy_fn: None,
        };
        let mut engine = ExternalVTableSpeechEngine::new(vtable);
        engine
            .set_hotwords(&[
                LexiconEntry::simple("Anemll"),
                LexiconEntry::simple("FluidAudio"),
            ])
            .unwrap();

        let partial = engine
            .push_audio(&vec![0.1; 1600], SampleRateHz::PCM_16KHZ)
            .unwrap()
            .expect("must emit initial partial");
        assert_eq!(partial.text, "shipping voxflow");
        assert!(!partial.is_final);

        let final_tx = engine.finish_utterance().unwrap();
        assert!(final_tx.is_final);
        assert_eq!(final_tx.text, "Shipping VoxFlow today.");
    }
}
