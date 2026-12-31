use core::ffi::{c_char, c_void};
#[cfg(not(target_os = "ios"))]
use std::cell::RefCell;
#[cfg(not(target_os = "ios"))]
use std::path::Path;
use std::ptr;
#[cfg(not(target_os = "ios"))]
use std::slice;

#[cfg(not(target_os = "ios"))]
use voxflow_core::AppContextProfile;
#[cfg(not(target_os = "ios"))]
use voxflow_eval::{
    discover_magpie_models, list_saved_feedback_cases, load_workbench_config, render_pareto_html,
    render_pareto_svg, run_corpus_eval_matrix, run_utterance_eval_matrix, save_feedback_case,
    save_workbench_config, score_pipeline_utterance, score_utterance, sha256_hex,
    upload_case_to_hf_dataset, write_bytes_atomic, ChartYMetric, CorpusEvalRequest,
    DebugWorkbenchConfig, HostEvalBridge, MagpieGatewayConfig, ParetoBenchmarkChart,
    SaveEvalCaseRequest, ScoreTextRequest, UtteranceEvalRequest,
};
#[cfg(not(target_os = "ios"))]
use voxflow_types::{AsrModelSelection, QwenBackendSelection, VoxError, VoxResult};

#[cfg(not(target_os = "ios"))]
use crate::{
    ffi_guard_status, make_nul_terminated_utf8, parse_opt_cstr, parse_utf8_slice,
    read_utf8_from_callback, vox_err_tuple, VF_CONTEXT_CHAT_MESSAGING, VF_CONTEXT_CODE_IDE,
    VF_CONTEXT_EMAIL, VF_CONTEXT_PROSE_DOCUMENT, VF_CONTEXT_SELECTED_TEXT_COMMAND,
    VF_CONTEXT_TERMINAL_CLI, VF_ERR_BUFFER_TOO_SMALL, VF_ERR_INVALID_VALUE,
};
#[cfg(target_os = "ios")]
use crate::{ffi_guard_status, VF_ERR_INVALID_VALUE, VF_ERR_MODEL_LOAD};

/// Host-platform ASR callback invoked by desktop evaluation matrix runs for CoreML ANE and Apple Speech targets.
pub type VfEvalTranscribeAsrFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    asr_model_tag: u32,
    pcm_16k_f32: *const f32,
    sample_count: usize,
    hotwords_json_utf8: *const c_char,
    hotwords_json_len: usize,
    out_transcript_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
    out_latency_ms: *mut f64,
) -> i32;

/// Host-platform neural SLM polish callback invoked by desktop evaluation matrix runs for CoreML ANE Qwen targets.
pub type VfEvalPolishSlmFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    qwen_backend_tag: u32,
    raw_utf8: *const c_char,
    raw_len: usize,
    profile_tag: u32,
    selected_utf8: *const c_char,
    selected_len: usize,
    out_polished_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
    out_latency_ms: *mut f64,
) -> i32;

/// Downward host evaluation callback table bridging macOS Swift `CoreMLANERunner` into `voxflow-eval`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfEvalHostBridgeVTable {
    pub user_data: *mut c_void,
    pub transcribe_asr: Option<VfEvalTranscribeAsrFn>,
    pub polish_slm: Option<VfEvalPolishSlmFn>,
}

impl Default for VfEvalHostBridgeVTable {
    fn default() -> Self {
        Self {
            user_data: ptr::null_mut(),
            transcribe_asr: None,
            polish_slm: None,
        }
    }
}

#[cfg(not(target_os = "ios"))]
struct C99HostEvalBridge {
    vtable: VfEvalHostBridgeVTable,
}

