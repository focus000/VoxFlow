use core::ffi::c_char;
#[cfg(not(target_os = "ios"))]
use std::collections::HashMap;
#[cfg(not(target_os = "ios"))]
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::Ordering;
#[cfg(not(target_os = "ios"))]
use std::sync::{Mutex, OnceLock};

use voxflow_core::{
    AppContextProfile, Millis, PolishRequest, PolishTierUsed, RawTranscript, SessionId,
    SurroundingContext,
};
use voxflow_polish::FastPolishEngine;
use voxflow_types::{AsrModelSelection, Decibels, QwenBackendSelection, QwenPolishMode};

use crate::{
    ffi_guard_status, ffi_guard_value, parse_opt_cstr, parse_utf8_slice, vox_err_tuple,
    VfBeanHandle, VfMultilingualAsrHandle, VfSessionHandle, VF_CONTEXT_CHAT_MESSAGING,
    VF_CONTEXT_CODE_IDE, VF_CONTEXT_EMAIL, VF_CONTEXT_PROSE_DOCUMENT,
    VF_CONTEXT_SELECTED_TEXT_COMMAND, VF_CONTEXT_TERMINAL_CLI, VF_ERR_BUFFER_TOO_SMALL,
    VF_ERR_INVALID_VALUE,
};

#[cfg(target_os = "ios")]
use crate::VF_ERR_MODEL_LOAD;

pub const VF_ASR_MODEL_AUTO: u32 = 0;
pub const VF_ASR_MODEL_COREML_SENSE_VOICE_ANE: u32 = 1;
pub const VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8: u32 = 2;
pub const VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL: u32 = 3;
pub const VF_ASR_MODEL_APPLE_ON_DEVICE_SPEECH: u32 = 4;
pub const VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8: u32 = 5;
pub const VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8: u32 = 6;

pub const VF_QWEN_MODE_AUTO: u32 = 0;
pub const VF_QWEN_MODE_FORCE_ON: u32 = 1;
pub const VF_QWEN_MODE_OFF_DETERMINISTIC: u32 = 2;
pub const VF_QWEN_MODE_BYPASS_RAW: u32 = 3;

pub const VF_QWEN_BACKEND_AUTO: u32 = 0;
pub const VF_QWEN_BACKEND_COREML_ANE: u32 = 1;
pub const VF_QWEN_BACKEND_NCNN_INT8: u32 = 2;
pub const VF_QWEN_BACKEND_COREML_QWEN3_4B_ANE: u32 = 3;
pub const VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8: u32 = 4;
pub const VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8: u32 = 5;

pub const VF_POLISH_TIER_BYPASS: u32 = 0;
pub const VF_POLISH_TIER_1_DETERMINISTIC: u32 = 1;
pub const VF_POLISH_TIER_2_EDIT_TAGGER: u32 = 2;
pub const VF_POLISH_TIER_3_SLM: u32 = 3;

#[cfg(not(target_os = "ios"))]
static PREVIEW_POLISH_ENGINES: OnceLock<
    Mutex<HashMap<(PathBuf, QwenBackendSelection), FastPolishEngine>>,
> = OnceLock::new();

const fn polish_tier_to_tag(tier: PolishTierUsed) -> u32 {
    match tier {
        PolishTierUsed::BypassPassthrough => VF_POLISH_TIER_BYPASS,
        PolishTierUsed::Tier1DeterministicAst => VF_POLISH_TIER_1_DETERMINISTIC,
        PolishTierUsed::Tier2NeuralEditTagger => VF_POLISH_TIER_2_EDIT_TAGGER,
        PolishTierUsed::Tier3SpeculativeSlm => VF_POLISH_TIER_3_SLM,
    }
}

