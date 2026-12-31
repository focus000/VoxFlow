//! Exception-free C99 ABI (`libvoxflow_ffi`) for Linux (Fcitx5/IBus/GTK),
//! Windows (Win32/TSF), and macOS/iOS (Swift 6.3 CoreML ANE `VfNeuralBackendVTable`).

use core::ffi::{c_char, c_void, CStr};
use std::cell::RefCell;
use std::ffi::CString;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use voxflow_bean::{
    BeanController, BeanDriveOutcome, BeanPairingStore, BeanTransportCmd,
};
use voxflow_core::{
    sanitize_meter_bars, truncate_utf8_grapheme_safe, AppContextProfile, ChineseScriptVariant,
    CommitObservation, HudViewModel, InjectionOutcome, LexiconEntry, Millis, OrchestratorObserver,
    PassthroughPolishBackend, PolishBackend, PolishRequest, PolishResult, PolishTierUsed,
    QwenPolishMode, RawTranscript, SampleRateHz, SpeechEngine, SurroundingContext, TextInjector,
    TriggerMode, VadDecision, VadEngine, VoxError, VoxOrchestrator, VoxResult, VoxSessionState,
};
use voxflow_dict::UserLexicon;
use voxflow_polish::{
    apply_inverse_text_normalization, enforce_chinese_script, prune_fillers_and_stutters,
    resolve_self_corrections, strip_meta_commentary, FastPolishEngine, SafetyValidator,
};

mod debug_ffi;
pub use debug_ffi::*;
mod eval_ffi;
pub use eval_ffi::*;

pub const VF_ABI_VERSION: u32 = 1;
pub const VF_HUD_GHOST_BUF_CAP: usize = 512;
pub const VF_HUD_LABEL_BUF_CAP: usize = 16;
pub const VF_BEAN_PERIPHERAL_HINT_CAP: usize = 64;
pub const VF_BEAN_MAC_UTF8_CAP: usize = 24;
pub const VF_BEAN_FIRMWARE_UTF8_CAP: usize = 16;
pub const VF_BEAN_STATUS_UTF8_CAP: usize = 128;

pub const VF_OK: i32 = 0;
pub const VF_ERR_INVALID_VALUE: i32 = -1;
pub const VF_ERR_HARDWARE_PROBE: i32 = -2;
pub const VF_ERR_MODEL_LOAD: i32 = -3;
pub const VF_ERR_INFERENCE: i32 = -4;
pub const VF_ERR_AUDIO_STREAM: i32 = -5;
pub const VF_ERR_CONTEXT_UNAVAILABLE: i32 = -6;
pub const VF_ERR_INJECTION_REJECTED: i32 = -7;
pub const VF_ERR_LEXICON_STORE: i32 = -8;
pub const VF_ERR_CANCELLED: i32 = -9;
pub const VF_ERR_BUFFER_TOO_SMALL: i32 = -10;
pub const VF_ERR_PANIC: i32 = -99;

pub const VF_STATE_IDLE: u32 = 0;
pub const VF_STATE_CAPTURING: u32 = 1;
pub const VF_STATE_POLISHING: u32 = 2;
pub const VF_STATE_INJECTING: u32 = 3;
pub const VF_STATE_COMMITTED_WATCH: u32 = 4;
pub const VF_STATE_NOTICE: u32 = 5;

pub const VF_TRIGGER_PUSH_TO_TALK: u32 = 0;
pub const VF_TRIGGER_TOGGLE_TO_TALK: u32 = 1;
pub const VF_TRIGGER_HANDS_FREE_LOCKED: u32 = 2;

pub const VF_CONTEXT_PROSE_DOCUMENT: u32 = 0;
pub const VF_CONTEXT_CODE_IDE: u32 = 1;
pub const VF_CONTEXT_TERMINAL_CLI: u32 = 2;
pub const VF_CONTEXT_CHAT_MESSAGING: u32 = 3;
pub const VF_CONTEXT_EMAIL: u32 = 4;
pub const VF_CONTEXT_SELECTED_TEXT_COMMAND: u32 = 5;

pub const VF_CHINESE_SCRIPT_AUTO: u32 = 0;
pub const VF_CHINESE_SCRIPT_SIMPLIFIED: u32 = 1;
pub const VF_CHINESE_SCRIPT_TRADITIONAL_TW: u32 = 2;
pub const VF_CHINESE_SCRIPT_TRADITIONAL_HK: u32 = 3;

pub const VF_HUD_COMPACT_176X40: u32 = 0;
pub const VF_HUD_LATCHED_212X40: u32 = 1;
pub const VF_HUD_GHOST_380X88: u32 = 2;

pub const VF_SIGNAL_HIDDEN: u32 = 0;
pub const VF_SIGNAL_REC_VERMILION: u32 = 1;
pub const VF_SIGNAL_LATCHED_AMBER: u32 = 2;
pub const VF_SIGNAL_POLISH_CERULEAN: u32 = 3;
pub const VF_SIGNAL_READY_JADE: u32 = 4;
pub const VF_SIGNAL_ALERT_AMBER: u32 = 5;

pub const VF_BEAN_PHASE_UNPAIRED: u32 = 0;
pub const VF_BEAN_PHASE_SCANNING: u32 = 1;
pub const VF_BEAN_PHASE_CONNECTING: u32 = 2;
pub const VF_BEAN_PHASE_HANDSHAKING: u32 = 3;
pub const VF_BEAN_PHASE_AWAITING_CASE_BUTTON: u32 = 4;
pub const VF_BEAN_PHASE_AUTH_LOCKED: u32 = 5;
pub const VF_BEAN_PHASE_READY_IDLE: u32 = 6;
pub const VF_BEAN_PHASE_STARTING_STREAM: u32 = 7;
pub const VF_BEAN_PHASE_STREAMING_LIVE: u32 = 8;
pub const VF_BEAN_PHASE_DRAINING_TAIL: u32 = 9;

pub const VF_BEAN_CMD_NONE: u32 = 0;
pub const VF_BEAN_CMD_START_SCAN: u32 = 1;
pub const VF_BEAN_CMD_STOP_SCAN: u32 = 2;
pub const VF_BEAN_CMD_CONNECT: u32 = 3;
pub const VF_BEAN_CMD_DISCONNECT: u32 = 4;
pub const VF_BEAN_CMD_WRITE_GATT: u32 = 5;

const MAX_CALLBACK_UTF8_BYTES: usize = 4 * 1024 * 1024;
const INITIAL_CALLBACK_BUF_BYTES: usize = 8_192;

thread_local! {
    static LAST_FFI_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

fn set_last_error(message: impl Into<String>) {
    let raw = message.into().replace('\0', " ");
    let cstr = CString::new(raw).unwrap_or_default();
    LAST_FFI_ERROR.with(|slot| {
        *slot.borrow_mut() = cstr;
    });
}

fn clear_last_error_internal() {
    LAST_FFI_ERROR.with(|slot| {
        *slot.borrow_mut() = CString::default();
    });
}

fn panic_payload_message(payload: &(dyn core::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

fn ffi_guard_status<F>(f: F) -> i32
where
    F: FnOnce() -> Result<(), (i32, String)>,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => {
            clear_last_error_internal();
            VF_OK
        }
        Ok(Err((code, msg))) => {
            set_last_error(msg);
            if code < 0 {
                code
            } else {
                VF_ERR_INVALID_VALUE
            }
        }
        Err(payload) => {
            let detail = panic_payload_message(&*payload);
            set_last_error(format!("panic caught at FFI boundary: {detail}"));
            VF_ERR_PANIC
        }
    }
}

fn ffi_guard_value<T, F>(fallback: T, f: F) -> T
where
    F: FnOnce() -> T,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(val) => val,
        Err(payload) => {
            let detail = panic_payload_message(&*payload);
            set_last_error(format!("panic caught at FFI boundary: {detail}"));
            fallback
        }
    }
}

/// Maps a [`VoxError`] to its negative C99 FFI status code.
pub const fn ffi_error_code(err: &VoxError) -> i32 {
    err.to_ffi_code()
}

fn vox_err_tuple(err: VoxError) -> (i32, String) {
    (err.to_ffi_code(), err.to_string())
}

fn status_to_vox_error(status: i32, stage: &'static str) -> VoxError {
    match status {
        VF_ERR_INVALID_VALUE => VoxError::InvalidValue {
            field: stage,
            reason: format!("callback returned status {status}"),
        },
        VF_ERR_HARDWARE_PROBE => VoxError::HardwareProbe {
            detail: format!("{stage} callback failed ({status})"),
        },
        VF_ERR_MODEL_LOAD => VoxError::ModelLoad {
            model_id: stage.to_owned(),
            detail: format!("callback failed ({status})"),
        },
        VF_ERR_AUDIO_STREAM => VoxError::AudioStream {
            detail: format!("{stage} callback failed ({status})"),
        },
        VF_ERR_CONTEXT_UNAVAILABLE => VoxError::ContextUnavailable {
            detail: format!("{stage} callback failed ({status})"),
        },
        VF_ERR_INJECTION_REJECTED => VoxError::InjectionRejected {
            detail: format!("{stage} callback rejected ({status})"),
        },
        VF_ERR_LEXICON_STORE => VoxError::LexiconStore {
            detail: format!("{stage} callback failed ({status})"),
        },
        _ => VoxError::Inference {
            stage,
            detail: format!("vtable callback failed with code {status}"),
        },
    }
}

/// Focused editor and surrounding caret snapshot supplied at [`vf_session_trigger_down`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VfContextSnapshot {
    pub profile_tag: u32,
    pub chinese_script_tag: u32,
    pub app_name: *const c_char,
    pub app_id: *const c_char,
    pub window_title: *const c_char,
    pub locale: *const c_char,
    pub language_hint: *const c_char,
    pub cursor_before: *const c_char,
    pub cursor_after: *const c_char,
    pub selected_text: *const c_char,
    pub screen_context: *const c_char,
    pub is_secure_field: bool,
    pub supports_inline_preedit: bool,
}

impl Default for VfContextSnapshot {
    fn default() -> Self {
        Self {
            profile_tag: VF_CONTEXT_PROSE_DOCUMENT,
            chinese_script_tag: VF_CHINESE_SCRIPT_AUTO,
            app_name: ptr::null(),
            app_id: ptr::null(),
            window_title: ptr::null(),
            locale: ptr::null(),
            language_hint: ptr::null(),
            cursor_before: ptr::null(),
            cursor_after: ptr::null(),
            selected_text: ptr::null(),
            screen_context: ptr::null(),
            is_secure_field: false,
            supports_inline_preedit: true,
        }
    }
}

/// Render-ready, pointer-free HUD capsule projection emitted via [`VfClientCallbacks::on_hud_update`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VfHudSnapshot {
    pub visible: bool,
    pub can_take_focus: bool,
    pub secure_lock: bool,
    pub ghost_has_top_fade: bool,
    pub state_tag: u32,
    pub trigger_mode: u32,
    pub geometry_tag: u32,
    pub signal_tag: u32,
    pub context_badge_tag: u32,
    pub width_pt: u16,
    pub height_pt: u16,
    pub corner_radius_pt: u16,
    pub ghost_visual_lines: u16,
    pub session_id: u64,
    pub elapsed_ms: u64,
    pub rms_dbfs: f32,
    pub bars: [f32; 9],
    pub ghost_utf8_len: usize,
    pub elapsed_label: [c_char; VF_HUD_LABEL_BUF_CAP],
    pub badge_label: [c_char; VF_HUD_LABEL_BUF_CAP],
    pub ghost_utf8: [c_char; VF_HUD_GHOST_BUF_CAP],
}

impl Default for VfHudSnapshot {
    fn default() -> Self {
        Self {
            visible: false,
            can_take_focus: false,
            secure_lock: false,
            ghost_has_top_fade: false,
            state_tag: VF_STATE_IDLE,
            trigger_mode: VF_TRIGGER_PUSH_TO_TALK,
            geometry_tag: VF_HUD_COMPACT_176X40,
            signal_tag: VF_SIGNAL_HIDDEN,
            context_badge_tag: VF_CONTEXT_PROSE_DOCUMENT,
            width_pt: 176,
            height_pt: 40,
            corner_radius_pt: 20,
            ghost_visual_lines: 0,
            session_id: 0,
            elapsed_ms: 0,
            rms_dbfs: -96.0,
            bars: [0.0; 9],
            ghost_utf8_len: 0,
            elapsed_label: [0; VF_HUD_LABEL_BUF_CAP],
            badge_label: [0; VF_HUD_LABEL_BUF_CAP],
            ghost_utf8: [0; VF_HUD_GHOST_BUF_CAP],
        }
    }
}