#[cfg(not(target_os = "ios"))]
impl HostEvalBridge for C99HostEvalBridge {
    fn transcribe_host_asr(
        &self,
        selection: AsrModelSelection,
        samples_16k: &[f32],
        hotwords: &[String],
    ) -> VoxResult<(String, Option<String>, f64)> {
        let Some(cb) = self.vtable.transcribe_asr else {
            return Err(VoxError::ModelLoad {
                model_id: selection.as_slug().to_owned(),
                detail: "VfEvalHostBridgeVTable.transcribe_asr callback is NULL".to_owned(),
            });
        };
        let hotwords_json = serde_json::to_string(hotwords).unwrap_or_else(|_| "[]".to_owned());
        let (hw_buf, hw_len) = make_nul_terminated_utf8(&hotwords_json);
        let mut latency_ms: f64 = 0.0;
        let pcm_ptr = if samples_16k.is_empty() {
            [].as_ptr()
        } else {
            samples_16k.as_ptr()
        };
        let sample_count = samples_16k.len();
        let user_data = self.vtable.user_data;
        let tag = selection.discriminant_u32();

        let text = read_utf8_from_callback(
            "eval_transcribe_asr",
            |out_ptr, out_cap, out_written| unsafe {
                cb(
                    user_data,
                    tag,
                    pcm_ptr,
                    sample_count,
                    hw_buf.as_ptr().cast::<c_char>(),
                    hw_len,
                    out_ptr,
                    out_cap,
                    out_written,
                    &mut latency_ms as *mut f64,
                )
            },
        )?;
        let safe_lat = if latency_ms.is_finite() && latency_ms >= 0.0 {
            latency_ms
        } else {
            0.0
        };
        Ok((text, None, safe_lat))
    }

    fn polish_host_slm(
        &self,
        backend: QwenBackendSelection,
        raw_text: &str,
        profile: &AppContextProfile,
        selected_text: Option<&str>,
    ) -> VoxResult<(String, f64)> {
        let Some(cb) = self.vtable.polish_slm else {
            return Err(VoxError::ModelLoad {
                model_id: backend.as_slug().to_owned(),
                detail: "VfEvalHostBridgeVTable.polish_slm callback is NULL".to_owned(),
            });
        };
        let (raw_buf, raw_len) = make_nul_terminated_utf8(raw_text);
        let (profile_tag, implied_sel) = match profile {
            AppContextProfile::ProseDocument => (VF_CONTEXT_PROSE_DOCUMENT, ""),
            AppContextProfile::CodeIde { .. } => (VF_CONTEXT_CODE_IDE, ""),
            AppContextProfile::TerminalCli => (VF_CONTEXT_TERMINAL_CLI, ""),
            AppContextProfile::ChatMessaging => (VF_CONTEXT_CHAT_MESSAGING, ""),
            AppContextProfile::Email => (VF_CONTEXT_EMAIL, ""),
            AppContextProfile::SelectedTextCommand { selected_text } => {
                (VF_CONTEXT_SELECTED_TEXT_COMMAND, selected_text.as_str())
            }
        };
        let sel_str = selected_text.unwrap_or(implied_sel);
        let (sel_buf, sel_len) = make_nul_terminated_utf8(sel_str);
        let mut latency_ms: f64 = 0.0;
        let user_data = self.vtable.user_data;
        let backend_tag = backend.discriminant_u32();

        let polished =
            read_utf8_from_callback("eval_polish_slm", |out_ptr, out_cap, out_written| unsafe {
                cb(
                    user_data,
                    backend_tag,
                    raw_buf.as_ptr().cast::<c_char>(),
                    raw_len,
                    profile_tag,
                    sel_buf.as_ptr().cast::<c_char>(),
                    sel_len,
                    out_ptr,
                    out_cap,
                    out_written,
                    &mut latency_ms as *mut f64,
                )
            })?;
        let safe_lat = if latency_ms.is_finite() && latency_ms >= 0.0 {
            latency_ms
        } else {
            0.0
        };
        Ok((polished, safe_lat))
    }
}

