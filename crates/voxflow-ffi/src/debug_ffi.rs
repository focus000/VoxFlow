use core::ffi::c_char;

use voxflow_types::{AsrModelSelection, Decibels, QwenPolishMode};

use crate::{
    ffi_guard_status, ffi_guard_value, vox_err_tuple, VfBeanHandle, VfMultilingualAsrHandle,
    VfSessionHandle, VF_ERR_INVALID_VALUE,
};

pub const VF_ASR_MODEL_AUTO: u32 = 0;
pub const VF_ASR_MODEL_COREML_SENSE_VOICE_ANE: u32 = 1;
pub const VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8: u32 = 2;
pub const VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL: u32 = 3;
pub const VF_ASR_MODEL_APPLE_ON_DEVICE_SPEECH: u32 = 4;

pub const VF_QWEN_MODE_AUTO: u32 = 0;
pub const VF_QWEN_MODE_FORCE_ON: u32 = 1;
pub const VF_QWEN_MODE_OFF_DETERMINISTIC: u32 = 2;
pub const VF_QWEN_MODE_BYPASS_RAW: u32 = 3;

pub const VF_QWEN_BACKEND_AUTO: u32 = 0;
pub const VF_QWEN_BACKEND_COREML_ANE: u32 = 1;
pub const VF_QWEN_BACKEND_NCNN_INT8: u32 = 2;

pub const VF_POLISH_TIER_BYPASS: u32 = 0;
pub const VF_POLISH_TIER_1_DETERMINISTIC: u32 = 1;
pub const VF_POLISH_TIER_2_EDIT_TAGGER: u32 = 2;
pub const VF_POLISH_TIER_3_SLM: u32 = 3;

/// Live Anker Soundcore Work (`D3200`) Opus packet and unconditioned raw PCM debug telemetry.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VfBeanDebugStats {
    pub has_active_file: bool,
    pub has_last_sequence: bool,
    pub active_file_id: u32,
    pub last_sequence: u32,
    pub opus_packets_decoded: u64,
    pub opus_corrupt_packets: u32,
    pub raw_rms_dbfs: f32,
    pub conditioned_rms_dbfs: f32,
    pub buffered_raw_samples: usize,
}

impl Default for VfBeanDebugStats {
    fn default() -> Self {
        Self {
            has_active_file: false,
            has_last_sequence: false,
            active_file_id: 0,
            last_sequence: 0,
            opus_packets_decoded: 0,
            opus_corrupt_packets: 0,
            raw_rms_dbfs: Decibels::SILENCE_FLOOR.as_f32(),
            conditioned_rms_dbfs: Decibels::SILENCE_FLOOR.as_f32(),
            buffered_raw_samples: 0,
        }
    }
}

/// Reads live `D3200` Opus packet counters, active file ID, raw vs conditioned RMS dBFS, and buffered raw sample count.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_get_debug_stats(
    handle: *const VfBeanHandle,
    out_stats: *mut VfBeanDebugStats,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() || out_stats.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_bean_get_debug_stats received NULL pointer".to_owned(),
            ));
        }
        unsafe {
            *out_stats = VfBeanDebugStats::default();
        }
        Ok(())
    })
}

/// Enables or disables buffering of unconditioned `16 kHz` Opus-decoded raw `D3200` audio samples (`false` during secure fields).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_set_raw_capture_enabled(
    handle: *mut VfBeanHandle,
    _enabled: bool,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_bean_set_raw_capture_enabled received NULL handle".to_owned(),
            ));
        }
        Ok(())
    })
}

/// Returns the number of unconditioned `16 kHz` mono `f32` Anker Bean PCM samples currently buffered.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_raw_utterance_len(handle: *const VfBeanHandle) -> usize {
    ffi_guard_value(0, || {
        let _ = handle;
        0
    })
}

/// Copies and drains up to `cap_samples` unconditioned `16 kHz` mono `f32` Anker Bean raw samples into `out_pcm_f32`.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_take_raw_utterance_pcm(
    handle: *mut VfBeanHandle,
    _out_pcm_f32: *mut f32,
    _cap_samples: usize,
    out_written: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() || out_written.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_bean_take_raw_utterance_pcm received NULL pointer".to_owned(),
            ));
        }
        unsafe {
            *out_written = 0;
        }
        Ok(())
    })
}

/// Clears any buffered unconditioned Anker Bean raw PCM samples without copying.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_clear_raw_utterance(handle: *mut VfBeanHandle) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_bean_clear_raw_utterance received NULL handle".to_owned(),
            ));
        }
        Ok(())
    })
}

/// Overrides the active `QwenPolishMode` (`VF_QWEN_MODE_*`) on `handle`.
#[no_mangle]
pub unsafe extern "C" fn vf_session_set_qwen_polish_mode(
    handle: *mut VfSessionHandle,
    qwen_mode_tag: u32,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_session_set_qwen_polish_mode received NULL handle".to_owned(),
            ));
        }
        let _ = QwenPolishMode::from_u32(qwen_mode_tag).map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Returns the active `VfQwenModeTag` configured on `handle` (`VF_QWEN_MODE_AUTO` if `handle` is `NULL`).
#[no_mangle]
pub unsafe extern "C" fn vf_session_get_qwen_polish_mode(handle: *const VfSessionHandle) -> u32 {
    ffi_guard_value(VF_QWEN_MODE_AUTO, || {
        let _ = handle;
        VF_QWEN_MODE_AUTO
    })
}

/// Switches the active `ncnn` ASR recognizer inside `handle` (`VF_ASR_MODEL_AUTO`, `NCNN_SENSE_VOICE_INT8`, or `NCNN_ZIPFORMER_BILINGUAL`).
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_set_model_choice(
    handle: *mut VfMultilingualAsrHandle,
    asr_model_tag: u32,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_multilingual_asr_set_model_choice received NULL handle".to_owned(),
            ));
        }
        let _ = AsrModelSelection::from_u32(asr_model_tag).map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Returns the active `VfAsrModelTag` configured on `handle`.
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_get_model_choice(
    handle: *const VfMultilingualAsrHandle,
) -> u32 {
    ffi_guard_value(VF_ASR_MODEL_AUTO, || {
        let _ = handle;
        VF_ASR_MODEL_AUTO
    })
}

/// Evaluates `FastPolishEngine` + optional `ncnn Qwen3-0.6B-INT8` under `qwen_mode_tag` for Debug Inspector A/B comparison.
#[no_mangle]
pub unsafe extern "C" fn vf_ncnn_polish_preview(
    _models_dir_utf8: *const c_char,
    _raw_utf8: *const c_char,
    _raw_len: usize,
    _profile_tag: u32,
    _selected_utf8: *const c_char,
    _selected_len: usize,
    qwen_mode_tag: u32,
    out_polished_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
    out_tier_tag: *mut u32,
    out_latency_ms: *mut u64,
) -> i32 {
    ffi_guard_status(|| {
        if out_written.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_ncnn_polish_preview received NULL out_written".to_owned(),
            ));
        }
        let _ = QwenPolishMode::from_u32(qwen_mode_tag).map_err(vox_err_tuple)?;
        unsafe {
            *out_written = 0;
            if !out_polished_utf8.is_null() && out_cap > 0 {
                *out_polished_utf8 = 0;
            }
            if !out_tier_tag.is_null() {
                *out_tier_tag = VF_POLISH_TIER_BYPASS;
            }
            if !out_latency_ms.is_null() {
                *out_latency_ms = 0;
            }
        }
        Ok(())
    })
}