fn resolve_preview_polish_engine(
    explicit_models_dir: Option<&str>,
    backend: QwenBackendSelection,
) -> FastPolishEngine {
    #[cfg(target_os = "ios")]
    {
        let _ = (explicit_models_dir, backend);
        FastPolishEngine::new()
    }

    #[cfg(not(target_os = "ios"))]
    {
        let models_dir = match explicit_models_dir.map(str::trim).filter(|s| !s.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => voxflow_hw::discover_models_dir().unwrap_or_default(),
        };
        let cache_key = (models_dir.clone(), backend);

        let cache = PREVIEW_POLISH_ENGINES.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = map.get(&cache_key) {
            return cached.clone();
        }

        let engine = if models_dir.as_os_str().is_empty() {
            FastPolishEngine::new()
        } else {
            match voxflow_hw::auto_profile() {
                Ok((caps, mut profile)) => {
                    let max_clamp = if backend.supports_homophone_correction() {
                        8
                    } else {
                        4
                    };
                    let min_batch_threads = caps.logical_cores.clamp(2, max_clamp);
                    if profile.batch_threads < min_batch_threads {
                        profile.batch_threads = min_batch_threads;
                    }
                    match voxflow_asr::NcnnSlmRewriter::from_models_dir_for_backend(
                        &profile,
                        &models_dir,
                        backend,
                    ) {
                        Some(rewriter) => FastPolishEngine::with_slm_hook(rewriter),
                        None => FastPolishEngine::new(),
                    }
                }
                Err(_) => FastPolishEngine::new(),
            }
        };
        map.insert(cache_key, engine.clone());
        engine
    }
}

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
        let stats = unsafe { (&*handle).controller.debug_stats() };
        unsafe {
            *out_stats = VfBeanDebugStats {
                has_active_file: stats.active_file_id.is_some(),
                has_last_sequence: stats.last_sequence.is_some(),
                active_file_id: stats.active_file_id.unwrap_or(0),
                last_sequence: stats.last_sequence.unwrap_or(0),
                opus_packets_decoded: stats.opus_packets_decoded,
                opus_corrupt_packets: stats.opus_corrupt_packets,
                raw_rms_dbfs: stats.raw_rms_db.as_f32(),
                conditioned_rms_dbfs: stats.conditioned_rms_db.as_f32(),
                buffered_raw_samples: stats.buffered_raw_samples,
            };
        }
        Ok(())
    })
}

/// Enables or disables buffering of unconditioned `16 kHz` Opus-decoded raw `D3200` audio samples (`false` during secure fields).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_set_raw_capture_enabled(
    handle: *mut VfBeanHandle,
    enabled: bool,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_bean_set_raw_capture_enabled received NULL handle".to_owned(),
            ));
        }
        unsafe {
            (&mut *handle).controller.set_raw_capture_enabled(enabled);
        }
        Ok(())
    })
}

/// Returns the number of unconditioned `16 kHz` mono `f32` Anker Bean PCM samples currently buffered.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_raw_utterance_len(handle: *const VfBeanHandle) -> usize {
    ffi_guard_value(0, || {
        if handle.is_null() {
            return 0;
        }
        unsafe { (&*handle).controller.raw_utterance_len() }
    })
}

/// Copies and drains up to `cap_samples` unconditioned `16 kHz` mono `f32` Anker Bean raw samples into `out_pcm_f32`.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_take_raw_utterance_pcm(
    handle: *mut VfBeanHandle,
    out_pcm_f32: *mut f32,
    cap_samples: usize,
    out_written: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() || out_written.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_bean_take_raw_utterance_pcm received NULL pointer".to_owned(),
            ));
        }
        if cap_samples == 0 {
            unsafe {
                *out_written = 0;
            }
            return Ok(());
        }
        if out_pcm_f32.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "vf_bean_take_raw_utterance_pcm received NULL out_pcm_f32 with non-zero cap_samples"
                    .to_owned(),
            ));
        }
        let samples = unsafe { (&mut *handle).controller.take_raw_utterance_pcm(cap_samples) };
        unsafe {
            *out_written = samples.len();
            if !samples.is_empty() {
                ptr::copy_nonoverlapping(samples.as_ptr(), out_pcm_f32, samples.len());
            }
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
        unsafe {
            (&mut *handle).controller.clear_raw_utterance_pcm();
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
        let mode = QwenPolishMode::from_u32(qwen_mode_tag).map_err(vox_err_tuple)?;
        let session = unsafe { &mut *handle };
        session
            .qwen_mode_atomic
            .store(mode.discriminant_u32(), Ordering::Release);
        session.orchestrator.set_qwen_polish_mode(mode);
        Ok(())
    })
}