#[cfg(not(target_os = "ios"))]
thread_local! {
    static PENDING_OVERFLOW_JSON: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

#[cfg(not(target_os = "ios"))]
fn make_overflow_cache_key(op: &str, req_payload: &str) -> String {
    sha256_hex(format!("{op}:{req_payload}").as_bytes())
}

#[cfg(not(target_os = "ios"))]
fn take_cached_overflow_json(cache_key: &str) -> Option<String> {
    PENDING_OVERFLOW_JSON.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.as_ref().is_some_and(|(k, _)| k == cache_key) {
            guard.take().map(|(_, v)| v)
        } else {
            None
        }
    })
}

#[cfg(not(target_os = "ios"))]
unsafe fn emit_or_cache_json_output<F>(
    cache_key: String,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
    produce: F,
) -> Result<(), (i32, String)>
where
    F: FnOnce() -> Result<String, (i32, String)>,
{
    if out_required_len.is_null() {
        return Err((
            VF_ERR_INVALID_VALUE,
            "out_required_len pointer must not be NULL".to_owned(),
        ));
    }
    let json = if let Some(cached) = take_cached_overflow_json(&cache_key) {
        cached
    } else {
        produce()?
    };
    let bytes = json.as_bytes();
    let needed = bytes.len();
    if out_json_utf8.is_null() || out_cap <= needed {
        unsafe {
            *out_required_len = needed + 1;
        }
        PENDING_OVERFLOW_JSON.with(|slot| {
            *slot.borrow_mut() = Some((cache_key, json));
        });
        return Err((
            VF_ERR_BUFFER_TOO_SMALL,
            format!(
                "output buffer capacity {out_cap} too small; need {} bytes (including NUL)",
                needed + 1
            ),
        ));
    }
    unsafe {
        if needed > 0 {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_json_utf8.cast::<u8>(), needed);
        }
        *out_json_utf8.add(needed) = 0;
        *out_required_len = needed;
    }
    Ok(())
}

#[cfg(target_os = "ios")]
fn ios_eval_unsupported(out_required_len: *mut usize) -> Result<(), (i32, String)> {
    if out_required_len.is_null() {
        return Err((
            VF_ERR_INVALID_VALUE,
            "out_required_len pointer must not be NULL".to_owned(),
        ));
    }
    unsafe {
        *out_required_len = 0;
    }
    Err((
        VF_ERR_MODEL_LOAD,
        "desktop voxflow-eval FFI is disabled on iOS".to_owned(),
    ))
}

/// Evaluates a single utterance across an `(ASR x Polish)` JSON specification and writes [`UtteranceEvalReport`] JSON.
#[no_mangle]
pub unsafe extern "C" fn vf_eval_run_utterance_json(
    request_json_utf8: *const c_char,
    request_json_len: usize,
    host_bridge: *const VfEvalHostBridgeVTable,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (
                request_json_utf8,
                request_json_len,
                host_bridge,
                out_json_utf8,
                out_cap,
            );
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let req_str =
                unsafe { parse_utf8_slice(request_json_utf8, request_json_len, "request_json_utf8")? };
            let key = make_overflow_cache_key("run_utterance", req_str);
            unsafe {
                emit_or_cache_json_output(key, out_json_utf8, out_cap, out_required_len, || {
                    let req: UtteranceEvalRequest = serde_json::from_str(req_str).map_err(|err| {
                        (
                            VF_ERR_INVALID_VALUE,
                            format!("invalid UtteranceEvalRequest JSON: {err}"),
                        )
                    })?;
                    let adapter = (!host_bridge.is_null())
                        .then(|| C99HostEvalBridge { vtable: *host_bridge });
                    let bridge_ref = adapter.as_ref().map(|b| b as &dyn HostEvalBridge);
                    let report = run_utterance_eval_matrix(&req, bridge_ref).map_err(vox_err_tuple)?;
                    serde_json::to_string(&report)
                        .map_err(|err| (VF_ERR_INVALID_VALUE, err.to_string()))
                })
            }
        }
    })
}