pub type VfVadProbFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    pcm_f32: *const f32,
    sample_count: usize,
    sample_rate_hz: u32,
    out_speech_prob: *mut f32,
) -> i32;

pub type VfStreamPushPcmFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    pcm_f32: *const f32,
    sample_count: usize,
    sample_rate_hz: u32,
    out_partial_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> i32;

pub type VfStreamResetFn = unsafe extern "C" fn(user_data: *mut c_void) -> i32;

pub type VfFinalTranscribeFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    out_final_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> i32;

pub type VfNeuralPolishFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    raw_utf8: *const c_char,
    raw_len: usize,
    profile_tag: u32,
    selected_utf8: *const c_char,
    selected_len: usize,
    is_secure_field: bool,
    out_polished_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> i32;

pub type VfDestroyUserDataFn = unsafe extern "C" fn(user_data: *mut c_void);

/// Downward neural inference callback table (e.g., macOS/iOS Swift `CoreMLANEBridge`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfNeuralBackendVTable {
    pub user_data: *mut c_void,
    pub vad_frame_samples: u32,
    pub vad_sample_rate_hz: u32,
    pub vad_prob: Option<VfVadProbFn>,
    pub stream_push_pcm: Option<VfStreamPushPcmFn>,
    pub stream_reset: Option<VfStreamResetFn>,
    pub final_transcribe: Option<VfFinalTranscribeFn>,
    pub neural_polish: Option<VfNeuralPolishFn>,
    pub destroy: Option<VfDestroyUserDataFn>,
}

impl Default for VfNeuralBackendVTable {
    fn default() -> Self {
        Self {
            user_data: ptr::null_mut(),
            vad_frame_samples: 512,
            vad_sample_rate_hz: 16_000,
            vad_prob: None,
            stream_push_pcm: None,
            stream_reset: None,
            final_transcribe: None,
            neural_polish: None,
            destroy: None,
        }
    }
}

pub type VfOnSetPreeditFn =
    unsafe extern "C" fn(user_data: *mut c_void, utf8_ptr: *const c_char, utf8_len: usize) -> i32;

pub type VfOnClearPreeditFn = unsafe extern "C" fn(user_data: *mut c_void) -> i32;

pub type VfOnCommitTextFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    utf8_ptr: *const c_char,
    utf8_len: usize,
    replace_selection: bool,
) -> i32;

pub type VfOnReplaceLastCommitFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    old_utf8_ptr: *const c_char,
    old_utf8_len: usize,
    new_utf8_ptr: *const c_char,
    new_utf8_len: usize,
) -> i32;

pub type VfOnHudUpdateFn =
    unsafe extern "C" fn(user_data: *mut c_void, snapshot: *const VfHudSnapshot);

pub type VfOnClipboardFallbackFn =
    unsafe extern "C" fn(user_data: *mut c_void, utf8_ptr: *const c_char, utf8_len: usize) -> i32;

/// Upward host IME, HUD, undo, and clipboard callbacks.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VfClientCallbacks {
    pub user_data: *mut c_void,
    pub on_set_preedit: Option<VfOnSetPreeditFn>,
    pub on_clear_preedit: Option<VfOnClearPreeditFn>,
    pub on_commit_text: Option<VfOnCommitTextFn>,
    pub on_replace_last_commit: Option<VfOnReplaceLastCommitFn>,
    pub on_hud_update: Option<VfOnHudUpdateFn>,
    pub on_clipboard_fallback: Option<VfOnClipboardFallbackFn>,
    pub destroy: Option<VfDestroyUserDataFn>,
}

struct SharedNeuralVTable(VfNeuralBackendVTable);

unsafe impl Send for SharedNeuralVTable {}
unsafe impl Sync for SharedNeuralVTable {}

impl Drop for SharedNeuralVTable {
    fn drop(&mut self) {
        if let Some(destroy_fn) = self.0.destroy {
            unsafe {
                destroy_fn(self.0.user_data);
            }
        }
    }
}

struct SharedClientCallbacks(VfClientCallbacks);

unsafe impl Send for SharedClientCallbacks {}
unsafe impl Sync for SharedClientCallbacks {}

impl Drop for SharedClientCallbacks {
    fn drop(&mut self) {
        if let Some(destroy_fn) = self.0.destroy {
            unsafe {
                destroy_fn(self.0.user_data);
            }
        }
    }
}

pub(crate) fn read_utf8_from_callback<F>(stage: &'static str, mut call: F) -> VoxResult<String>
where
    F: FnMut(*mut c_char, usize, *mut usize) -> i32,
{
    let mut buf = vec![0u8; INITIAL_CALLBACK_BUF_BYTES];
    let mut written: usize = 0;
    let mut status = call(
        buf.as_mut_ptr().cast::<c_char>(),
        buf.len(),
        &mut written as *mut usize,
    );

    if (status == VF_ERR_BUFFER_TOO_SMALL || (status == VF_OK && written > buf.len()))
        && written > 0
    {
        if written > MAX_CALLBACK_UTF8_BYTES {
            return Err(VoxError::InvalidValue {
                field: stage,
                reason: format!("callback requested excessive buffer size {written}"),
            });
        }
        buf.resize(written + 1, 0);
        written = 0;
        status = call(
            buf.as_mut_ptr().cast::<c_char>(),
            buf.len(),
            &mut written as *mut usize,
        );
    }

    if status < 0 {
        return Err(status_to_vox_error(status, stage));
    }

    let capped = written.min(buf.len());
    let mut bytes = &buf[..capped];
    if bytes.last() == Some(&0) {
        bytes = &bytes[..bytes.len() - 1];
    }

    let text = core::str::from_utf8(bytes).map_err(|_| VoxError::InvalidValue {
        field: stage,
        reason: "callback returned invalid UTF-8 bytes".to_owned(),
    })?;
    Ok(text.to_owned())
}

pub(crate) fn make_nul_terminated_utf8(text: &str) -> (Vec<u8>, usize) {
    let mut buf = Vec::with_capacity(text.len() + 1);
    for &b in text.as_bytes() {
        if b != 0 {
            buf.push(b);
        }
    }
    let len = buf.len();
    buf.push(0);
    (buf, len)
}

struct VTableVadAdapter {
    shared: Arc<SharedNeuralVTable>,
    sample_rate: SampleRateHz,
    frame_samples: usize,
}

impl VadEngine for VTableVadAdapter {
    fn sample_rate(&self) -> SampleRateHz {
        self.sample_rate
    }

    fn frame_samples(&self) -> usize {
        self.frame_samples
    }

    fn reset(&mut self) {}

    fn process_frame(&mut self, pcm_f32: &[f32]) -> VoxResult<VadDecision> {
        let Some(vad_fn) = self.shared.0.vad_prob else {
            return Ok(VadDecision {
                is_speech: false,
                speech_probability: 0.0,
                utterance_ended: false,
            });
        };
        let mut prob: f32 = 0.0;
        let status = unsafe {
            vad_fn(
                self.shared.0.user_data,
                pcm_f32.as_ptr(),
                pcm_f32.len(),
                self.sample_rate.as_u32(),
                &mut prob as *mut f32,
            )
        };
        if status < 0 {
            return Err(status_to_vox_error(status, "vad_prob"));
        }
        if !prob.is_finite() {
            return Err(VoxError::InvalidValue {
                field: "vad_prob",
                reason: "callback returned non-finite speech probability".to_owned(),
            });
        }
        let clamped = prob.clamp(0.0, 1.0);
        Ok(VadDecision {
            is_speech: clamped >= 0.5,
            speech_probability: clamped,
            utterance_ended: false,
        })
    }
}

struct VTableSpeechAdapter {
    shared: Arc<SharedNeuralVTable>,
    last_partial: String,
}

impl SpeechEngine for VTableSpeechAdapter {
    fn set_hotwords(&mut self, _entries: &[LexiconEntry]) -> VoxResult<()> {
        Ok(())
    }

    fn reset_stream(&mut self) -> VoxResult<()> {
        self.last_partial.clear();
        if let Some(reset_fn) = self.shared.0.stream_reset {
            let status = unsafe { reset_fn(self.shared.0.user_data) };
            if status < 0 {
                return Err(status_to_vox_error(status, "stream_reset"));
            }
        }
        Ok(())
    }

    fn push_audio(
        &mut self,
        pcm_f32: &[f32],
        sample_rate: SampleRateHz,
    ) -> VoxResult<Option<RawTranscript>> {
        let Some(push_fn) = self.shared.0.stream_push_pcm else {
            return Ok(None);
        };
        let user_data = self.shared.0.user_data;
        let text = read_utf8_from_callback("stream_push_pcm", |out_ptr, out_cap, out_written| unsafe {
            push_fn(
                user_data,
                pcm_f32.as_ptr(),
                pcm_f32.len(),
                sample_rate.as_u32(),
                out_ptr,
                out_cap,
                out_written,
            )
        })?;
        if text.is_empty() {
            return Ok(None);
        }
        self.last_partial.clone_from(&text);
        Ok(Some(RawTranscript::from_plain_text(text, false)))
    }

    fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
        let Some(final_fn) = self.shared.0.final_transcribe else {
            return Ok(RawTranscript::from_plain_text(
                self.last_partial.clone(),
                true,
            ));
        };
        let user_data = self.shared.0.user_data;
        let text = read_utf8_from_callback("final_transcribe", |out_ptr, out_cap, out_written| unsafe {
            final_fn(user_data, out_ptr, out_cap, out_written)
        })?;
        let resolved = if text.trim().is_empty() && !self.last_partial.is_empty() {
            self.last_partial.clone()
        } else {
            text
        };
        Ok(RawTranscript::from_plain_text(resolved, true))
    }
}

struct VTablePolishAdapter {
    shared: Option<Arc<SharedNeuralVTable>>,
    qwen_mode: Arc<AtomicU32>,
    fast_only_engine: FastPolishEngine,
    ncnn_fallback_engine: FastPolishEngine,
}

impl VTablePolishAdapter {
    fn new(shared: Option<Arc<SharedNeuralVTable>>, qwen_mode: Arc<AtomicU32>) -> Self {
        #[cfg(not(target_os = "ios"))]
        let ncnn_fallback_engine = voxflow_asr::build_local_polish_engine_auto();
        #[cfg(target_os = "ios")]
        let ncnn_fallback_engine = FastPolishEngine::new();
        Self {
            shared,
            qwen_mode,
            fast_only_engine: FastPolishEngine::new(),
            ncnn_fallback_engine,
        }
    }
}