/// Returns the active `VfQwenModeTag` configured on `handle` (`VF_QWEN_MODE_AUTO` if `handle` is `NULL`).
#[no_mangle]
pub unsafe extern "C" fn vf_session_get_qwen_polish_mode(handle: *const VfSessionHandle) -> u32 {
    ffi_guard_value(VF_QWEN_MODE_AUTO, || {
        if handle.is_null() {
            return VF_QWEN_MODE_AUTO;
        }
        unsafe { (&*handle).orchestrator.qwen_polish_mode().discriminant_u32() }
    })
}

/// Switches the active `ncnn` ASR recognizer inside `handle` across `VfAsrModelTag` (`0..=6`).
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
        let selection = AsrModelSelection::from_u32(asr_model_tag).map_err(vox_err_tuple)?;

        #[cfg(target_os = "ios")]
        {
            let _ = selection;
            Err((
                VF_ERR_MODEL_LOAD,
                "ncnn multilingual ASR engine is disabled on iOS".to_owned(),
            ))
        }

        #[cfg(not(target_os = "ios"))]
        {
            let asr = unsafe { &mut *handle };
            asr.engine
                .set_model_selection(selection)
                .map_err(vox_err_tuple)?;
            Ok(())
        }
    })
}

/// Returns the active `VfAsrModelTag` configured on `handle`.
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_get_model_choice(
    handle: *const VfMultilingualAsrHandle,
) -> u32 {
    ffi_guard_value(VF_ASR_MODEL_AUTO, || {
        if handle.is_null() {
            return VF_ASR_MODEL_AUTO;
        }
        #[cfg(target_os = "ios")]
        {
            VF_ASR_MODEL_AUTO
        }
        #[cfg(not(target_os = "ios"))]
        {
            unsafe { (&*handle).engine.model_selection().discriminant_u32() }
        }
    })
}

/// Evaluates `FastPolishEngine` + optional `ncnn Qwen3-0.6B-INT8` under `qwen_mode_tag` for Debug Inspector A/B comparison.
#[no_mangle]
pub unsafe extern "C" fn vf_ncnn_polish_preview(
    models_dir_utf8: *const c_char,
    raw_utf8: *const c_char,
    raw_len: usize,
    profile_tag: u32,
    selected_utf8: *const c_char,
    selected_len: usize,
    qwen_mode_tag: u32,
    out_polished_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
    out_tier_tag: *mut u32,
    out_latency_ms: *mut u64,
) -> i32 {
    unsafe {
        vf_ncnn_polish_preview_with_backend(
            models_dir_utf8,
            raw_utf8,
            raw_len,
            profile_tag,
            selected_utf8,
            selected_len,
            qwen_mode_tag,
            VF_QWEN_BACKEND_NCNN_INT8,
            out_polished_utf8,
            out_cap,
            out_written,
            out_tier_tag,
            out_latency_ms,
        )
    }
}