/// Evaluates a multi-clip corpus across `(ASR x Polish)`, optionally writes `.svg`/`.html` Pareto artifacts,
/// and writes [`CorpusEvalReport`] JSON.
#[no_mangle]
pub unsafe extern "C" fn vf_eval_run_corpus_json(
    request_json_utf8: *const c_char,
    request_json_len: usize,
    host_bridge: *const VfEvalHostBridgeVTable,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (
                request_json_utf8,
                request_json_len,
                host_bridge,
                out_json_utf8,
                out_cap,
            );
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let req_str =
                unsafe { parse_utf8_slice(request_json_utf8, request_json_len, "request_json_utf8")? };
            let key = make_overflow_cache_key("run_corpus", req_str);
            unsafe {
                emit_or_cache_json_output(key, out_json_utf8, out_cap, out_required_len, || {
                    let req: CorpusEvalRequest = serde_json::from_str(req_str).map_err(|err| {
                        (
                            VF_ERR_INVALID_VALUE,
                            format!("invalid CorpusEvalRequest JSON: {err}"),
                        )
                    })?;
                    let adapter = (!host_bridge.is_null())
                        .then(|| C99HostEvalBridge { vtable: *host_bridge });
                    let bridge_ref = adapter.as_ref().map(|b| b as &dyn HostEvalBridge);
                    let report = run_corpus_eval_matrix(&req, bridge_ref).map_err(vox_err_tuple)?;
                    if let Some(ref svg_path) = req.svg_out_path {
                        let svg = render_pareto_svg(&report.chart, ChartYMetric::Accuracy);
                        write_bytes_atomic(svg_path, svg.as_bytes(), false).map_err(vox_err_tuple)?;
                    }
                    if let Some(ref html_path) = req.html_out_path {
                        let html = render_pareto_html(&report.chart);
                        write_bytes_atomic(html_path, html.as_bytes(), false)
                            .map_err(vox_err_tuple)?;
                    }
                    serde_json::to_string(&report)
                        .map_err(|err| (VF_ERR_INVALID_VALUE, err.to_string()))
                })
            }
        }
    })
}

/// Probes a Magpie gateway (`GET /api/hello`, `/models?kind=transcription`, `/models`) and writes [`MagpieDiscoveryReport`] JSON.
#[no_mangle]
pub unsafe extern "C" fn vf_eval_discover_magpie_json(
    config_json_utf8: *const c_char,
    config_json_len: usize,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (config_json_utf8, config_json_len, out_json_utf8, out_cap);
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let cfg_str =
                unsafe { parse_utf8_slice(config_json_utf8, config_json_len, "config_json_utf8")? };
            let key = make_overflow_cache_key("discover_magpie", cfg_str);
            unsafe {
                emit_or_cache_json_output(key, out_json_utf8, out_cap, out_required_len, || {
                    let cfg: MagpieGatewayConfig = if cfg_str.trim().is_empty() {
                        MagpieGatewayConfig::default()
                    } else {
                        serde_json::from_str(cfg_str).map_err(|err| {
                            (
                                VF_ERR_INVALID_VALUE,
                                format!("invalid MagpieGatewayConfig JSON: {err}"),
                            )
                        })?
                    };
                    let report = discover_magpie_models(&cfg).map_err(vox_err_tuple)?;
                    serde_json::to_string(&report)
                        .map_err(|err| (VF_ERR_INVALID_VALUE, err.to_string()))
                })
            }
        }
    })
}

/// Loads `<state_dir>/debug_workbench.json` (or default state directory when `state_dir_utf8` is `NULL`/empty).
#[no_mangle]
pub unsafe extern "C" fn vf_eval_load_workbench_config_json(
    state_dir_utf8: *const c_char,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (state_dir_utf8, out_json_utf8, out_cap);
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let opt_dir = unsafe { parse_opt_cstr(state_dir_utf8, "state_dir_utf8")? };
            let key = make_overflow_cache_key("load_wb_cfg", opt_dir.as_deref().unwrap_or(""));
            unsafe {
                emit_or_cache_json_output(key, out_json_utf8, out_cap, out_required_len, || {
                    let path_opt = opt_dir
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(Path::new);
                    let cfg = load_workbench_config(path_opt).map_err(vox_err_tuple)?;
                    serde_json::to_string(&cfg)
                        .map_err(|err| (VF_ERR_INVALID_VALUE, err.to_string()))
                })
            }
        }
    })
}