impl PolishBackend for VTablePolishAdapter {
    fn polish(&self, request: &PolishRequest) -> VoxResult<PolishResult> {
        let mode = QwenPolishMode::from_u32(self.qwen_mode.load(Ordering::Acquire))
            .unwrap_or(QwenPolishMode::Auto);
        if request.surrounding.is_secure_field || mode == QwenPolishMode::BypassRaw {
            return PassthroughPolishBackend.polish(request);
        }
        if mode == QwenPolishMode::OffDeterministicOnly {
            return self
                .fast_only_engine
                .polish_with_mode(request, QwenPolishMode::OffDeterministicOnly);
        }

        let start = std::time::Instant::now();
        let fast_result = self
            .fast_only_engine
            .polish_with_mode(request, QwenPolishMode::OffDeterministicOnly)?;
        let slm_needed = mode == QwenPolishMode::ForceOn
            || voxflow_polish::should_invoke_slm_polish(request, fast_result.resolved_backtrack);

        let Some(shared) = self.shared.as_ref() else {
            return if slm_needed {
                self.ncnn_fallback_engine.polish_with_mode(request, mode)
            } else {
                Ok(fast_result)
            };
        };
        let Some(polish_fn) = shared.0.neural_polish else {
            return if slm_needed {
                self.ncnn_fallback_engine.polish_with_mode(request, mode)
            } else {
                Ok(fast_result)
            };
        };

        let (raw_buf, raw_len) = make_nul_terminated_utf8(&request.raw.text);
        let (profile_tag, selected_str) = match &request.profile {
            AppContextProfile::ProseDocument => (VF_CONTEXT_PROSE_DOCUMENT, ""),
            AppContextProfile::CodeIde { .. } => (VF_CONTEXT_CODE_IDE, ""),
            AppContextProfile::TerminalCli => (VF_CONTEXT_TERMINAL_CLI, ""),
            AppContextProfile::ChatMessaging => (VF_CONTEXT_CHAT_MESSAGING, ""),
            AppContextProfile::Email => (VF_CONTEXT_EMAIL, ""),
            AppContextProfile::SelectedTextCommand { selected_text } => {
                (VF_CONTEXT_SELECTED_TEXT_COMMAND, selected_text.as_str())
            }
        };
        let (sel_buf, sel_len) = make_nul_terminated_utf8(selected_str);
        let user_data = shared.0.user_data;
        let is_secure = request.surrounding.is_secure_field;

        let neural_text =
            read_utf8_from_callback("neural_polish", |out_ptr, out_cap, out_written| unsafe {
                polish_fn(
                    user_data,
                    raw_buf.as_ptr().cast::<c_char>(),
                    raw_len,
                    profile_tag,
                    sel_buf.as_ptr().cast::<c_char>(),
                    sel_len,
                    is_secure,
                    out_ptr,
                    out_cap,
                    out_written,
                )
            })?;

        let neural_trimmed = neural_text.trim();
        let raw_trimmed = request.raw.text.trim();
        if neural_trimmed.is_empty() {
            return if slm_needed {
                self.ncnn_fallback_engine.polish_with_mode(request, mode)
            } else {
                Ok(fast_result)
            };
        }
        if neural_trimmed == raw_trimmed
            && !matches!(request.profile, AppContextProfile::SelectedTextCommand { .. })
        {
            return Ok(fast_result);
        }

        let clean_surr = voxflow_ctx::sanitize_surrounding_context(&request.surrounding);
        let script_variant =
            voxflow_ctx::infer_chinese_script(&clean_surr.locale, clean_surr.chinese_script);
        let stripped = strip_meta_commentary(neural_trimmed);
        let locked = enforce_chinese_script(stripped.trim(), script_variant);

        if matches!(request.profile, AppContextProfile::SelectedTextCommand { .. }) {
            if locked.is_empty() {
                return if slm_needed {
                    self.ncnn_fallback_engine.polish_with_mode(request, mode)
                } else {
                    Ok(fast_result)
                };
            }
            return Ok(PolishResult {
                polished_text: locked,
                tier_used: PolishTierUsed::Tier3SpeculativeSlm,
                latency: Millis::new(start.elapsed().as_millis() as u64),
                applied_lexicon_terms: fast_result.applied_lexicon_terms,
                stripped_filler_count: fast_result.stripped_filler_count,
                resolved_backtrack: fast_result.resolved_backtrack,
            });
        }

        if locked.is_empty() {
            return Ok(fast_result);
        }

        let pruned = prune_fillers_and_stutters(&request.raw.text, &clean_surr.locale);
        let itn_applied = apply_inverse_text_normalization(&pruned.text);
        let backtracked = resolve_self_corrections(&itn_applied);
        let report = SafetyValidator::validate(
            request,
            &backtracked.text,
            &locked,
            &fast_result.polished_text,
            true,
        );
        if report.reverted_to_safe_fallback {
            return Ok(fast_result);
        }

        Ok(PolishResult {
            polished_text: report.approved_text,
            tier_used: if slm_needed {
                PolishTierUsed::Tier3SpeculativeSlm
            } else {
                PolishTierUsed::Tier2NeuralEditTagger
            },
            latency: Millis::new(start.elapsed().as_millis() as u64),
            applied_lexicon_terms: fast_result.applied_lexicon_terms,
            stripped_filler_count: fast_result.stripped_filler_count,
            resolved_backtrack: fast_result.resolved_backtrack
                || (slm_needed && mode == QwenPolishMode::Auto),
        })
    }
}

#[derive(Clone)]
struct ClientCallbackAdapter {
    shared: Arc<SharedClientCallbacks>,
}

impl TextInjector for ClientCallbackAdapter {
    fn update_preedit(&mut self, text: &str) -> VoxResult<()> {
        if let Some(cb) = self.shared.0.on_set_preedit {
            let (buf, len) = make_nul_terminated_utf8(text);
            let status =
                unsafe { cb(self.shared.0.user_data, buf.as_ptr().cast::<c_char>(), len) };
            if status < 0 {
                return Err(status_to_vox_error(status, "on_set_preedit"));
            }
        }
        Ok(())
    }

    fn clear_preedit(&mut self) -> VoxResult<()> {
        if let Some(cb) = self.shared.0.on_clear_preedit {
            let status = unsafe { cb(self.shared.0.user_data) };
            if status < 0 {
                return Err(status_to_vox_error(status, "on_clear_preedit"));
            }
        }
        Ok(())
    }

    fn commit_text(&mut self, text: &str, replace_selection: bool) -> VoxResult<InjectionOutcome> {
        let Some(cb) = self.shared.0.on_commit_text else {
            return Ok(InjectionOutcome::CommittedNativeIme);
        };
        let (buf, len) = make_nul_terminated_utf8(text);
        let status = unsafe {
            cb(
                self.shared.0.user_data,
                buf.as_ptr().cast::<c_char>(),
                len,
                replace_selection,
            )
        };
        if status == VF_OK {
            Ok(InjectionOutcome::CommittedNativeIme)
        } else {
            Ok(InjectionOutcome::RejectedCopiedOnly)
        }
    }
}

impl OrchestratorObserver for ClientCallbackAdapter {
    fn on_hud_update(&mut self, snapshot: &HudViewModel) {
        if let Some(cb) = self.shared.0.on_hud_update {
            let c_snap = project_c_hud_snapshot(snapshot, VF_STATE_IDLE, None);
            unsafe {
                cb(self.shared.0.user_data, &c_snap as *const VfHudSnapshot);
            }
        }
    }

    fn on_replace_last_commit(&mut self, old_text: &str, new_text: &str) -> VoxResult<()> {
        if let Some(cb) = self.shared.0.on_replace_last_commit {
            let (old_buf, old_len) = make_nul_terminated_utf8(old_text);
            let (new_buf, new_len) = make_nul_terminated_utf8(new_text);
            let status = unsafe {
                cb(
                    self.shared.0.user_data,
                    old_buf.as_ptr().cast::<c_char>(),
                    old_len,
                    new_buf.as_ptr().cast::<c_char>(),
                    new_len,
                )
            };
            if status < 0 {
                return Err(status_to_vox_error(status, "on_replace_last_commit"));
            }
        }
        Ok(())
    }

    fn on_clipboard_fallback(&mut self, text: &str) -> VoxResult<()> {
        if let Some(cb) = self.shared.0.on_clipboard_fallback {
            let (buf, len) = make_nul_terminated_utf8(text);
            let status =
                unsafe { cb(self.shared.0.user_data, buf.as_ptr().cast::<c_char>(), len) };
            if status < 0 {
                return Err(status_to_vox_error(status, "on_clipboard_fallback"));
            }
        }
        Ok(())
    }
}

/// Opaque FFI session handle owning a [`VoxOrchestrator`].
pub struct VfSessionHandle {
    pub(crate) orchestrator: VoxOrchestrator,
    pub(crate) qwen_mode_atomic: Arc<AtomicU32>,
}

impl VfSessionHandle {
    /// Wraps a pre-configured Rust [`VoxOrchestrator`] into a heap-allocated FFI handle.
    pub fn into_raw(orchestrator: VoxOrchestrator) -> *mut Self {
        let initial_tag = orchestrator.qwen_polish_mode().discriminant_u32();
        Box::into_raw(Box::new(Self {
            orchestrator,
            qwen_mode_atomic: Arc::new(AtomicU32::new(initial_tag)),
        }))
    }

    pub const fn orchestrator(&self) -> &VoxOrchestrator {
        &self.orchestrator
    }

    pub fn orchestrator_mut(&mut self) -> &mut VoxOrchestrator {
        &mut self.orchestrator
    }
}

fn state_to_tag(state: &VoxSessionState) -> u32 {
    match state {
        VoxSessionState::Idle => VF_STATE_IDLE,
        VoxSessionState::Capturing { .. } => VF_STATE_CAPTURING,
        VoxSessionState::Polishing { .. } => VF_STATE_POLISHING,
        VoxSessionState::Injecting { .. } => VF_STATE_INJECTING,
        VoxSessionState::CommittedWatch { .. } => VF_STATE_COMMITTED_WATCH,
        VoxSessionState::Notice { .. } => VF_STATE_NOTICE,
    }
}

fn trigger_mode_to_tag(mode: Option<TriggerMode>) -> u32 {
    match mode {
        Some(TriggerMode::PushToTalk) | None => VF_TRIGGER_PUSH_TO_TALK,
        Some(TriggerMode::ToggleToTalk) => VF_TRIGGER_TOGGLE_TO_TALK,
        Some(TriggerMode::HandsFreeLocked) => VF_TRIGGER_HANDS_FREE_LOCKED,
    }
}

fn copy_str_to_fixed_c_buf<const N: usize>(src: &str, dst: &mut [c_char; N]) -> usize {
    dst.fill(0);
    if N == 0 {
        return 0;
    }
    let truncated = truncate_utf8_grapheme_safe(src, N - 1);
    for (i, &b) in truncated.as_bytes().iter().enumerate() {
        dst[i] = b as c_char;
    }
    truncated.len()
}

fn project_c_hud_snapshot(
    vm: &HudViewModel,
    fallback_state_tag: u32,
    explicit_state: Option<&VoxSessionState>,
) -> VfHudSnapshot {
    let mut out = VfHudSnapshot {
        visible: vm.visible,
        can_take_focus: vm.can_take_focus,
        secure_lock: vm.secure_lock,
        ghost_has_top_fade: vm.ghost_has_top_fade,
        state_tag: explicit_state.map_or_else(
            || {
                if !vm.visible {
                    fallback_state_tag
                } else {
                    match vm.signal {
                        voxflow_core::HudSignalKind::Hidden => VF_STATE_IDLE,
                        voxflow_core::HudSignalKind::RecordingVermilion
                        | voxflow_core::HudSignalKind::LatchedAmber => VF_STATE_CAPTURING,
                        voxflow_core::HudSignalKind::PolishingCerulean => VF_STATE_POLISHING,
                        voxflow_core::HudSignalKind::ReadyJade
                        | voxflow_core::HudSignalKind::AlertAmber => VF_STATE_NOTICE,
                    }
                }
            },
            state_to_tag,
        ),
        trigger_mode: trigger_mode_to_tag(vm.trigger_mode),
        geometry_tag: vm.geometry.discriminant_u32(),
        signal_tag: vm.signal.discriminant_u32(),
        context_badge_tag: vm.context_badge.discriminant_u32(),
        width_pt: vm.width_pt,
        height_pt: vm.height_pt,
        corner_radius_pt: vm.corner_radius_pt,
        ghost_visual_lines: vm.ghost_visual_lines.min(u16::MAX as usize) as u16,
        session_id: vm.session_id.map_or(0, |id| id.as_u64()),
        elapsed_ms: vm.elapsed.as_u64(),
        rms_dbfs: vm.rms_db.as_f32(),
        bars: vm.bars,
        ghost_utf8_len: 0,
        elapsed_label: [0; VF_HUD_LABEL_BUF_CAP],
        badge_label: [0; VF_HUD_LABEL_BUF_CAP],
        ghost_utf8: [0; VF_HUD_GHOST_BUF_CAP],
    };
    copy_str_to_fixed_c_buf(&vm.elapsed_tabular, &mut out.elapsed_label);
    copy_str_to_fixed_c_buf(&vm.badge_label, &mut out.badge_label);
    out.ghost_utf8_len = copy_str_to_fixed_c_buf(&vm.ghost_text, &mut out.ghost_utf8);
    out
}

pub(crate) unsafe fn parse_opt_cstr(
    ptr: *const c_char,
    field: &'static str,
) -> Result<Option<String>, (i32, String)> {
    if ptr.is_null() {
        return Ok(None);
    }
    let cstr = unsafe { CStr::from_ptr(ptr) };
    let utf8 = cstr.to_str().map_err(|_| {
        (
            VF_ERR_INVALID_VALUE,
            format!("invalid UTF-8 string in field '{field}'"),
        )
    })?;
    Ok(Some(utf8.to_owned()))
}