/// Evaluates `FastPolishEngine` + explicit `qwen_backend_tag` (`0.6B`, `2B`, or `4B` `ncnn` SLM) under `qwen_mode_tag`.
#[no_mangle]
pub unsafe extern "C" fn vf_ncnn_polish_preview_with_backend(
    models_dir_utf8: *const c_char,
    raw_utf8: *const c_char,
    raw_len: usize,
    profile_tag: u32,
    selected_utf8: *const c_char,
    selected_len: usize,
    qwen_mode_tag: u32,
    qwen_backend_tag: u32,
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
                "vf_ncnn_polish_preview_with_backend received NULL out_written".to_owned(),
            ));
        }
        let mode = QwenPolishMode::from_u32(qwen_mode_tag).map_err(vox_err_tuple)?;
        let backend = QwenBackendSelection::from_u32(qwen_backend_tag).map_err(vox_err_tuple)?;
        let explicit_dir = unsafe { parse_opt_cstr(models_dir_utf8, "models_dir_utf8")? };
        let raw_text = unsafe { parse_utf8_slice(raw_utf8, raw_len, "raw_utf8")? };
        let selected_text =
            unsafe { parse_utf8_slice(selected_utf8, selected_len, "selected_utf8")? };

        let profile = match profile_tag {
            VF_CONTEXT_PROSE_DOCUMENT => AppContextProfile::ProseDocument,
            VF_CONTEXT_CODE_IDE => AppContextProfile::CodeIde {
                language_hint: None,
            },
            VF_CONTEXT_TERMINAL_CLI => AppContextProfile::TerminalCli,
            VF_CONTEXT_CHAT_MESSAGING => AppContextProfile::ChatMessaging,
            VF_CONTEXT_EMAIL => AppContextProfile::Email,
            VF_CONTEXT_SELECTED_TEXT_COMMAND => AppContextProfile::SelectedTextCommand {
                selected_text: selected_text.to_owned(),
            },
            other => {
                return Err((
                    VF_ERR_INVALID_VALUE,
                    format!("unknown profile_tag {other}"),
                ));
            }
        };

        let request = PolishRequest {
            session_id: SessionId::INITIAL,
            raw: RawTranscript::from_plain_text(raw_text, true),
            profile,
            surrounding: SurroundingContext {
                selected_text: (!selected_text.is_empty()).then(|| selected_text.to_owned()),
                supports_inline_preedit: true,
                ..SurroundingContext::default()
            },
            lexicon: Vec::new(),
            budget: Millis::FAST_POLISH_BUDGET,
        };

        let engine = resolve_preview_polish_engine(explicit_dir.as_deref(), backend);
        let result = engine
            .polish_with_mode(&request, mode)
            .map_err(vox_err_tuple)?;

        let bytes = result.polished_text.as_bytes();
        let needed_bytes = bytes.len();
        let tier_tag = polish_tier_to_tag(result.tier_used);
        let latency_ms = result.latency.as_u64();

        unsafe {
            *out_written = needed_bytes;
            if !out_tier_tag.is_null() {
                *out_tier_tag = tier_tag;
            }
            if !out_latency_ms.is_null() {
                *out_latency_ms = latency_ms;
            }
        }

        if out_polished_utf8.is_null() || out_cap <= needed_bytes {
            return Err((
                VF_ERR_BUFFER_TOO_SMALL,
                format!(
                    "buffer capacity {out_cap} too small for {needed_bytes} UTF-8 bytes (+ NUL)"
                ),
            ));
        }

        unsafe {
            if needed_bytes > 0 {
                ptr::copy_nonoverlapping(bytes.as_ptr(), out_polished_utf8.cast::<u8>(), needed_bytes);
            }
            *out_polished_utf8.add(needed_bytes) = 0;
        }
        Ok(())
    })
}