/// Atomically persists [`DebugWorkbenchConfig`] (`0600`) into `<state_dir>/debug_workbench.json`.
#[no_mangle]
pub unsafe extern "C" fn vf_eval_save_workbench_config_json(
    state_dir_utf8: *const c_char,
    config_json_utf8: *const c_char,
    config_json_len: usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (state_dir_utf8, config_json_utf8, config_json_len);
            Err((
                VF_ERR_MODEL_LOAD,
                "desktop voxflow-eval FFI is disabled on iOS".to_owned(),
            ))
        }
        #[cfg(not(target_os = "ios"))]
        {
            let opt_dir = unsafe { parse_opt_cstr(state_dir_utf8, "state_dir_utf8")? };
            let path_opt = opt_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(Path::new);
            let cfg_str =
                unsafe { parse_utf8_slice(config_json_utf8, config_json_len, "config_json_utf8")? };
            let cfg: DebugWorkbenchConfig = serde_json::from_str(cfg_str).map_err(|err| {
                (
                    VF_ERR_INVALID_VALUE,
                    format!("invalid DebugWorkbenchConfig JSON: {err}"),
                )
            })?;
            let _ = save_workbench_config(path_opt, &cfg).map_err(vox_err_tuple)?;
            Ok(())
        }
    })
}

/// Saves a non-secure dictation feedback case (`dsp_in_16k.flac` + `case.json` + `manifest.jsonl`) and writes [`SavedEvalCaseReceipt`] JSON.
#[no_mangle]
pub unsafe extern "C" fn vf_eval_save_feedback_case_json(
    request_json_utf8: *const c_char,
    request_json_len: usize,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (request_json_utf8, request_json_len, out_json_utf8, out_cap);
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let req_str =
                unsafe { parse_utf8_slice(request_json_utf8, request_json_len, "request_json_utf8")? };
            let key = make_overflow_cache_key("save_feedback_case", req_str);
            unsafe {
                emit_or_cache_json_output(key, out_json_utf8, out_cap, out_required_len, || {
                    let req: SaveEvalCaseRequest = serde_json::from_str(req_str).map_err(|err| {
                        (
                            VF_ERR_INVALID_VALUE,
                            format!("invalid SaveEvalCaseRequest JSON: {err}"),
                        )
                    })?;
                    let receipt = save_feedback_case(&req).map_err(vox_err_tuple)?;
                    serde_json::to_string(&receipt)
                        .map_err(|err| (VF_ERR_INVALID_VALUE, err.to_string()))
                })
            }
        }
    })
}

/// Uploads a saved local feedback case directory to a private HuggingFace Dataset repo via `hf` CLI and writes [`HfUploadReceipt`] JSON.
#[no_mangle]
pub unsafe extern "C" fn vf_eval_upload_hf_case_json(
    case_dir_utf8: *const c_char,
    repo_override_utf8: *const c_char,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (case_dir_utf8, repo_override_utf8, out_json_utf8, out_cap);
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let case_dir_str = unsafe { parse_opt_cstr(case_dir_utf8, "case_dir_utf8")? }
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    (
                        VF_ERR_INVALID_VALUE,
                        "case_dir_utf8 must not be NULL or empty".to_owned(),
                    )
                })?;
            let repo_opt = unsafe { parse_opt_cstr(repo_override_utf8, "repo_override_utf8")? };
            let key = make_overflow_cache_key(
                "upload_hf_case",
                &format!("{}::{}", case_dir_str, repo_opt.as_deref().unwrap_or("")),
            );
            unsafe {
                emit_or_cache_json_output(key, out_json_utf8, out_cap, out_required_len, || {
                    let receipt = upload_case_to_hf_dataset(
                        Path::new(case_dir_str.trim()),
                        repo_opt.as_deref(),
                    )
                    .map_err(vox_err_tuple)?;
                    serde_json::to_string(&receipt)
                        .map_err(|err| (VF_ERR_INVALID_VALUE, err.to_string()))
                })
            }
        }
    })
}