pub(crate) unsafe fn parse_utf8_slice<'a>(
    ptr: *const c_char,
    len: usize,
    field: &'static str,
) -> Result<&'a str, (i32, String)> {
    if len == 0 {
        return Ok("");
    }
    if ptr.is_null() {
        return Err((
            VF_ERR_INVALID_VALUE,
            format!("NULL pointer with non-zero length in '{field}'"),
        ));
    }
    let bytes = unsafe { slice::from_raw_parts(ptr.cast::<u8>(), len) };
    let trimmed = if bytes.last() == Some(&0) {
        &bytes[..bytes.len() - 1]
    } else {
        bytes
    };
    core::str::from_utf8(trimmed).map_err(|_| {
        (
            VF_ERR_INVALID_VALUE,
            format!("invalid UTF-8 slice in '{field}'"),
        )
    })
}

unsafe fn parse_context_snapshot(
    ctx_ptr: *const VfContextSnapshot,
) -> Result<(AppContextProfile, SurroundingContext), (i32, String)> {
    if ctx_ptr.is_null() {
        let surr = SurroundingContext {
            supports_inline_preedit: true,
            ..SurroundingContext::default()
        };
        return Ok((AppContextProfile::ProseDocument, surr));
    }

    let raw = unsafe { &*ctx_ptr };
    let app_name = unsafe { parse_opt_cstr(raw.app_name, "app_name")? }.unwrap_or_default();
    let app_id = unsafe { parse_opt_cstr(raw.app_id, "app_id")? }.unwrap_or_default();
    let window_title =
        unsafe { parse_opt_cstr(raw.window_title, "window_title")? }.unwrap_or_default();
    let locale = unsafe { parse_opt_cstr(raw.locale, "locale")? }.unwrap_or_default();
    let language_hint = unsafe { parse_opt_cstr(raw.language_hint, "language_hint")? };
    let cursor_before =
        unsafe { parse_opt_cstr(raw.cursor_before, "cursor_before")? }.unwrap_or_default();
    let cursor_after =
        unsafe { parse_opt_cstr(raw.cursor_after, "cursor_after")? }.unwrap_or_default();
    let selected_text = unsafe { parse_opt_cstr(raw.selected_text, "selected_text")? };
    let screen_context = unsafe { parse_opt_cstr(raw.screen_context, "screen_context")? };

    let chinese_script = match raw.chinese_script_tag {
        VF_CHINESE_SCRIPT_AUTO => None,
        VF_CHINESE_SCRIPT_SIMPLIFIED => Some(ChineseScriptVariant::Simplified),
        VF_CHINESE_SCRIPT_TRADITIONAL_TW => Some(ChineseScriptVariant::TraditionalTw),
        VF_CHINESE_SCRIPT_TRADITIONAL_HK => Some(ChineseScriptVariant::TraditionalHk),
        other => {
            return Err((
                VF_ERR_INVALID_VALUE,
                format!("unknown chinese_script_tag {other}"),
            ));
        }
    };

    let profile = match raw.profile_tag {
        VF_CONTEXT_PROSE_DOCUMENT => AppContextProfile::ProseDocument,
        VF_CONTEXT_CODE_IDE => AppContextProfile::CodeIde { language_hint },
        VF_CONTEXT_TERMINAL_CLI => AppContextProfile::TerminalCli,
        VF_CONTEXT_CHAT_MESSAGING => AppContextProfile::ChatMessaging,
        VF_CONTEXT_EMAIL => AppContextProfile::Email,
        VF_CONTEXT_SELECTED_TEXT_COMMAND => AppContextProfile::SelectedTextCommand {
            selected_text: selected_text.clone().unwrap_or_default(),
        },
        other => {
            return Err((
                VF_ERR_INVALID_VALUE,
                format!("unknown profile_tag {other}"),
            ));
        }
    };

    let surrounding = SurroundingContext {
        app_name,
        app_id,
        window_title,
        locale,
        chinese_script,
        cursor_before,
        cursor_after,
        selected_text,
        screen_context,
        screen_names: Vec::new(),
        workspace_files: Vec::new(),
        is_secure_field: raw.is_secure_field,
        supports_inline_preedit: raw.supports_inline_preedit,
    };

    Ok((profile, surrounding))
}

unsafe fn mut_handle<'a>(
    handle: *mut VfSessionHandle,
) -> Result<&'a mut VfSessionHandle, (i32, String)> {
    if handle.is_null() {
        return Err((
            VF_ERR_INVALID_VALUE,
            "VfSessionHandle pointer is NULL".to_owned(),
        ));
    }
    Ok(unsafe { &mut *handle })
}

/// Returns the VoxFlow C99 ABI major version (`1`).
#[no_mangle]
pub extern "C" fn vf_ffi_abi_version() -> u32 {
    VF_ABI_VERSION
}

/// Returns a NUL-terminated UTF-8 description of the last error on the calling thread.
#[no_mangle]
pub extern "C" fn vf_last_error_ptr() -> *const c_char {
    ffi_guard_value(c"".as_ptr(), || {
        LAST_FFI_ERROR.with(|slot| slot.borrow().as_ptr())
    })
}

/// Copies the calling thread's last UTF-8 error message into `out_buf` and returns its byte length.
#[no_mangle]
pub unsafe extern "C" fn vf_last_error_copy(out_buf: *mut c_char, buf_cap: usize) -> usize {
    ffi_guard_value(0usize, || {
        LAST_FFI_ERROR.with(|slot| {
            let borrowed = slot.borrow();
            let bytes = borrowed.as_bytes();
            if !out_buf.is_null() && buf_cap > 0 {
                let copy_len = bytes.len().min(buf_cap - 1);
                unsafe {
                    ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf.cast::<u8>(), copy_len);
                    *out_buf.add(copy_len) = 0;
                }
            }
            bytes.len()
        })
    })
}

/// Clears the calling thread's last recorded FFI error message.
#[no_mangle]
pub extern "C" fn vf_clear_last_error() {
    ffi_guard_value((), clear_last_error_internal);
}

/// Returns `true` iff `raw_utf8` and `profile_tag` require Tier-3 neural SLM polish rather than `< 0.05ms` deterministic Tier-1/2 rules.
#[no_mangle]
pub unsafe extern "C" fn vf_should_invoke_slm_polish(
    raw_utf8: *const c_char,
    raw_len: usize,
    profile_tag: u32,
    is_secure_field: bool,
) -> bool {
    ffi_guard_value(false, || {
        if is_secure_field || raw_utf8.is_null() || raw_len == 0 {
            return false;
        }
        if profile_tag == VF_CONTEXT_SELECTED_TEXT_COMMAND {
            return true;
        }
        let bytes = unsafe { slice::from_raw_parts(raw_utf8.cast::<u8>(), raw_len) };
        let Ok(raw_text) = core::str::from_utf8(bytes) else {
            return false;
        };
        let profile = match profile_tag {
            VF_CONTEXT_CODE_IDE => AppContextProfile::CodeIde {
                language_hint: None,
            },
            VF_CONTEXT_TERMINAL_CLI => AppContextProfile::TerminalCli,
            VF_CONTEXT_CHAT_MESSAGING => AppContextProfile::ChatMessaging,
            VF_CONTEXT_EMAIL => AppContextProfile::Email,
            VF_CONTEXT_SELECTED_TEXT_COMMAND => AppContextProfile::SelectedTextCommand {
                selected_text: String::new(),
            },
            _ => AppContextProfile::ProseDocument,
        };
        let pruned = prune_fillers_and_stutters(raw_text, "");
        let itn = apply_inverse_text_normalization(&pruned.text);
        let backtracked = resolve_self_corrections(&itn);
        let req = PolishRequest {
            session_id: voxflow_core::SessionId::INITIAL,
            raw: RawTranscript::from_plain_text(raw_text, true),
            profile,
            surrounding: SurroundingContext {
                is_secure_field,
                ..SurroundingContext::default()
            },
            lexicon: Vec::new(),
            budget: Millis::FAST_POLISH_BUDGET,
        };
        voxflow_polish::should_invoke_slm_polish(&req, backtracked.resolved_any)
    })
}

/// Creates a new [`VfSessionHandle`] wired to optional [`VfNeuralBackendVTable`] and [`VfClientCallbacks`].
#[no_mangle]
pub unsafe extern "C" fn vf_session_create(
    neural_vtable: *const VfNeuralBackendVTable,
    client_callbacks: *const VfClientCallbacks,
    out_handle: *mut *mut VfSessionHandle,
) -> i32 {
    ffi_guard_status(|| {
        if out_handle.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_handle pointer must not be NULL".to_owned(),
            ));
        }

        let mut builder = VoxOrchestrator::builder();
        let qwen_mode_atomic = Arc::new(AtomicU32::new(VF_QWEN_MODE_AUTO));

        if !neural_vtable.is_null() {
            let vt = unsafe { *neural_vtable };
            let sr_raw = if vt.vad_sample_rate_hz == 0 {
                16_000
            } else {
                vt.vad_sample_rate_hz
            };
            let vad_sr = SampleRateHz::try_new(sr_raw).map_err(vox_err_tuple)?;
            let frame_samples = if vt.vad_frame_samples == 0 {
                vad_sr.samples_for(Millis::new(32)).max(1)
            } else {
                vt.vad_frame_samples as usize
            };

            let shared = Arc::new(SharedNeuralVTable(vt));

            if vt.vad_prob.is_some() {
                builder = builder.vad_engine(Box::new(VTableVadAdapter {
                    shared: Arc::clone(&shared),
                    sample_rate: vad_sr,
                    frame_samples,
                }));
            }
            if vt.stream_push_pcm.is_some() || vt.final_transcribe.is_some() {
                builder = builder.speech_engine(Box::new(VTableSpeechAdapter {
                    shared: Arc::clone(&shared),
                    last_partial: String::new(),
                }));
            }
            builder = builder.polish_backend(Box::new(VTablePolishAdapter::new(
                Some(shared),
                Arc::clone(&qwen_mode_atomic),
            )));
        } else {
            builder = builder.polish_backend(Box::new(VTablePolishAdapter::new(
                None,
                Arc::clone(&qwen_mode_atomic),
            )));
        }

        if !client_callbacks.is_null() {
            let cbs = unsafe { *client_callbacks };
            let adapter = ClientCallbackAdapter {
                shared: Arc::new(SharedClientCallbacks(cbs)),
            };
            builder = builder
                .text_injector(Box::new(adapter.clone()))
                .observer(Box::new(adapter));
        }

        let handle_ptr = Box::into_raw(Box::new(VfSessionHandle {
            orchestrator: builder.build(),
            qwen_mode_atomic,
        }));
        unsafe {
            *out_handle = handle_ptr;
        }
        Ok(())
    })
}

/// Destroys `handle` and invokes any registered `destroy` callbacks (`NULL`-safe).
#[no_mangle]
pub unsafe extern "C" fn vf_session_destroy(handle: *mut VfSessionHandle) {
    ffi_guard_value((), || {
        if !handle.is_null() {
            unsafe {
                drop(Box::from_raw(handle));
            }
        }
    });
}