/// Repairs upstream `Tencent/ncnn` 2-GiB 1-byte signed-int alignment overflow and quantizes a BF16 `ncnn` decoder to 64-element block `WQ801` (`18=801`) INT8.
#[no_mangle]
pub unsafe extern "C" fn vf_ncnn_quantize_bf16_to_wq801(
    in_param_utf8: *const c_char,
    in_bf16_bin_utf8: *const c_char,
    out_param_utf8: *const c_char,
    out_wq801_bin_utf8: *const c_char,
) -> i32 {
    ffi_guard_status(|| {
        let in_param = unsafe { parse_opt_cstr(in_param_utf8, "in_param_utf8")? }.ok_or_else(|| {
            (
                VF_ERR_INVALID_VALUE,
                "in_param_utf8 must not be NULL".to_owned(),
            )
        })?;
        let in_bin =
            unsafe { parse_opt_cstr(in_bf16_bin_utf8, "in_bf16_bin_utf8")? }.ok_or_else(|| {
                (
                    VF_ERR_INVALID_VALUE,
                    "in_bf16_bin_utf8 must not be NULL".to_owned(),
                )
            })?;
        let out_param =
            unsafe { parse_opt_cstr(out_param_utf8, "out_param_utf8")? }.ok_or_else(|| {
                (
                    VF_ERR_INVALID_VALUE,
                    "out_param_utf8 must not be NULL".to_owned(),
                )
            })?;
        let out_bin = unsafe { parse_opt_cstr(out_wq801_bin_utf8, "out_wq801_bin_utf8")? }
            .ok_or_else(|| {
                (
                    VF_ERR_INVALID_VALUE,
                    "out_wq801_bin_utf8 must not be NULL".to_owned(),
                )
            })?;

        #[cfg(target_os = "ios")]
        {
            let _ = (in_param, in_bin, out_param, out_bin);
            Err((
                VF_ERR_MODEL_LOAD,
                "ncnn BF16->WQ801 quantizer is disabled on iOS".to_owned(),
            ))
        }

        #[cfg(not(target_os = "ios"))]
        {
            voxflow_asr::quantize_bf16_decoder_to_wq801(
                std::path::Path::new(&in_param),
                std::path::Path::new(&in_bin),
                std::path::Path::new(&out_param),
                std::path::Path::new(&out_bin),
            )
            .map_err(vox_err_tuple)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VF_OK;

    #[test]
    fn polish_preview_with_backend_validates_tags_and_caches_per_backend() {
        let raw = "嗯帮我把借口文档推到给特哈布看下笑果";
        let mut buf = [0 as c_char; 512];
        let mut written = 0usize;
        let mut tier = 99u32;
        let mut lat = 0u64;

        let rc_det = unsafe {
            vf_ncnn_polish_preview_with_backend(
                ptr::null(),
                raw.as_ptr().cast::<c_char>(),
                raw.len(),
                VF_CONTEXT_CHAT_MESSAGING,
                ptr::null(),
                0,
                VF_QWEN_MODE_OFF_DETERMINISTIC,
                VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8,
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
                &mut tier,
                &mut lat,
            )
        };
        assert_eq!(rc_det, VF_OK);
        assert_eq!(tier, VF_POLISH_TIER_1_DETERMINISTIC);
        let det_str = unsafe {
            core::str::from_utf8(core::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), written))
                .unwrap()
        };
        assert!(det_str.contains("接口文档"));
        assert!(det_str.contains("GitHub"));
        assert!(det_str.contains("看下效果"));

        let rc_bad = unsafe {
            vf_ncnn_polish_preview_with_backend(
                ptr::null(),
                raw.as_ptr().cast::<c_char>(),
                raw.len(),
                VF_CONTEXT_CHAT_MESSAGING,
                ptr::null(),
                0,
                VF_QWEN_MODE_AUTO,
                99,
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
                &mut tier,
                &mut lat,
            )
        };
        assert_eq!(rc_bad, VF_ERR_INVALID_VALUE);

        if let Ok(models_dir) = voxflow_hw::discover_models_dir() {
            if models_dir
                .join("qwen3.5-2b-int8/qwen3.5_2b_decoder.ncnn.bin")
                .is_file()
            {
                let contextual_raw = "嗯帮我评估一下这个方案在嘈杂环境里的校果并同步到给特哈布";
                let mut out_2b = [0 as c_char; 512];
                let mut written_2b = 0usize;
                let mut tier_2b = 0u32;
                let mut lat_2b = 0u64;
                let rc_2b = unsafe {
                    vf_ncnn_polish_preview_with_backend(
                        ptr::null(),
                        contextual_raw.as_ptr().cast::<c_char>(),
                        contextual_raw.len(),
                        VF_CONTEXT_CHAT_MESSAGING,
                        ptr::null(),
                        0,
                        VF_QWEN_MODE_FORCE_ON,
                        VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8,
                        out_2b.as_mut_ptr(),
                        out_2b.len(),
                        &mut written_2b,
                        &mut tier_2b,
                        &mut lat_2b,
                    )
                };
                assert_eq!(rc_2b, VF_OK);
                let polished_2b = unsafe {
                    core::str::from_utf8(core::slice::from_raw_parts(
                        out_2b.as_ptr().cast::<u8>(),
                        written_2b,
                    ))
                    .unwrap()
                };
                println!(
                    "[FFI Qwen3.5-2B ForceOn] tier={tier_2b} latency={lat_2b}ms text='{polished_2b}'"
                );
                assert_eq!(tier_2b, VF_POLISH_TIER_3_SLM);
                assert!(polished_2b.contains("帮我") && !polished_2b.contains("帮你"));
                assert!(
                    polished_2b.contains("效果"),
                    "expected Qwen3.5-2B contextual homophone fix 里的校果->效果 in '{polished_2b}'"
                );
                assert!(polished_2b.contains("GitHub"));
            }
        }
    }
}