/// Lists all saved user feedback cases in `<eval_set_dir>/user_cases/` and writes `{"cases":[...]}` JSON.
#[no_mangle]
pub unsafe extern "C" fn vf_eval_list_cases_json(
    eval_set_dir_utf8: *const c_char,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (eval_set_dir_utf8, out_json_utf8, out_cap);
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let dir_opt = unsafe { parse_opt_cstr(eval_set_dir_utf8, "eval_set_dir_utf8")? };
            let key = make_overflow_cache_key("list_cases", dir_opt.as_deref().unwrap_or(""));
            unsafe {
                emit_or_cache_json_output(key, out_json_utf8, out_cap, out_required_len, || {
                    let path_opt = dir_opt
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(Path::new);
                    let cases = list_saved_feedback_cases(path_opt).map_err(vox_err_tuple)?;
                    serde_json::to_string(&serde_json::json!({ "cases": cases }))
                        .map_err(|err| (VF_ERR_INVALID_VALUE, err.to_string()))
                })
            }
        }
    })
}

/// Recomputes `CER`, `WER`, mixed CJK-Latin `MER`, and `Zero-Edit` in `< 0.1 ms` for live ground-truth editing.
#[no_mangle]
pub unsafe extern "C" fn vf_eval_score_text_json(
    request_json_utf8: *const c_char,
    request_json_len: usize,
    out_json_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (request_json_utf8, request_json_len, out_json_utf8, out_cap);
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let req_str =
                unsafe { parse_utf8_slice(request_json_utf8, request_json_len, "request_json_utf8")? };
            let key = make_overflow_cache_key("score_text", req_str);
            unsafe {
                emit_or_cache_json_output(key, out_json_utf8, out_cap, out_required_len, || {
                    let req: ScoreTextRequest = serde_json::from_str(req_str).map_err(|err| {
                        (
                            VF_ERR_INVALID_VALUE,
                            format!("invalid ScoreTextRequest JSON: {err}"),
                        )
                    })?;
                    let metrics = if let Some(ref raw_tx) = req.raw_transcript {
                        score_pipeline_utterance(
                            raw_tx,
                            &req.hypothesis,
                            &req.expected_ref,
                            req.verbatim_ref.as_deref(),
                        )
                    } else {
                        score_utterance(
                            &req.hypothesis,
                            &req.expected_ref,
                            req.verbatim_ref.as_deref(),
                        )
                    };
                    serde_json::to_string(&metrics)
                        .map_err(|err| (VF_ERR_INVALID_VALUE, err.to_string()))
                })
            }
        }
    })
}