/// Loads a JSON array of [`LexiconEntry`] items into hotword biasing and [`PolishRequest`] context.
#[no_mangle]
pub unsafe extern "C" fn vf_session_set_hotwords_json(
    handle: *mut VfSessionHandle,
    lexicon_json_utf8: *const c_char,
    json_len: usize,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        let json_str = unsafe { parse_utf8_slice(lexicon_json_utf8, json_len, "lexicon_json")? };
        let raw_entries: Vec<LexiconEntry> = if json_str.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(json_str).map_err(|err| {
                (
                    VF_ERR_INVALID_VALUE,
                    format!("invalid LexiconEntry JSON array: {err}"),
                )
            })?
        };
        let enriched = UserLexicon::from_entries(raw_entries).entries().to_vec();
        session
            .orchestrator
            .set_lexicon(enriched)
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Handles hotkey/voice-pill press at `now_ms`, starting capture + `300ms` pre-roll at `0ms`.
#[no_mangle]
pub unsafe extern "C" fn vf_session_trigger_down(
    handle: *mut VfSessionHandle,
    now_ms: u64,
    ctx: *const VfContextSnapshot,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        let (profile, surrounding) = unsafe { parse_context_snapshot(ctx)? };
        session
            .orchestrator
            .trigger_down(Millis::new(now_ms), profile, surrounding)
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Handles hotkey/voice-pill release (`< 220ms` latches Toggle; `>= 220ms` PTT seals utterance).
#[no_mangle]
pub unsafe extern "C" fn vf_session_trigger_up(handle: *mut VfSessionHandle, now_ms: u64) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        session
            .orchestrator
            .trigger_up(Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Enters `HandsFreeLocked` mode via double-tap.
#[no_mangle]
pub unsafe extern "C" fn vf_session_double_tap(handle: *mut VfSessionHandle, now_ms: u64) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        session
            .orchestrator
            .trigger_double_tap(Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Enters `HandsFreeLocked` mode via iOS Voice Bar swipe-up lock gesture.
#[no_mangle]
pub unsafe extern "C" fn vf_session_swipe_up_lock(
    handle: *mut VfSessionHandle,
    now_ms: u64,
    ctx: *const VfContextSnapshot,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        let (profile, surrounding) = unsafe { parse_context_snapshot(ctx)? };
        session
            .orchestrator
            .swipe_up_lock(Millis::new(now_ms), profile, surrounding)
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Universal `< 1ms` `Esc` cancel from any state, clearing preedit, stopping mic, and bumping `SessionId`.
#[no_mangle]
pub unsafe extern "C" fn vf_session_cancel(handle: *mut VfSessionHandle, now_ms: u64) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        session
            .orchestrator
            .cancel(Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Commits active `ToggleToTalk` or `HandsFreeLocked` speech on `Enter`.
#[no_mangle]
pub unsafe extern "C" fn vf_session_enter_pressed(
    handle: *mut VfSessionHandle,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        session
            .orchestrator
            .enter_pressed(Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Feeds standby PCM samples into the `300ms` pre-roll ring buffer while idle.
#[no_mangle]
pub unsafe extern "C" fn vf_session_feed_preroll_pcm(
    handle: *mut VfSessionHandle,
    pcm_f32: *const f32,
    sample_count: usize,
    sample_rate_hz: u32,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        let sr = SampleRateHz::try_new(sample_rate_hz).map_err(vox_err_tuple)?;
        if sample_count == 0 {
            return Ok(());
        }
        if pcm_f32.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "pcm_f32 pointer is NULL with non-zero sample_count".to_owned(),
            ));
        }
        let samples = unsafe { slice::from_raw_parts(pcm_f32, sample_count) };
        session.orchestrator.feed_preroll_pcm(samples, sr);
        Ok(())
    })
}

/// Streams live PCM audio samples (`16 kHz` nominal or resampled) into VAD, meter, and streaming ASR.
#[no_mangle]
pub unsafe extern "C" fn vf_session_push_audio(
    handle: *mut VfSessionHandle,
    pcm_f32: *const f32,
    sample_count: usize,
    sample_rate_hz: u32,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        let sr = SampleRateHz::try_new(sample_rate_hz).map_err(vox_err_tuple)?;
        if sample_count == 0 {
            return Ok(());
        }
        if pcm_f32.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "pcm_f32 pointer is NULL with non-zero sample_count".to_owned(),
            ));
        }
        let samples = unsafe { slice::from_raw_parts(pcm_f32, sample_count) };
        session
            .orchestrator
            .push_audio(samples, sr, Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Overrides the 9 HUD waveform meter bars (`[0.0, 1.0]`), or clears custom bars when `bars_9` is `NULL`.
#[no_mangle]
pub unsafe extern "C" fn vf_session_set_custom_meter_bars(
    handle: *mut VfSessionHandle,
    bars_9: *const f32,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        if bars_9.is_null() {
            session.orchestrator.set_custom_meter_bars(None);
            return Ok(());
        }
        let slice = unsafe { slice::from_raw_parts(bars_9, 9) };
        let mut raw = [0.0_f32; 9];
        raw.copy_from_slice(slice);
        session
            .orchestrator
            .set_custom_meter_bars(Some(sanitize_meter_bars(raw)));
        Ok(())
    })
}

/// Executes Two-Stage Undo (`<= 4s`: Stage 1 reverts polished -> raw; Stage 2 deletes raw -> Idle).
#[no_mangle]
pub unsafe extern "C" fn vf_session_undo(handle: *mut VfSessionHandle, now_ms: u64) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        session
            .orchestrator
            .undo(Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Observes post-commit surrounding editor text within `15s` for implicit `UserLexicon` learning.
#[no_mangle]
pub unsafe extern "C" fn vf_session_observe_surrounding_edit(
    handle: *mut VfSessionHandle,
    now_ms: u64,
    edited_utf8: *const c_char,
    edited_len: usize,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        let edited = unsafe { parse_utf8_slice(edited_utf8, edited_len, "edited_utf8")? };
        session
            .orchestrator
            .observe_surrounding_edit(Millis::new(now_ms), edited.to_owned())
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Handles unexpected audio input disconnect (`break-ui` #12), rescuing and committing captured speech.
#[no_mangle]
pub unsafe extern "C" fn vf_session_mic_disconnected(
    handle: *mut VfSessionHandle,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        session
            .orchestrator
            .mic_disconnected(Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Advances monotonic timer checks (`4s` notices, `15s` post-commit watch, HUD elapsed clock).
#[no_mangle]
pub unsafe extern "C" fn vf_session_tick_timer(handle: *mut VfSessionHandle, now_ms: u64) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        session
            .orchestrator
            .tick_timer(Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Returns the current `VfSessionStateTag` (`VF_STATE_IDLE` if `handle` is `NULL`).
#[no_mangle]
pub unsafe extern "C" fn vf_session_state_tag(handle: *const VfSessionHandle) -> u32 {
    ffi_guard_value(VF_STATE_IDLE, || {
        if handle.is_null() {
            return VF_STATE_IDLE;
        }
        let session = unsafe { &*handle };
        state_to_tag(session.orchestrator.state())
    })
}

/// Returns the active `SessionId` (`0` when `Idle` or `Notice` or `handle == NULL`).
#[no_mangle]
pub unsafe extern "C" fn vf_session_current_id(handle: *const VfSessionHandle) -> u64 {
    ffi_guard_value(0u64, || {
        if handle.is_null() {
            return 0;
        }
        let session = unsafe { &*handle };
        session
            .orchestrator
            .state()
            .active_session_id()
            .map_or(0, |id| id.as_u64())
    })
}

/// Returns `true` iff active session audio capture is open (`false` whenever `Idle`).
#[no_mangle]
pub unsafe extern "C" fn vf_session_is_mic_active(handle: *const VfSessionHandle) -> bool {
    ffi_guard_value(false, || {
        if handle.is_null() {
            return false;
        }
        let session = unsafe { &*handle };
        session.orchestrator.is_mic_active()
    })
}

/// Projects the current HUD view-model at `now_ms` into `*out_snapshot`.
#[no_mangle]
pub unsafe extern "C" fn vf_session_get_hud_snapshot(
    handle: *const VfSessionHandle,
    now_ms: u64,
    out_snapshot: *mut VfHudSnapshot,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() || out_snapshot.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "handle and out_snapshot pointers must not be NULL".to_owned(),
            ));
        }
        let session = unsafe { &*handle };
        let vm = session.orchestrator.hud_snapshot(Millis::new(now_ms));
        let tag = state_to_tag(session.orchestrator.state());
        let snap = project_c_hud_snapshot(&vm, tag, Some(session.orchestrator.state()));
        unsafe {
            *out_snapshot = snap;
        }
        Ok(())
    })
}

/// Returns the count of non-secure committed transcripts retained in the recent session history ring.
#[no_mangle]
pub unsafe extern "C" fn vf_session_history_count(handle: *const VfSessionHandle) -> usize {
    ffi_guard_value(0usize, || {
        if handle.is_null() {
            return 0;
        }
        let session = unsafe { &*handle };
        session.orchestrator.recent_history().len()
    })
}

/// Returns the count of queued [`CommitObservation`] records awaiting lexicon ingestion.
#[no_mangle]
pub unsafe extern "C" fn vf_session_observation_count(handle: *const VfSessionHandle) -> usize {
    ffi_guard_value(0usize, || {
        if handle.is_null() {
            return 0;
        }
        let session = unsafe { &*handle };
        session.orchestrator.observations().len()
    })
}

/// Pops the oldest [`CommitObservation`] serialized as UTF-8 JSON into `out_json_buf`.
#[no_mangle]
pub unsafe extern "C" fn vf_session_pop_observation_json(
    handle: *mut VfSessionHandle,
    out_json_buf: *mut c_char,
    buf_cap: usize,
    out_written: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        let session = unsafe { mut_handle(handle)? };
        if out_written.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_written pointer must not be NULL".to_owned(),
            ));
        }

        let Some(front_ref) = session.orchestrator.observations().front() else {
            unsafe {
                *out_written = 0;
            }
            if !out_json_buf.is_null() && buf_cap > 0 {
                unsafe {
                    *out_json_buf = 0;
                }
            }
            return Ok(());
        };

        let serialized = serde_json::to_string(front_ref).map_err(|err| {
            (
                VF_ERR_LEXICON_STORE,
                format!("failed to serialize CommitObservation: {err}"),
            )
        })?;
        let needed = serialized.len();
        unsafe {
            *out_written = needed;
        }

        if out_json_buf.is_null() || buf_cap <= needed {
            return Err((
                VF_ERR_BUFFER_TOO_SMALL,
                format!("buffer capacity {buf_cap} too small for {needed} bytes (+ NUL)"),
            ));
        }

        let _: Option<CommitObservation> = session.orchestrator.pop_observation();
        unsafe {
            ptr::copy_nonoverlapping(serialized.as_ptr(), out_json_buf.cast::<u8>(), needed);
            *out_json_buf.add(needed) = 0;
        }
        Ok(())
    })
}

#[cfg(not(target_os = "ios"))]
fn resample_ffi_pcm_to_16k(pcm: &[f32], src_hz: u32) -> Vec<f32> {
    if pcm.is_empty() || src_hz == 0 {
        return Vec::new();
    }
    if src_hz == 16_000 {
        return pcm.to_vec();
    }
    let ratio = 16_000.0_f64 / f64::from(src_hz);
    let out_len = ((pcm.len() as f64) * ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let src_pos = (idx as f64) / ratio;
        let lo = (src_pos as usize).min(pcm.len() - 1);
        let hi = (lo + 1).min(pcm.len() - 1);
        let frac = (src_pos - lo as f64) as f32;
        out.push(pcm[lo] * (1.0 - frac) + pcm[hi] * frac);
    }
    out
}

#[cfg(not(target_os = "ios"))]
fn write_ffi_utf8_output(
    text: &str,
    out_buf: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> Result<(), (i32, String)> {
    if out_written.is_null() {
        return Err((
            VF_ERR_INVALID_VALUE,
            "out_written pointer must not be NULL".to_owned(),
        ));
    }
    let bytes = text.as_bytes();
    let needed = bytes.len();
    unsafe {
        *out_written = needed;
    }
    if needed == 0 {
        if !out_buf.is_null() && out_cap > 0 {
            unsafe {
                *out_buf = 0;
            }
        }
        return Ok(());
    }
    if out_buf.is_null() || out_cap <= needed {
        return Err((
            VF_ERR_BUFFER_TOO_SMALL,
            format!("buffer capacity {out_cap} too small for {needed} UTF-8 bytes (+ NUL)"),
        ));
    }
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf.cast::<u8>(), needed);
        *out_buf.add(needed) = 0;
    }
    Ok(())
}

/// Opaque FFI handle owning a local multilingual `Silero VAD + Bilingual Zipformer + SenseVoiceSmall` engine.
#[cfg(not(target_os = "ios"))]
pub struct VfMultilingualAsrHandle {
    frame_vad: voxflow_asr::NcnnSileroVad,
    pub(crate) engine: voxflow_asr::NcnnSpeechEngine,
    pending_overflow_partial: Option<String>,
    pending_overflow_final: Option<String>,
}

/// Opaque FFI handle stub on iOS (`< 24 MB` keyboard extension target uses CoreML ANE directly).
#[cfg(target_os = "ios")]
pub struct VfMultilingualAsrHandle {
    _private: [u8; 0],
}

#[cfg(not(target_os = "ios"))]
unsafe fn mut_multilingual_handle<'a>(
    handle: *mut VfMultilingualAsrHandle,
) -> Result<&'a mut VfMultilingualAsrHandle, (i32, String)> {
    if handle.is_null() {
        return Err((
            VF_ERR_INVALID_VALUE,
            "VfMultilingualAsrHandle pointer is NULL".to_owned(),
        ));
    }
    Ok(unsafe { &mut *handle })
}

/// Creates a zero-config multilingual ASR engine from `models_dir_utf8` (auto-discovers when `NULL` or empty).
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_create(
    models_dir_utf8: *const c_char,
    out_handle: *mut *mut VfMultilingualAsrHandle,
) -> i32 {
    ffi_guard_status(|| {
        if out_handle.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_handle pointer must not be NULL".to_owned(),
            ));
        }
        unsafe {
            *out_handle = ptr::null_mut();
        }

        #[cfg(target_os = "ios")]
        {
            let _ = models_dir_utf8;
            Err((
                VF_ERR_MODEL_LOAD,
                "ncnn multilingual ASR engine is disabled on iOS".to_owned(),
            ))
        }

        #[cfg(not(target_os = "ios"))]
        {
            let explicit_dir = unsafe { parse_opt_cstr(models_dir_utf8, "models_dir_utf8")? };
            let (caps, mut profile) = voxflow_hw::auto_profile().map_err(vox_err_tuple)?;
            let paths = match explicit_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(dir_str) => {
                    voxflow_hw::ModelBundlePaths::resolve(std::path::Path::new(dir_str), &profile)
                }
                None => voxflow_hw::ModelBundlePaths::auto_discover(&profile)
                    .map_err(vox_err_tuple)?,
            };

            if paths.sense_voice_bin.is_file()
                && profile.final_model_id.starts_with("streaming-zipformer")
            {
                profile.final_model_id = "sense-voice-int8".to_owned();
            }
            let min_batch_threads = caps.logical_cores.clamp(2, 4);
            if profile.batch_threads < min_batch_threads {
                profile.batch_threads = min_batch_threads;
            }

            let frame_vad =
                voxflow_asr::NcnnSileroVad::from_bundle(&profile, &paths).map_err(vox_err_tuple)?;
            let engine =
                voxflow_asr::NcnnSpeechEngine::from_bundle(profile, &paths).map_err(vox_err_tuple)?;
            let boxed = Box::new(VfMultilingualAsrHandle {
                frame_vad,
                engine,
                pending_overflow_partial: None,
                pending_overflow_final: None,
            });
            unsafe {
                *out_handle = Box::into_raw(boxed);
            }
            Ok(())
        }
    })
}

/// Destroys `handle` and releases loaded `ncnn` model weights (`NULL`-safe).
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_destroy(handle: *mut VfMultilingualAsrHandle) {
    ffi_guard_value((), || {
        if !handle.is_null() {
            unsafe {
                drop(Box::from_raw(handle));
            }
        }
    });
}

/// Evaluates Stage-0 Silero VAD speech probability in `[0.0, 1.0]` for a mono PCM Float32 frame.
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_vad_prob(
    handle: *mut VfMultilingualAsrHandle,
    pcm_f32: *const f32,
    sample_count: usize,
    sample_rate_hz: u32,
    out_speech_prob: *mut f32,
) -> i32 {
    ffi_guard_status(|| {
        if out_speech_prob.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_speech_prob pointer must not be NULL".to_owned(),
            ));
        }

        #[cfg(target_os = "ios")]
        {
            let _ = (handle, pcm_f32, sample_count, sample_rate_hz);
            Err((
                VF_ERR_MODEL_LOAD,
                "ncnn multilingual ASR engine is disabled on iOS".to_owned(),
            ))
        }

        #[cfg(not(target_os = "ios"))]
        {
            let asr = unsafe { mut_multilingual_handle(handle)? };
            let sr = SampleRateHz::try_new(sample_rate_hz).map_err(vox_err_tuple)?;
            if sample_count == 0 {
                unsafe {
                    *out_speech_prob = 0.0;
                }
                return Ok(());
            }
            if pcm_f32.is_null() {
                return Err((
                    VF_ERR_INVALID_VALUE,
                    "pcm_f32 pointer is NULL with non-zero sample_count".to_owned(),
                ));
            }
            let raw = unsafe { slice::from_raw_parts(pcm_f32, sample_count) };
            let pcm_16k = if sr == SampleRateHz::PCM_16KHZ {
                None
            } else {
                Some(resample_ffi_pcm_to_16k(raw, sr.as_u32()))
            };
            let samples = pcm_16k.as_deref().unwrap_or(raw);

            let mut max_prob = 0.0_f32;
            let mut offset = 0usize;
            while offset + 512 <= samples.len() {
                let dec = asr
                    .frame_vad
                    .process_frame(&samples[offset..offset + 512])
                    .map_err(vox_err_tuple)?;
                if dec.speech_probability > max_prob {
                    max_prob = dec.speech_probability;
                }
                offset += 512;
            }
            if offset == 0 && !samples.is_empty() {
                let mut padded = [0.0_f32; 512];
                padded[..samples.len()].copy_from_slice(samples);
                let dec = asr
                    .frame_vad
                    .process_frame(&padded)
                    .map_err(vox_err_tuple)?;
                max_prob = dec.speech_probability;
            }
            unsafe {
                *out_speech_prob = max_prob.clamp(0.0, 1.0);
            }
            Ok(())
        }
    })
}

/// Resets streaming Zipformer encoder/decoder state, Silero VAD state, and utterance PCM buffers.
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_reset(handle: *mut VfMultilingualAsrHandle) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = handle;
            Err((
                VF_ERR_MODEL_LOAD,
                "ncnn multilingual ASR engine is disabled on iOS".to_owned(),
            ))
        }

        #[cfg(not(target_os = "ios"))]
        {
            let asr = unsafe { mut_multilingual_handle(handle)? };
            asr.pending_overflow_partial = None;
            asr.pending_overflow_final = None;
            asr.frame_vad.reset();
            asr.engine.reset_stream().map_err(vox_err_tuple)?;
            Ok(())
        }
    })
}

/// Pushes mono PCM Float32 audio into Bilingual Streaming Zipformer + VAD and writes partial UTF-8 text.
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_push_pcm(
    handle: *mut VfMultilingualAsrHandle,
    pcm_f32: *const f32,
    sample_count: usize,
    sample_rate_hz: u32,
    out_partial_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        if out_written.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_written pointer must not be NULL".to_owned(),
            ));
        }

        #[cfg(target_os = "ios")]
        {
            let _ = (
                handle,
                pcm_f32,
                sample_count,
                sample_rate_hz,
                out_partial_utf8,
                out_cap,
            );
            Err((
                VF_ERR_MODEL_LOAD,
                "ncnn multilingual ASR engine is disabled on iOS".to_owned(),
            ))
        }

        #[cfg(not(target_os = "ios"))]
        {
            let asr = unsafe { mut_multilingual_handle(handle)? };
            if sample_count == 0 {
                if let Some(pending) = asr.pending_overflow_partial.take() {
                    if let Err(err) =
                        write_ffi_utf8_output(&pending, out_partial_utf8, out_cap, out_written)
                    {
                        asr.pending_overflow_partial = Some(pending);
                        return Err(err);
                    }
                    return Ok(());
                }
                return write_ffi_utf8_output("", out_partial_utf8, out_cap, out_written);
            }
            if pcm_f32.is_null() {
                return Err((
                    VF_ERR_INVALID_VALUE,
                    "pcm_f32 pointer is NULL with non-zero sample_count".to_owned(),
                ));
            }
            let sr = SampleRateHz::try_new(sample_rate_hz).map_err(vox_err_tuple)?;
            let samples = unsafe { slice::from_raw_parts(pcm_f32, sample_count) };
            let maybe_tx = asr
                .engine
                .push_audio(samples, sr)
                .map_err(vox_err_tuple)?;
            let partial = maybe_tx.map(|t| t.text).unwrap_or_default();
            asr.pending_overflow_partial = None;
            if let Err(err) = write_ffi_utf8_output(&partial, out_partial_utf8, out_cap, out_written)
            {
                if err.0 == VF_ERR_BUFFER_TOO_SMALL {
                    asr.pending_overflow_partial = Some(partial);
                }
                return Err(err);
            }
            Ok(())
        }
    })
}

/// Finalizes the sealed utterance with SenseVoiceSmall (`VF_LANG_AUTO` `zh/en/ja/ko/yue`) and writes UTF-8 transcript bytes.
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_finalize(
    handle: *mut VfMultilingualAsrHandle,
    out_final_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> i32 {
    ffi_guard_status(|| {
        if out_written.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_written pointer must not be NULL".to_owned(),
            ));
        }

        #[cfg(target_os = "ios")]
        {
            let _ = (handle, out_final_utf8, out_cap);
            Err((
                VF_ERR_MODEL_LOAD,
                "ncnn multilingual ASR engine is disabled on iOS".to_owned(),
            ))
        }

        #[cfg(not(target_os = "ios"))]
        {
            let asr = unsafe { mut_multilingual_handle(handle)? };
            let final_text = if let Some(cached) = asr.pending_overflow_final.take() {
                cached
            } else {
                let tx = asr.engine.finish_utterance().map_err(vox_err_tuple)?;
                asr.frame_vad.reset();
                asr.pending_overflow_partial = None;
                tx.text
            };

            if let Err(err) =
                write_ffi_utf8_output(&final_text, out_final_utf8, out_cap, out_written)
            {
                if err.0 == VF_ERR_BUFFER_TOO_SMALL {
                    asr.pending_overflow_final = Some(final_text);
                }
                return Err(err);
            }
            Ok(())
        }
    })
}

/// Configures user lexicon hotwords (UTF-8 JSON array of [`LexiconEntry`]) on the streaming decoder.
#[no_mangle]
pub unsafe extern "C" fn vf_multilingual_asr_set_hotwords_json(
    handle: *mut VfMultilingualAsrHandle,
    lexicon_json_utf8: *const c_char,
    json_len: usize,
) -> i32 {
    ffi_guard_status(|| {
        #[cfg(target_os = "ios")]
        {
            let _ = (handle, lexicon_json_utf8, json_len);
            Err((
                VF_ERR_MODEL_LOAD,
                "ncnn multilingual ASR engine is disabled on iOS".to_owned(),
            ))
        }

        #[cfg(not(target_os = "ios"))]
        {
            let asr = unsafe { mut_multilingual_handle(handle)? };
            let json_str =
                unsafe { parse_utf8_slice(lexicon_json_utf8, json_len, "lexicon_json")? };
            let raw_entries: Vec<LexiconEntry> = if json_str.trim().is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(json_str).map_err(|err| {
                    (
                        VF_ERR_INVALID_VALUE,
                        format!("invalid LexiconEntry JSON array: {err}"),
                    )
                })?
            };
            let enriched = UserLexicon::from_entries(raw_entries);
            asr.engine
                .set_hotwords(enriched.entries())
                .map_err(vox_err_tuple)?;
            Ok(())
        }
    })
}

/// Opaque FFI handle owning a pure-Rust [`BeanController`] (`Anker Soundcore Work` / `D3200`).
pub struct VfBeanHandle {
    pub(crate) controller: BeanController,
}

/// C99 BLE GATT transport command polled by platform adapters (`CoreBluetooth`, `BlueZ`, `WinRT`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VfBeanTransportCmd {
    pub cmd_tag: u32,
    pub target_mac: [u8; 6],
    pub peripheral_hint: [c_char; VF_BEAN_PERIPHERAL_HINT_CAP],
    pub payload_len: usize,
}

impl Default for VfBeanTransportCmd {
    fn default() -> Self {
        Self {
            cmd_tag: VF_BEAN_CMD_NONE,
            target_mac: [0; 6],
            peripheral_hint: [0; VF_BEAN_PERIPHERAL_HINT_CAP],
            payload_len: 0,
        }
    }
}

/// C99 status and session synchronization projection returned by [`vf_bean_drive_session`] and [`vf_bean_get_status`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VfBeanDriveOutcome {
    pub phase_tag: u32,
    pub bean_battery_pct: i32,
    pub case_battery_pct: i32,
    pub bean_charging: bool,
    pub case_charging: bool,
    pub hot_mic_standby: bool,
    pub bean_capturing_audio: bool,
    pub button_start_requested: bool,
    pub button_commit_requested: bool,
    pub stream_lost: bool,
    pub paired_mac_utf8: [c_char; VF_BEAN_MAC_UTF8_CAP],
    pub firmware_utf8: [c_char; VF_BEAN_FIRMWARE_UTF8_CAP],
    pub status_utf8: [c_char; VF_BEAN_STATUS_UTF8_CAP],
}