/// Renders a [`ParetoBenchmarkChart`] JSON payload as standalone `.svg` (`metric_tag`: `0 = Accuracy`, `1 = ZeroEdit`, `2 = Verbatim`)
/// or interactive `.html` (`as_interactive_html == true`).
#[no_mangle]
pub unsafe extern "C" fn vf_eval_render_pareto_chart(
    chart_json_utf8: *const c_char,
    chart_json_len: usize,
    metric_tag: u32,
    as_interactive_html: bool,
    out_utf8: *mut c_char,
    out_cap: usize,
    out_required_len: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (
                chart_json_utf8,
                chart_json_len,
                metric_tag,
                as_interactive_html,
                out_utf8,
                out_cap,
            );
            ios_eval_unsupported(out_required_len)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let chart_str =
                unsafe { parse_utf8_slice(chart_json_utf8, chart_json_len, "chart_json_utf8")? };
            let key = make_overflow_cache_key(
                "render_chart",
                &format!("{metric_tag}:{as_interactive_html}:{chart_str}"),
            );
            let _ = slice::from_ref(&metric_tag);
            unsafe {
                emit_or_cache_json_output(key, out_utf8, out_cap, out_required_len, || {
                    let chart: ParetoBenchmarkChart =
                        serde_json::from_str(chart_str).map_err(|err| {
                            (
                                VF_ERR_INVALID_VALUE,
                                format!("invalid ParetoBenchmarkChart JSON: {err}"),
                            )
                        })?;
                    Ok(if as_interactive_html {
                        render_pareto_html(&chart)
                    } else {
                        let metric = match metric_tag {
                            1 => ChartYMetric::ZeroEdit,
                            2 => ChartYMetric::Verbatim,
                            _ => ChartYMetric::Accuracy,
                        };
                        render_pareto_svg(&chart, metric)
                    })
                })
            }
        }
    })
}

#[cfg(all(test, not(target_os = "ios")))]
mod tests {
    use super::*;
    use crate::VF_OK;
    use std::ffi::CString;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    unsafe extern "C" fn mock_c_transcribe_asr(
        user_data: *mut c_void,
        _asr_model_tag: u32,
        _pcm_16k_f32: *const f32,
        sample_count: usize,
        _hotwords_json_utf8: *const c_char,
        _hotwords_json_len: usize,
        out_transcript_utf8: *mut c_char,
        out_cap: usize,
        out_written: *mut usize,
        out_latency_ms: *mut f64,
    ) -> i32 {
        assert!(sample_count > 0);
        let counter = unsafe { &*(user_data as *const AtomicUsize) };
        counter.fetch_add(1, Ordering::SeqCst);
        let msg = "嗯把借口文档推到给特哈布";
        unsafe {
            *out_written = msg.len();
            *out_latency_ms = 12.5;
        }
        if out_cap <= msg.len() {
            return VF_ERR_BUFFER_TOO_SMALL;
        }
        unsafe {
            ptr::copy_nonoverlapping(msg.as_ptr(), out_transcript_utf8.cast::<u8>(), msg.len());
            *out_transcript_utf8.add(msg.len()) = 0;
        }
        VF_OK
    }

    unsafe extern "C" fn mock_c_polish_slm(
        _user_data: *mut c_void,
        _qwen_backend_tag: u32,
        _raw_utf8: *const c_char,
        _raw_len: usize,
        _profile_tag: u32,
        _selected_utf8: *const c_char,
        _selected_len: usize,
        out_polished_utf8: *mut c_char,
        out_cap: usize,
        out_written: *mut usize,
        out_latency_ms: *mut f64,
    ) -> i32 {
        let msg = "把接口文档推到 GitHub。";
        unsafe {
            *out_written = msg.len();
            *out_latency_ms = 35.0;
        }
        if out_cap <= msg.len() {
            return VF_ERR_BUFFER_TOO_SMALL;
        }
        unsafe {
            ptr::copy_nonoverlapping(msg.as_ptr(), out_polished_utf8.cast::<u8>(), msg.len());
            *out_polished_utf8.add(msg.len()) = 0;
        }
        VF_OK
    }