impl Default for VfBeanDriveOutcome {
    fn default() -> Self {
        Self {
            phase_tag: VF_BEAN_PHASE_UNPAIRED,
            bean_battery_pct: -1,
            case_battery_pct: -1,
            bean_charging: false,
            case_charging: false,
            hot_mic_standby: false,
            bean_capturing_audio: false,
            button_start_requested: false,
            button_commit_requested: false,
            stream_lost: false,
            paired_mac_utf8: [0; VF_BEAN_MAC_UTF8_CAP],
            firmware_utf8: [0; VF_BEAN_FIRMWARE_UTF8_CAP],
            status_utf8: [0; VF_BEAN_STATUS_UTF8_CAP],
        }
    }
}

unsafe fn mut_bean_handle<'a>(
    handle: *mut VfBeanHandle,
) -> Result<&'a mut VfBeanHandle, (i32, String)> {
    if handle.is_null() {
        return Err((
            VF_ERR_INVALID_VALUE,
            "VfBeanHandle pointer is NULL".to_owned(),
        ));
    }
    Ok(unsafe { &mut *handle })
}

fn project_c_bean_outcome(src: &BeanDriveOutcome) -> VfBeanDriveOutcome {
    let mut out = VfBeanDriveOutcome {
        phase_tag: src.phase.discriminant_u32(),
        bean_battery_pct: src.bean_battery_pct.map_or(-1, i32::from),
        case_battery_pct: src.case_battery_pct.map_or(-1, i32::from),
        bean_charging: src.bean_charging,
        case_charging: src.case_charging,
        hot_mic_standby: src.hot_mic_standby,
        bean_capturing_audio: src.bean_capturing_audio,
        button_start_requested: src.button_start_requested,
        button_commit_requested: src.button_commit_requested,
        stream_lost: src.stream_lost,
        paired_mac_utf8: [0; VF_BEAN_MAC_UTF8_CAP],
        firmware_utf8: [0; VF_BEAN_FIRMWARE_UTF8_CAP],
        status_utf8: [0; VF_BEAN_STATUS_UTF8_CAP],
    };
    if let Some(mac) = src.paired_mac {
        let mac_str = mac.to_string();
        copy_str_to_fixed_c_buf(&mac_str, &mut out.paired_mac_utf8);
    }
    copy_str_to_fixed_c_buf(&src.firmware_version, &mut out.firmware_utf8);
    copy_str_to_fixed_c_buf(&src.status_text, &mut out.status_utf8);
    out
}

/// Creates a [`VfBeanHandle`] backed by `bean_pairing_v1.json` in `storage_dir_utf8` (auto-default when `NULL` or empty).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_create(
    storage_dir_utf8: *const c_char,
    out_handle: *mut *mut VfBeanHandle,
) -> i32 {
    ffi_guard_status(|| {
        if out_handle.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_handle pointer must not be NULL".to_owned(),
            ));
        }
        unsafe {
            *out_handle = ptr::null_mut();
        }
        let dir_opt = unsafe { parse_opt_cstr(storage_dir_utf8, "storage_dir_utf8")? };
        let store = match dir_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(dir) => BeanPairingStore::in_dir(std::path::PathBuf::from(dir)),
            None => BeanPairingStore::auto_default(),
        };
        let controller = BeanController::try_new(store).map_err(vox_err_tuple)?;
        let boxed = Box::new(VfBeanHandle { controller });
        unsafe {
            *out_handle = Box::into_raw(boxed);
        }
        Ok(())
    })
}

/// Destroys `handle` (`NULL`-safe).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_destroy(handle: *mut VfBeanHandle) {
    ffi_guard_value((), || {
        if !handle.is_null() {
            unsafe {
                drop(Box::from_raw(handle));
            }
        }
    });
}

/// Starts an 8-second one-click BLE scan to pair with the strongest nearby Anker Soundcore Work (`D3200`).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_pair_one_click(handle: *mut VfBeanHandle, now_ms: u64) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        bean.controller.pair_one_click(Millis::new(now_ms));
        Ok(())
    })
}

/// Unpairs the stored `D3200`, removes `bean_pairing_v1.json`, and disconnects any active BLE link.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_unpair(handle: *mut VfBeanHandle, now_ms: u64) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        bean.controller
            .unpair(Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Enables or disables `HotMicStandby` (`0 ms` pre-roll audio streaming while connected and idle).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_set_hot_mic_standby(
    handle: *mut VfBeanHandle,
    enabled: bool,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        bean.controller
            .set_hot_mic_standby(enabled, Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Imports `d3200-auth.json` or `BeanBindingCredentials` UTF-8 JSON (`accountId` + 64-char `bindingKeyHex`).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_import_credentials_json(
    handle: *mut VfBeanHandle,
    json_utf8: *const c_char,
    json_len: usize,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        let json_str = unsafe { parse_utf8_slice(json_utf8, json_len, "json_utf8")? };
        bean.controller
            .import_credentials_json(json_str, Millis::new(now_ms))
            .map_err(vox_err_tuple)?;
        Ok(())
    })
}

/// Delivers a BLE scan discovery callback (`mfr_ptr` carries combined `[company_id_le_2B || payload]` bytes).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_on_discovered(
    handle: *mut VfBeanHandle,
    peripheral_id_utf8: *const c_char,
    local_name_utf8: *const c_char,
    rssi: i16,
    service_matched: bool,
    mfr_ptr: *const u8,
    mfr_len: usize,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        let peripheral_id = unsafe { parse_opt_cstr(peripheral_id_utf8, "peripheral_id_utf8")? }
            .unwrap_or_default();
        let local_name = unsafe { parse_opt_cstr(local_name_utf8, "local_name_utf8")? };
        let mfr_slice: &[u8] = if mfr_len == 0 {
            &[]
        } else {
            if mfr_ptr.is_null() {
                return Err((
                    VF_ERR_INVALID_VALUE,
                    "mfr_ptr is NULL with non-zero mfr_len".to_owned(),
                ));
            }
            unsafe { slice::from_raw_parts(mfr_ptr, mfr_len) }
        };
        bean.controller.on_discovered(
            &peripheral_id,
            local_name.as_deref(),
            rssi,
            service_matched,
            mfr_slice,
            Millis::new(now_ms),
        );
        Ok(())
    })
}

/// Notifies that BLE GATT characteristics (`00007777` write and `00008888` notify) are ready.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_on_connected(
    handle: *mut VfBeanHandle,
    peripheral_id_utf8: *const c_char,
    max_write_len: usize,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        let peripheral_id = unsafe { parse_opt_cstr(peripheral_id_utf8, "peripheral_id_utf8")? }
            .unwrap_or_default();
        bean.controller
            .on_connected(&peripheral_id, max_write_len, Millis::new(now_ms));
        Ok(())
    })
}

/// Updates the negotiated GATT maximum write payload length (`MTU - 3`).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_on_mtu_updated(
    handle: *mut VfBeanHandle,
    max_write_len: usize,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        bean.controller
            .on_mtu_updated(max_write_len, Millis::new(now_ms));
        Ok(())
    })
}

/// Notifies that the BLE GATT link disconnected.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_on_disconnected(handle: *mut VfBeanHandle, now_ms: u64) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        bean.controller.on_disconnected(Millis::new(now_ms));
        Ok(())
    })
}

/// Feeds raw BLE GATT notification bytes received from characteristic `00008888-...`.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_on_gatt_notify(
    handle: *mut VfBeanHandle,
    bytes_ptr: *const u8,
    bytes_len: usize,
    now_ms: u64,
) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        if bytes_len == 0 {
            return Ok(());
        }
        if bytes_ptr.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "bytes_ptr is NULL with non-zero bytes_len".to_owned(),
            ));
        }
        let chunk = unsafe { slice::from_raw_parts(bytes_ptr, bytes_len) };
        bean.controller.on_gatt_notify(chunk, Millis::new(now_ms));
        Ok(())
    })
}

/// Polls the next queued BLE transport command (`VF_BEAN_CMD_NONE` when empty).
#[no_mangle]
pub unsafe extern "C" fn vf_bean_poll_transport_cmd(
    handle: *mut VfBeanHandle,
    out_cmd: *mut VfBeanTransportCmd,
    out_payload_buf: *mut u8,
    payload_cap: usize,
) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        if out_cmd.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_cmd pointer must not be NULL".to_owned(),
            ));
        }

        let Some(front) = bean.controller.peek_transport_cmd() else {
            unsafe {
                *out_cmd = VfBeanTransportCmd::default();
            }
            return Ok(());
        };

        if let BeanTransportCmd::WriteGatt { data } = front {
            let needed = data.len();
            if needed > 0 && (out_payload_buf.is_null() || payload_cap < needed) {
                unsafe {
                    *out_cmd = VfBeanTransportCmd {
                        cmd_tag: VF_BEAN_CMD_WRITE_GATT,
                        target_mac: [0; 6],
                        peripheral_hint: [0; VF_BEAN_PERIPHERAL_HINT_CAP],
                        payload_len: needed,
                    };
                }
                return Err((
                    VF_ERR_BUFFER_TOO_SMALL,
                    format!("payload_cap {payload_cap} smaller than GATT write length {needed}"),
                ));
            }
        }

        let popped = bean
            .controller
            .poll_transport_cmd()
            .expect("peeked command must exist");
        let mut c_cmd = VfBeanTransportCmd::default();
        match popped {
            BeanTransportCmd::StartScan => {
                c_cmd.cmd_tag = VF_BEAN_CMD_START_SCAN;
            }
            BeanTransportCmd::StopScan => {
                c_cmd.cmd_tag = VF_BEAN_CMD_STOP_SCAN;
            }
            BeanTransportCmd::Connect {
                mac,
                peripheral_hint,
            } => {
                c_cmd.cmd_tag = VF_BEAN_CMD_CONNECT;
                c_cmd.target_mac = *mac.as_bytes();
                if let Some(ref hint) = peripheral_hint {
                    copy_str_to_fixed_c_buf(hint, &mut c_cmd.peripheral_hint);
                }
            }
            BeanTransportCmd::Disconnect => {
                c_cmd.cmd_tag = VF_BEAN_CMD_DISCONNECT;
            }
            BeanTransportCmd::WriteGatt { data } => {
                c_cmd.cmd_tag = VF_BEAN_CMD_WRITE_GATT;
                c_cmd.payload_len = data.len();
                if !data.is_empty() {
                    unsafe {
                        ptr::copy_nonoverlapping(data.as_ptr(), out_payload_buf, data.len());
                    }
                }
            }
        }
        unsafe {
            *out_cmd = c_cmd;
        }
        Ok(())
    })
}

/// Advances `D3200` timers, synchronizes capture intent, and pumps `16 kHz` conditioned PCM into `session`.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_drive_session(
    handle: *mut VfBeanHandle,
    session: *mut VfSessionHandle,
    host_wants_capture: bool,
    now_ms: u64,
    out_outcome: *mut VfBeanDriveOutcome,
) -> i32 {
    ffi_guard_status(|| {
        let bean = unsafe { mut_bean_handle(handle)? };
        let sess = unsafe { mut_handle(session)? };
        if out_outcome.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "out_outcome pointer must not be NULL".to_owned(),
            ));
        }
        let outcome = bean.controller.drive_orchestrator(
            &mut sess.orchestrator,
            host_wants_capture,
            Millis::new(now_ms),
        );
        unsafe {
            *out_outcome = project_c_bean_outcome(&outcome);
        }
        Ok(())
    })
}

/// Reads a non-mutating snapshot of current `D3200` pairing, battery, and phase state into `*out_outcome`.
#[no_mangle]
pub unsafe extern "C" fn vf_bean_get_status(
    handle: *const VfBeanHandle,
    out_outcome: *mut VfBeanDriveOutcome,
) -> i32 {
    ffi_guard_status(|| {
        if handle.is_null() || out_outcome.is_null() {
            return Err((
                VF_ERR_INVALID_VALUE,
                "handle and out_outcome pointers must not be NULL".to_owned(),
            ));
        }
        let bean = unsafe { &*handle };
        let snap = bean.controller.status_snapshot();
        unsafe {
            *out_outcome = project_c_bean_outcome(&snap);
        }
        Ok(())
    })
}

#[cfg(test)]
mod bean_ffi_tests {
    use super::*;
    use std::ffi::CStr;
    use std::sync::atomic::{AtomicU64, Ordering};

    const REAL_0488_INFO_FALSE_HEX: &str = concat!(
        "09FF00000101014B00",
        "01090130342E383833323030303037663164336539663466",
        "00F1A3030070A30300312E322E3207212121212121320001",
        "00000030332E303601000000000000000021"
    );

    const REAL_0488_OPUS_HEX: &str = concat!(
        "bc8969551dfbfc0e91c70d123c75e36ca7ca01d7a25152ea21b963e663f3fa4e",
        "abcb21a6b16c4592bad85620995e55437f8f6b2bc6c1cdd60b77e85c5eae846d",
        "e3585a664fa86144290ed9ee9978ff6c4c637b108ee6b5e017f94a01715731d1",
        "f291ee86d07cec90bf115d8b009cc79214592bc61f864df06fe99d66e23427d4",
        "cd6ff47197e78b0586a3c876fd475eac5cf33959121bedba0696b055f77f81cf"
    );

    static FFI_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn decode_hex(hex: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(hex.len() / 2);
        for pair in hex.as_bytes().chunks_exact(2) {
            out.push(u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap());
        }
        out
    }

    fn rx_frame(status: u8, cmd_type: u8, cmd_id: u8, payload: &[u8]) -> Vec<u8> {
        let total = 10 + payload.len();
        let mut raw = Vec::with_capacity(total);
        raw.extend_from_slice(&voxflow_bean::RX_MAGIC);
        raw.push(status);
        raw.push(cmd_type);
        raw.push(cmd_id);
        raw.extend_from_slice(&(total as u16).to_le_bytes());
        raw.extend_from_slice(payload);
        raw.push(voxflow_bean::additive_checksum(&raw));
        raw
    }

    unsafe extern "C" fn stub_push_pcm(
        user_data: *mut c_void,
        _pcm_f32: *const f32,
        sample_count: usize,
        sample_rate_hz: u32,
        out_partial_utf8: *mut c_char,
        out_cap: usize,
        out_written: *mut usize,
    ) -> i32 {
        assert_eq!(sample_rate_hz, 16_000);
        let counter = unsafe { &mut *user_data.cast::<usize>() };
        *counter += sample_count;
        let msg = format!("ffi samples {}", *counter);
        unsafe {
            *out_written = msg.len();
            if out_cap > msg.len() {
                ptr::copy_nonoverlapping(msg.as_ptr(), out_partial_utf8.cast::<u8>(), msg.len());
                *out_partial_utf8.add(msg.len()) = 0;
            }
        }
        VF_OK
    }

    #[test]
    fn c99_ffi_bean_and_session_roundtrip() {
        let seq = FFI_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "vf_bean_ffi_test_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir_c = CString::new(dir.to_str().unwrap()).unwrap();

        let mut pcm_counter: usize = 0;
        let vtable = VfNeuralBackendVTable {
            user_data: (&mut pcm_counter as *mut usize).cast::<c_void>(),
            vad_frame_samples: 512,
            vad_sample_rate_hz: 16_000,
            stream_push_pcm: Some(stub_push_pcm),
            ..VfNeuralBackendVTable::default()
        };

        let mut session: *mut VfSessionHandle = ptr::null_mut();
        let mut bean: *mut VfBeanHandle = ptr::null_mut();
        let mut payload = [0_u8; 512];
        unsafe {
            assert_eq!(
                vf_session_create(&vtable, ptr::null(), &mut session),
                VF_OK
            );
            assert_eq!(vf_bean_create(dir_c.as_ptr(), &mut bean), VF_OK);

            let custom_bars: [f32; 9] = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9];
            assert_eq!(
                vf_session_set_custom_meter_bars(session, custom_bars.as_ptr()),
                VF_OK
            );
            assert_eq!(vf_session_trigger_down(session, 100, ptr::null()), VF_OK);
            let mut hud = VfHudSnapshot::default();
            assert_eq!(vf_session_get_hud_snapshot(session, 110, &mut hud), VF_OK);
            assert!((hud.bars[8] - 0.9).abs() < 1.0e-5);
            assert_eq!(vf_session_cancel(session, 120), VF_OK);

            let mut status = VfBeanDriveOutcome::default();
            assert_eq!(vf_bean_get_status(bean, &mut status), VF_OK);
            assert_eq!(status.phase_tag, VF_BEAN_PHASE_UNPAIRED);
            assert_eq!(status.bean_battery_pct, -1);

            assert_eq!(vf_bean_pair_one_click(bean, 1_000), VF_OK);
            let mut cmd = VfBeanTransportCmd::default();
            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!(cmd.cmd_tag, VF_BEAN_CMD_START_SCAN);

            let mfr = [0x00_u8, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F, 0x11, 0x00];
            let periph_c = CString::new("FFI-UUID-1").unwrap();
            assert_eq!(
                vf_bean_on_discovered(
                    bean,
                    periph_c.as_ptr(),
                    ptr::null(),
                    -36,
                    true,
                    mfr.as_ptr(),
                    mfr.len(),
                    1_050
                ),
                VF_OK
            );
            assert_eq!(
                vf_bean_drive_session(bean, session, false, 1_400, &mut status),
                VF_OK
            );
            assert_eq!(status.phase_tag, VF_BEAN_PHASE_CONNECTING);

            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!(cmd.cmd_tag, VF_BEAN_CMD_STOP_SCAN);
            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!(cmd.cmd_tag, VF_BEAN_CMD_CONNECT);
            assert_eq!(cmd.target_mac, [0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F]);

            assert_eq!(
                vf_bean_on_connected(bean, periph_c.as_ptr(), 20, 1_500),
                VF_OK
            );
            assert_eq!(vf_bean_on_mtu_updated(bean, 247, 1_520), VF_OK);
            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!(cmd.cmd_tag, VF_BEAN_CMD_WRITE_GATT);
            assert_eq!((payload[5], payload[6]), (0x01, 0x01));

            let info_bytes = decode_hex(REAL_0488_INFO_FALSE_HEX);
            assert_eq!(
                vf_bean_on_gatt_notify(bean, info_bytes.as_ptr(), info_bytes.len(), 1_550),
                VF_OK
            );

            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, ptr::null_mut(), 0),
                VF_ERR_BUFFER_TOO_SMALL
            );
            assert_eq!(cmd.payload_len, 75);
            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!((payload[5], payload[6]), (0x2E, 0x01));
        }

        let mut dev_scalar = [0_u8; 32];
        dev_scalar[31] = 0x09;
        let host_pub = &payload[9..74];
        let (dev_pub, dev_shared, session_key) = compute_ecdh_for_ffi(&dev_scalar, host_pub);

        unsafe {
            let hs_reply = rx_frame(
                0x01,
                0x2E,
                0x01,
                &[dev_pub.as_slice(), dev_shared.as_slice()].concat(),
            );
            assert_eq!(
                vf_bean_on_gatt_notify(bean, hs_reply.as_ptr(), hs_reply.len(), 1_600),
                VF_OK
            );
            let mut cmd = VfBeanTransportCmd::default();
            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!((payload[5], payload[6]), (0x1B, 0x0E));

            let empty_1b = rx_frame(0x01, 0x1B, 0x0E, &[]);
            assert_eq!(
                vf_bean_on_gatt_notify(bean, empty_1b.as_ptr(), empty_1b.len(), 1_620),
                VF_OK
            );
            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!((payload[5], payload[6]), (0x1A, 0x0E));
            let empty_1a = rx_frame(0x01, 0x1A, 0x0E, &[]);
            assert_eq!(
                vf_bean_on_gatt_notify(bean, empty_1a.as_ptr(), empty_1a.len(), 1_640),
                VF_OK
            );

            let mut status = VfBeanDriveOutcome::default();
            assert_eq!(vf_bean_get_status(bean, &mut status), VF_OK);
            assert_eq!(status.phase_tag, VF_BEAN_PHASE_READY_IDLE);
            assert_eq!(status.bean_battery_pct, 100);
            assert_eq!(status.case_battery_pct, 80);
            assert_eq!(
                CStr::from_ptr(status.paired_mac_utf8.as_ptr())
                    .to_str()
                    .unwrap(),
                "00:7F:1D:3E:9F:4F"
            );
            assert_eq!(
                CStr::from_ptr(status.firmware_utf8.as_ptr())
                    .to_str()
                    .unwrap(),
                "04.88"
            );

            assert_eq!(vf_session_trigger_down(session, 2_000, ptr::null()), VF_OK);
            assert_eq!(
                vf_bean_drive_session(bean, session, true, 2_000, &mut status),
                VF_OK
            );
            assert_eq!(status.phase_tag, VF_BEAN_PHASE_STARTING_STREAM);
            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!((payload[5], payload[6], payload[9]), (0x18, 0x82, 0x01));

            let file_id: u32 = 1_736_111_222;
            let rec_notify = rx_frame(0x01, 0x1A, 0x06, &file_id.to_le_bytes());
            assert_eq!(
                vf_bean_on_gatt_notify(bean, rec_notify.as_ptr(), rec_notify.len(), 2_050),
                VF_OK
            );
            assert_eq!(
                vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
                VF_OK
            );
            assert_eq!((payload[5], payload[6]), (0x1A, 0x07));

            let file_key = [0xAB_u8; 32];
            let file_nonce = [0xCD_u8; 16];
            let session_nonce = [0xEF_u8; 16];
            let mut key_mat = Vec::from(&b"soundcored3200"[..]);
            key_mat.extend_from_slice(&file_key);
            let wrapped = voxflow_bean::aes_256_ctr_apply(&session_key, &session_nonce, &key_mat);
            let mut head_payload = Vec::with_capacity(87);
            head_payload.extend_from_slice(&file_id.to_le_bytes());
            head_payload.extend_from_slice(&u32::MAX.to_le_bytes());
            head_payload.extend_from_slice(&file_nonce);
            head_payload.extend_from_slice(&wrapped);
            head_payload.extend_from_slice(&session_nonce);
            head_payload.push(0);
            let head_rx = rx_frame(0x01, 0x1A, 0x07, &head_payload);
            assert_eq!(
                vf_bean_on_gatt_notify(bean, head_rx.as_ptr(), head_rx.len(), 2_080),
                VF_OK
            );

            let opus_plain = decode_hex(REAL_0488_OPUS_HEX);
            let slice_iv = voxflow_bean::audio_slice_iv(&file_nonce, 0).unwrap();
            let slice_ct = voxflow_bean::aes_256_ctr_apply(&file_key, &slice_iv, &opus_plain);
            let mut slice_unit = Vec::with_capacity(166);
            slice_unit.extend_from_slice(&0_u32.to_le_bytes());
            slice_unit.push(0x02);
            slice_unit.extend_from_slice(&slice_ct);
            slice_unit.push(0);
            let slice_rx = rx_frame(0x01, 0x1A, 0x08, &slice_unit);
            assert_eq!(
                vf_bean_on_gatt_notify(bean, slice_rx.as_ptr(), slice_rx.len(), 2_100),
                VF_OK
            );

            assert_eq!(
                vf_bean_drive_session(bean, session, true, 2_110, &mut status),
                VF_OK
            );
            assert_eq!(status.phase_tag, VF_BEAN_PHASE_STREAMING_LIVE);
            assert!(status.bean_capturing_audio);
            assert_eq!(pcm_counter, 320);

            assert_eq!(vf_bean_unpair(bean, 3_000), VF_OK);
            assert_eq!(vf_bean_get_status(bean, &mut status), VF_OK);
            assert_eq!(status.phase_tag, VF_BEAN_PHASE_UNPAIRED);

            vf_bean_destroy(bean);
            vf_session_destroy(session);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn compute_ecdh_for_ffi(
        dev_scalar: &[u8; 32],
        host_pub: &[u8],
    ) -> ([u8; 65], [u8; 32], [u8; 32]) {
        let dev_kp = voxflow_bean::P256KeyPair::from_secret_bytes(dev_scalar).unwrap();
        let dev_pub = dev_kp.public_key_bytes();
        let shared = dev_kp.diffie_hellman_raw(host_pub).unwrap();
        let session_key = voxflow_bean::derive_hkdf_key(&shared);
        (dev_pub, *shared, session_key)
    }
}