    #[test]
    fn c99_eval_ffi_resizes_buffers_runs_host_vtable_and_enforces_secure_shield() {
        let asr_calls = AtomicUsize::new(0);
        let bridge = VfEvalHostBridgeVTable {
            user_data: (&asr_calls as *const AtomicUsize).cast_mut().cast::<c_void>(),
            transcribe_asr: Some(mock_c_transcribe_asr),
            polish_slm: Some(mock_c_polish_slm),
        };

        let req_json = serde_json::json!({
            "clip_id": "ffi-utt-01",
            "samples_16k": vec![0.1_f32; 1_600],
            "audio_needs_conditioning": false,
            "asr_targets": [
                { "kind": "local", "selection": "core_ml_sense_voice_ane" }
            ],
            "polish_targets": [
                { "kind": "deterministic_fast_polish" },
                { "kind": "local_slm", "backend": "core_ml_qwen_ane" }
            ],
            "locale": "zh-CN",
            "expected_transcript": "把接口文档推到 GitHub。"
        })
        .to_string();

        let mut required_len = 0_usize;
        let rc_probe = unsafe {
            vf_eval_run_utterance_json(
                req_json.as_ptr().cast::<c_char>(),
                req_json.len(),
                &bridge,
                ptr::null_mut(),
                0,
                &mut required_len,
            )
        };
        assert_eq!(rc_probe, VF_ERR_BUFFER_TOO_SMALL);
        assert!(required_len > 64);

        let mut out_buf = vec![0 as c_char; required_len];
        let rc_ok = unsafe {
            vf_eval_run_utterance_json(
                req_json.as_ptr().cast::<c_char>(),
                req_json.len(),
                &bridge,
                out_buf.as_mut_ptr(),
                out_buf.len(),
                &mut required_len,
            )
        };
        assert_eq!(rc_ok, VF_OK);
        let json_out = unsafe {
            core::str::from_utf8(slice::from_raw_parts(
                out_buf.as_ptr().cast::<u8>(),
                required_len,
            ))
            .unwrap()
        };
        let parsed: serde_json::Value = serde_json::from_str(json_out).unwrap();
        assert_eq!(parsed["cells"].as_array().unwrap().len(), 2);
        assert_eq!(
            parsed["cells"][1]["metrics"]["zero_edit"].as_bool(),
            Some(true)
        );
        assert_eq!(asr_calls.load(Ordering::SeqCst), 1);

        let tmp_dir = std::env::temp_dir().join(format!(
            "vf-ffi-eval-{}",
            voxflow_eval::unix_now_ms()
        ));
        let dir_cstr = CString::new(tmp_dir.to_string_lossy().as_bytes()).unwrap();
        let cfg_str = r#"{"magpie":{"base_url":"http://127.0.0.1:3425/v1","api_key":"magpie-voxflow","timeout_ms":30000},"selected_magpie_asr_models":["openai/gpt-4o-transcribe"]}"#;
        let rc_save_cfg = unsafe {
            vf_eval_save_workbench_config_json(
                dir_cstr.as_ptr(),
                cfg_str.as_ptr().cast::<c_char>(),
                cfg_str.len(),
            )
        };
        assert_eq!(rc_save_cfg, VF_OK);

        let mut cfg_buf = vec![0 as c_char; 1_024];
        let mut cfg_len = 0_usize;
        let rc_load_cfg = unsafe {
            vf_eval_load_workbench_config_json(
                dir_cstr.as_ptr(),
                cfg_buf.as_mut_ptr(),
                cfg_buf.len(),
                &mut cfg_len,
            )
        };
        assert_eq!(rc_load_cfg, VF_OK);
        let loaded_str = unsafe {
            core::str::from_utf8(slice::from_raw_parts(cfg_buf.as_ptr().cast::<u8>(), cfg_len))
                .unwrap()
        };
        assert!(loaded_str.contains("openai/gpt-4o-transcribe"));

        let secure_case = serde_json::json!({
            "eval_set_dir": tmp_dir,
            "is_secure_field": true,
            "dsp_pcm_16k": vec![0.1_f32; 800],
            "raw_transcript": "pw",
            "polished_output": "pw",
            "expected_exact": "pw"
        })
        .to_string();
        let mut sec_len = 0_usize;
        let rc_sec = unsafe {
            vf_eval_save_feedback_case_json(
                secure_case.as_ptr().cast::<c_char>(),
                secure_case.len(),
                cfg_buf.as_mut_ptr(),
                cfg_buf.len(),
                &mut sec_len,
            )
        };
        assert_eq!(rc_sec, VF_ERR_INVALID_VALUE);

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
