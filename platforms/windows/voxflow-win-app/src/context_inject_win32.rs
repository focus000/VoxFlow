use voxflow_ctx::WindowSignals;

/// Portable representation of a Win32 `KEYBDINPUT` stroke emitted via `SendInput`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnicodeKeyStroke {
    UnicodeUnit { utf16_unit: u16, key_up: bool },
    VirtualKey { vk: u16, key_up: bool },
}

/// Encodes `text` into batched Win32 `KEYEVENTF_UNICODE` keystrokes, preserving full UTF-16
/// high/low surrogate pairs (`0xD800..=0xDBFF` + `0xDC00..=0xDFFF`) for `U+10000..=U+10FFFF`
/// emoji and CJK Extension B-G characters (`break-ui` #4).
pub fn encode_utf16_unicode_key_events(text: &str) -> Vec<UnicodeKeyStroke> {
    let mut out = Vec::with_capacity(text.len() * 2);
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            out.push(UnicodeKeyStroke::VirtualKey {
                vk: 0x0D,
                key_up: false,
            });
            out.push(UnicodeKeyStroke::VirtualKey {
                vk: 0x0D,
                key_up: true,
            });
            continue;
        }
        if ch == '\n' {
            out.push(UnicodeKeyStroke::VirtualKey {
                vk: 0x0D,
                key_up: false,
            });
            out.push(UnicodeKeyStroke::VirtualKey {
                vk: 0x0D,
                key_up: true,
            });
            continue;
        }

        let mut utf16_buf = [0_u16; 2];
        let encoded = ch.encode_utf16(&mut utf16_buf);
        // Win32 SendInput KEYEVENTF_UNICODE requires high and low surrogates to be paired cleanly.
        for &unit in encoded.iter() {
            out.push(UnicodeKeyStroke::UnicodeUnit {
                utf16_unit: unit,
                key_up: false,
            });
            out.push(UnicodeKeyStroke::UnicodeUnit {
                utf16_unit: unit,
                key_up: true,
            });
        }
    }

    out
}

/// Reconstructs the exact UTF-8 text delivered by a [`UnicodeKeyStroke`] stream on key-down events.
pub fn decode_utf16_unicode_key_events(strokes: &[UnicodeKeyStroke]) -> Result<String, String> {
    let mut utf16_units = Vec::with_capacity(strokes.len() / 2);
    for stroke in strokes {
        match *stroke {
            UnicodeKeyStroke::UnicodeUnit {
                utf16_unit,
                key_up: false,
            } => utf16_units.push(utf16_unit),
            UnicodeKeyStroke::VirtualKey {
                vk: 0x0D,
                key_up: false,
            } => utf16_units.push(b'\n' as u16),
            _ => {}
        }
    }
    String::from_utf16(&utf16_units).map_err(|e| format!("invalid UTF-16 surrogate stream: {e}"))
}

/// Saved binary payload for a single Win32 clipboard format during a Tier-3 delayed-render transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardFormatBlob {
    pub format_id: u32,
    pub data: Vec<u8>,
}

/// Deterministic `GetClipboardSequenceNumber()` guard preventing Tier-3 fallback paste from
/// overwriting a concurrent user `Ctrl+C` (`break-ui` #14, `ClipboardIntegrity` invariant).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipboardSequenceGuard {
    seq_before_publish: u32,
    seq_after_delayed_publish: u32,
}

impl ClipboardSequenceGuard {
    pub const fn new(seq_before_publish: u32, seq_after_delayed_publish: u32) -> Self {
        Self {
            seq_before_publish,
            seq_after_delayed_publish,
        }
    }

    pub const fn seq_before_publish(self) -> u32 {
        self.seq_before_publish
    }

    pub const fn seq_after_delayed_publish(self) -> u32 {
        self.seq_after_delayed_publish
    }

    /// Returns `true` iff our delayed-render `SetClipboardData(CF_UNICODETEXT, NULL)` succeeded
    /// AND no external process has modified the clipboard since our publish.
    pub const fn should_restore(self, current_os_seq: u32) -> bool {
        self.seq_after_delayed_publish != self.seq_before_publish
            && current_os_seq == self.seq_after_delayed_publish
    }
}

/// Returns `true` for clipboard formats backed by `HGLOBAL` memory that can be snapshotted and
/// restored losslessly across a delayed-render paste transaction.
pub const fn is_hglobal_restorable_clipboard_format(format_id: u32) -> bool {
    !matches!(format_id, 0 | 2 | 3 | 9 | 14)
}

/// Classifies a Windows process executable path and window title into [`WindowSignals`].
pub fn build_windows_signals(
    exe_full_path: &str,
    window_title: &str,
    window_class: &str,
    is_password: bool,
) -> WindowSignals {
    let basename = exe_full_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe_full_path)
        .trim();
    let app_stem = basename
        .strip_suffix(".exe")
        .or_else(|| basename.strip_suffix(".EXE"))
        .unwrap_or(basename);

    WindowSignals {
        bundle_id: basename.to_ascii_lowercase(),
        app_name: app_stem.to_owned(),
        executable_basename: basename.to_owned(),
        window_class: window_class.to_owned(),
        window_title: window_title.to_owned(),
        browser_url: None,
        element_role: if is_password {
            Some("UIA_IsPasswordPropertyId=true".to_owned())
        } else {
            None
        },
        fcitx_capability_flags: 0,
        ibus_input_purpose: None,
        os_secure_input_flag: is_password,
    }
}

#[cfg(windows)]
pub mod win32_runtime {
    use super::*;
    use crate::ipc_protocol::{DaemonToTsfMsg, TsfServerState};
    use crate::win32_abi::*;
    use core::ffi::c_void;
    use core::mem::{size_of, zeroed};
    use std::sync::{Arc, Mutex};
    use voxflow_ctx::{classify_context, detect_secure_field, infer_chinese_script};
    use voxflow_types::{
        AppContextProfile, ContextProvider, InjectionOutcome, SurroundingContext, TextInjector,
        VoxError, VoxResult,
    };

    const DELAYED_CLIP_WND_CLASS: &str = "VoxFlowDelayedRenderClipboardWorker";
    const TIER2_SENDINPUT_MAX_UTF16_UNITS: usize = 128;

    /// Active Windows foreground application & UI Automation [`ContextProvider`].
    pub struct Win32ContextProvider {
        tsf_state: Arc<Mutex<TsfServerState>>,
        last_profile: Arc<Mutex<AppContextProfile>>,
    }

    impl Win32ContextProvider {
        pub fn new(
            tsf_state: Arc<Mutex<TsfServerState>>,
            last_profile: Arc<Mutex<AppContextProfile>>,
        ) -> Self {
            Self {
                tsf_state,
                last_profile,
            }
        }
    }

    impl ContextProvider for Win32ContextProvider {
        fn snapshot_context(&self) -> VoxResult<(AppContextProfile, SurroundingContext)> {
            let (exe_path, window_title, window_class, win32_pw) = query_foreground_window_info();
            let (uia_pw, uia_selection) = query_uia_focus_snapshot();

            let (has_tsf, tsf_pw, tsf_before, tsf_selected, tsf_after) =
                if let Ok(guard) = self.tsf_state.lock() {
                    (
                        guard.has_focused_tsf_client(),
                        guard.active_is_secure,
                        guard.before_text.clone(),
                        guard.selected_text.clone(),
                        guard.after_text.clone(),
                    )
                } else {
                    (false, false, String::new(), String::new(), String::new())
                };

            let is_password = win32_pw || uia_pw || tsf_pw;
            let signals =
                build_windows_signals(&exe_path, &window_title, &window_class, is_password);

            let selected_text = if !tsf_selected.trim().is_empty() {
                Some(tsf_selected)
            } else if !uia_selection.trim().is_empty() {
                Some(uia_selection)
            } else {
                None
            };

            let mut surrounding = SurroundingContext {
                app_name: signals.app_name.clone(),
                app_id: signals.bundle_id.clone(),
                window_title: window_title.clone(),
                locale: "en-US".to_owned(),
                chinese_script: None,
                cursor_before: tsf_before,
                cursor_after: tsf_after,
                selected_text,
                screen_context: None,
                screen_names: Vec::new(),
                workspace_files: Vec::new(),
                is_secure_field: is_password,
                supports_inline_preedit: has_tsf,
            };

            let mut clean = voxflow_ctx::sanitize_surrounding_context(&surrounding);
            clean.is_secure_field = is_password || detect_secure_field(&signals, &clean);
            clean.chinese_script = Some(infer_chinese_script(&clean.locale, clean.chinese_script));
            surrounding = clean;

            let profile = classify_context(&signals, &surrounding);
            if let Ok(mut p_guard) = self.last_profile.lock() {
                *p_guard = profile.clone();
            }
            Ok((profile, surrounding))
        }
    }

    fn query_foreground_window_info() -> (String, String, String, bool) {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return (String::new(), String::new(), String::new(), false);
            }

            let mut title_buf = [0_u16; 512];
            let title_len = GetWindowTextW(fg, title_buf.as_mut_ptr(), title_buf.len() as i32);
            let title = if title_len > 0 {
                String::from_utf16_lossy(&title_buf[..title_len as usize])
            } else {
                String::new()
            };

            let mut class_buf = [0_u16; 128];
            let class_len = GetClassNameW(fg, class_buf.as_mut_ptr(), class_buf.len() as i32);
            let class_name = if class_len > 0 {
                String::from_utf16_lossy(&class_buf[..class_len as usize])
            } else {
                String::new()
            };

            let mut pid: DWORD = 0;
            let tid = GetWindowThreadProcessId(fg, &mut pid);
            let mut exe_path = String::new();
            if pid != 0 {
                let hproc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
                if !hproc.is_null() {
                    let mut path_buf = [0_u16; 520];
                    let mut sz: DWORD = path_buf.len() as DWORD;
                    if QueryFullProcessImageNameW(hproc, 0, path_buf.as_mut_ptr(), &mut sz) != FALSE
                        && sz > 0
                    {
                        exe_path = String::from_utf16_lossy(&path_buf[..sz as usize]);
                    }
                    let _ = CloseHandle(hproc);
                }
            }

            let mut is_password = (GetWindowLongW(fg, GWL_STYLE) & ES_PASSWORD) != 0;
            if !is_password && tid != 0 {
                let mut gti: GUITHREADINFO = zeroed();
                gti.cb_size = size_of::<GUITHREADINFO>() as DWORD;
                if GetGUIThreadInfo(tid, &mut gti) != FALSE && !gti.hwnd_focus.is_null() {
                    if (GetWindowLongW(gti.hwnd_focus, GWL_STYLE) & ES_PASSWORD) != 0 {
                        is_password = true;
                    }
                }
            }

            (exe_path, title, class_name, is_password)
        }
    }

    fn query_uia_focus_snapshot() -> (bool, String) {
        let mut is_pw: u8 = 0;
        let mut sel_buf = vec![0_u16; 1024];
        let mut sel_len: u32 = 0;
        let rc = unsafe {
            vf_win32_query_uia_focus(
                &mut is_pw,
                sel_buf.as_mut_ptr(),
                sel_buf.len() as u32,
                &mut sel_len,
            )
        };
        if rc == 0 {
            let text = if sel_len > 0 && (sel_len as usize) < sel_buf.len() {
                String::from_utf16_lossy(&sel_buf[..sel_len as usize])
            } else {
                String::new()
            };
            (is_pw != 0, text)
        } else {
            (false, String::new())
        }
    }

    struct DelayedRenderContext {
        utf16_nul: Vec<u16>,
        rendered_receipt: bool,
    }

    /// Three-tier Windows text injector:
    /// 1. Tier 1: TSF `ITfComposition` over Named Pipe (`0ms`, zero clipboard).
    /// 2. Tier 2: Batched `SendInput` `KEYEVENTF_UNICODE` with full UTF-16 surrogate pairs.
    /// 3. Tier 3: Win32 `WM_RENDERFORMAT` Delayed-Render Clipboard Transaction guarded by
    ///    `GetClipboardSequenceNumber()`.
    pub struct WindowsThreeTierInjector {
        tsf_state: Arc<Mutex<TsfServerState>>,
        active_profile: Arc<Mutex<AppContextProfile>>,
    }

    impl WindowsThreeTierInjector {
        pub fn new(
            tsf_state: Arc<Mutex<TsfServerState>>,
            active_profile: Arc<Mutex<AppContextProfile>>,
        ) -> Self {
            Self {
                tsf_state,
                active_profile,
            }
        }

        pub fn replace_last_commit(&self, old_text: &str, new_text: &str) -> VoxResult<()> {
            if let Ok(mut guard) = self.tsf_state.lock() {
                if guard.has_focused_tsf_client() {
                    let sent = guard
                        .send_to_focused(&DaemonToTsfMsg::ReplaceLastCommit {
                            vox_session_id: 0,
                            old_text: old_text.to_owned(),
                            new_text: new_text.to_owned(),
                        })
                        .unwrap_or(false);
                    if sent {
                        return Ok(());
                    }
                }
            }

            let old_graphemes = old_text.chars().count();
            if old_graphemes > 0 {
                let mut backspaces = Vec::with_capacity(old_graphemes * 2);
                for _ in 0..old_graphemes {
                    backspaces.push(UnicodeKeyStroke::VirtualKey {
                        vk: 0x08,
                        key_up: false,
                    });
                    backspaces.push(UnicodeKeyStroke::VirtualKey {
                        vk: 0x08,
                        key_up: true,
                    });
                }
                send_input_strokes(&backspaces)?;
            }
            if !new_text.is_empty() {
                let strokes = encode_utf16_unicode_key_events(new_text);
                send_input_strokes(&strokes)?;
            }
            Ok(())
        }

        pub fn copy_to_clipboard_direct(&self, text: &str) -> VoxResult<()> {
            publish_plain_unicode_clipboard(text)
        }
    }

    impl TextInjector for WindowsThreeTierInjector {
        fn update_preedit(&mut self, preedit_text: &str) -> VoxResult<()> {
            if let Ok(mut guard) = self.tsf_state.lock() {
                if guard.has_focused_tsf_client() {
                    let _ = guard.send_to_focused(&DaemonToTsfMsg::SetPreedit {
                        vox_session_id: 0,
                        text: preedit_text.to_owned(),
                    });
                }
            }
            Ok(())
        }

        fn clear_preedit(&mut self) -> VoxResult<()> {
            if let Ok(mut guard) = self.tsf_state.lock() {
                if guard.has_focused_tsf_client() {
                    let _ = guard.send_to_focused(&DaemonToTsfMsg::ClearPreedit {
                        vox_session_id: 0,
                    });
                }
            }
            Ok(())
        }

        fn commit_text(
            &mut self,
            final_text: &str,
            replace_selection: bool,
        ) -> VoxResult<InjectionOutcome> {
            if final_text.is_empty() {
                return Ok(InjectionOutcome::CommittedNativeIme);
            }

            if let Ok(mut guard) = self.tsf_state.lock() {
                if guard.has_focused_tsf_client() {
                    if let Ok(true) = guard.send_to_focused(&DaemonToTsfMsg::CommitText {
                        vox_session_id: 0,
                        replace_selection,
                        text: final_text.to_owned(),
                    }) {
                        return Ok(InjectionOutcome::CommittedNativeIme);
                    }
                }
            }

            let is_terminal = self
                .active_profile
                .lock()
                .map(|p| matches!(*p, AppContextProfile::TerminalCli))
                .unwrap_or(false);

            let utf16_len = final_text.encode_utf16().count();
            if !is_terminal && !replace_selection && utf16_len <= TIER2_SENDINPUT_MAX_UTF16_UNITS {
                let strokes = encode_utf16_unicode_key_events(final_text);
                if send_input_strokes(&strokes).is_ok() {
                    return Ok(InjectionOutcome::CommittedAccessibility);
                }
            }

            match execute_delayed_render_paste_tx(final_text, is_terminal) {
                Ok(true) => Ok(InjectionOutcome::CommittedClipboardFallback),
                Ok(false) => {
                    let _ = publish_plain_unicode_clipboard(final_text);
                    Ok(InjectionOutcome::RejectedCopiedOnly)
                }
                Err(_) => {
                    let _ = publish_plain_unicode_clipboard(final_text);
                    Ok(InjectionOutcome::RejectedCopiedOnly)
                }
            }
        }
    }

    fn send_input_strokes(strokes: &[UnicodeKeyStroke]) -> VoxResult<()> {
        if strokes.is_empty() {
            return Ok(());
        }
        let mut inputs = Vec::with_capacity(strokes.len());
        for stroke in strokes {
            let ki = match *stroke {
                UnicodeKeyStroke::UnicodeUnit { utf16_unit, key_up } => KEYBDINPUT {
                    w_vk: 0,
                    w_scan: utf16_unit,
                    dw_flags: KEYEVENTF_UNICODE | if key_up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dw_extra_info: 0,
                },
                UnicodeKeyStroke::VirtualKey { vk, key_up } => KEYBDINPUT {
                    w_vk: vk,
                    w_scan: 0,
                    dw_flags: if key_up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dw_extra_info: 0,
                },
            };
            inputs.push(INPUT {
                input_type: INPUT_KEYBOARD,
                u: INPUT_UNION { ki },
            });
        }

        let sent = unsafe {
            SendInput(
                inputs.len() as UINT,
                inputs.as_ptr(),
                size_of::<INPUT>() as i32,
            )
        };
        if sent as usize != inputs.len() {
            return Err(VoxError::InjectionRejected {
                detail: format!("SendInput dispatched {sent}/{} events", inputs.len()),
            });
        }
        Ok(())
    }

    fn synthesize_paste_chord(use_ctrl_shift_v: bool) -> VoxResult<()> {
        let mut strokes = Vec::with_capacity(6);
        strokes.push(UnicodeKeyStroke::VirtualKey {
            vk: VK_LCONTROL,
            key_up: false,
        });
        if use_ctrl_shift_v {
            strokes.push(UnicodeKeyStroke::VirtualKey {
                vk: VK_LSHIFT,
                key_up: false,
            });
        }
        strokes.push(UnicodeKeyStroke::VirtualKey {
            vk: VK_V,
            key_up: false,
        });
        strokes.push(UnicodeKeyStroke::VirtualKey {
            vk: VK_V,
            key_up: true,
        });
        if use_ctrl_shift_v {
            strokes.push(UnicodeKeyStroke::VirtualKey {
                vk: VK_LSHIFT,
                key_up: true,
            });
        }
        strokes.push(UnicodeKeyStroke::VirtualKey {
            vk: VK_LCONTROL,
            key_up: true,
        });
        send_input_strokes(&strokes)
    }

    // Windows sends WM_RENDERFORMAT synchronously when the target application calls
    // GetClipboardData(CF_UNICODETEXT), giving a deterministic read receipt before restoration.
    fn execute_delayed_render_paste_tx(
        text: &str,
        use_ctrl_shift_v: bool,
    ) -> VoxResult<bool> {
        unsafe {
            let class_wide = to_wide_nul(DELAYED_CLIP_WND_CLASS);
            let hinst = GetModuleHandleW(core::ptr::null());
            let wc = WNDCLASSEXW {
                cb_size: size_of::<WNDCLASSEXW>() as UINT,
                style: 0,
                lpfn_wnd_proc: Some(delayed_clipboard_wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinst,
                h_icon: core::ptr::null_mut(),
                h_cursor: core::ptr::null_mut(),
                hbr_background: core::ptr::null_mut(),
                lpsz_menu_name: core::ptr::null(),
                lpsz_class_name: class_wide.as_ptr(),
                h_icon_sm: core::ptr::null_mut(),
            };
            let _ = RegisterClassExW(&wc);

            let mut ctx = Box::new(DelayedRenderContext {
                utf16_nul: to_wide_nul(text),
                rendered_receipt: false,
            });

            let title_wide = to_wide_nul("");
            let hwnd = CreateWindowExW(
                0,
                class_wide.as_ptr(),
                title_wide.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                core::ptr::null_mut(),
                hinst,
                (&mut *ctx as *mut DelayedRenderContext).cast::<c_void>(),
            );
            if hwnd.is_null() {
                return Err(VoxError::InjectionRejected {
                    detail: "CreateWindowExW(HWND_MESSAGE) failed for WM_RENDERFORMAT".to_owned(),
                });
            }

            if !open_clipboard_with_retry(hwnd) {
                let _ = DestroyWindow(hwnd);
                return Err(VoxError::InjectionRejected {
                    detail: "OpenClipboard failed before delayed-render publish".to_owned(),
                });
            }

            let saved_formats = snapshot_clipboard_formats_locked();
            let seq_before = GetClipboardSequenceNumber();
            let _ = EmptyClipboard();
            let _ = SetClipboardData(CF_UNICODETEXT, core::ptr::null_mut());
            let _ = CloseClipboard();
            let seq_after = GetClipboardSequenceNumber();
            let guard = ClipboardSequenceGuard::new(seq_before, seq_after);

            let paste_res = synthesize_paste_chord(use_ctrl_shift_v);
            if paste_res.is_err() {
                restore_clipboard_if_unmodified(hwnd, guard, &saved_formats);
                let _ = DestroyWindow(hwnd);
                return paste_res.map(|()| false);
            }

            let start_ms = GetTickCount64();
            let mut msg: MSG = zeroed();
            while !ctx.rendered_receipt && (GetTickCount64() - start_ms) < 450 {
                let _ = MsgWaitForMultipleObjects(0, core::ptr::null(), FALSE, 15, QS_ALLINPUT);
                while PeekMessageW(&mut msg, core::ptr::null_mut(), 0, 0, PM_REMOVE) != FALSE {
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }
            }

            if ctx.rendered_receipt {
                Sleep(25);
            }

            let pasted = ctx.rendered_receipt;
            let current_seq = GetClipboardSequenceNumber();
            if guard.should_restore(current_seq) {
                restore_clipboard_if_unmodified(hwnd, guard, &saved_formats);
            }

            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
            Ok(pasted)
        }
    }

    unsafe fn open_clipboard_with_retry(owner: HWND) -> bool {
        for _ in 0..8 {
            if OpenClipboard(owner) != FALSE {
                return true;
            }
            Sleep(8);
        }
        false
    }

    unsafe fn snapshot_clipboard_formats_locked() -> Vec<ClipboardFormatBlob> {
        let mut blobs = Vec::new();
        let mut fmt = EnumClipboardFormats(0);
        while fmt != 0 {
            if is_hglobal_restorable_clipboard_format(fmt) {
                let hdata = GetClipboardData(fmt);
                if !hdata.is_null() {
                    let byte_len = GlobalSize(hdata);
                    if byte_len > 0 && byte_len <= 8 * 1024 * 1024 {
                        let ptr = GlobalLock(hdata);
                        if !ptr.is_null() {
                            let slice = core::slice::from_raw_parts(ptr.cast::<u8>(), byte_len);
                            blobs.push(ClipboardFormatBlob {
                                format_id: fmt,
                                data: slice.to_vec(),
                            });
                            let _ = GlobalUnlock(hdata);
                        }
                    }
                }
            }
            fmt = EnumClipboardFormats(fmt);
        }
        blobs
    }

    unsafe fn restore_clipboard_if_unmodified(
        hwnd: HWND,
        guard: ClipboardSequenceGuard,
        blobs: &[ClipboardFormatBlob],
    ) {
        if !guard.should_restore(GetClipboardSequenceNumber()) {
            return;
        }
        if !open_clipboard_with_retry(hwnd) {
            return;
        }
        if !guard.should_restore(GetClipboardSequenceNumber()) {
            let _ = CloseClipboard();
            return;
        }
        let _ = EmptyClipboard();
        for blob in blobs {
            if blob.data.is_empty() {
                continue;
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, blob.data.len());
            if !hmem.is_null() {
                let dst = GlobalLock(hmem);
                if !dst.is_null() {
                    core::ptr::copy_nonoverlapping(
                        blob.data.as_ptr(),
                        dst.cast::<u8>(),
                        blob.data.len(),
                    );
                    let _ = GlobalUnlock(hmem);
                    if SetClipboardData(blob.format_id, hmem).is_null() {
                        let _ = GlobalFree(hmem);
                    }
                } else {
                    let _ = GlobalFree(hmem);
                }
            }
        }
        let _ = CloseClipboard();
    }

    fn publish_plain_unicode_clipboard(text: &str) -> VoxResult<()> {
        unsafe {
            if !open_clipboard_with_retry(core::ptr::null_mut()) {
                return Err(VoxError::InjectionRejected {
                    detail: "OpenClipboard failed during direct clipboard fallback".to_owned(),
                });
            }
            let _ = EmptyClipboard();
            let wide = to_wide_nul(text);
            let byte_len = wide.len() * size_of::<u16>();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                let _ = CloseClipboard();
                return Err(VoxError::InjectionRejected {
                    detail: "GlobalAlloc failed for CF_UNICODETEXT".to_owned(),
                });
            }
            let dst = GlobalLock(hmem);
            if dst.is_null() {
                let _ = GlobalFree(hmem);
                let _ = CloseClipboard();
                return Err(VoxError::InjectionRejected {
                    detail: "GlobalLock failed for CF_UNICODETEXT".to_owned(),
                });
            }
            core::ptr::copy_nonoverlapping(wide.as_ptr(), dst.cast::<u16>(), wide.len());
            let _ = GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                let _ = GlobalFree(hmem);
                let _ = CloseClipboard();
                return Err(VoxError::InjectionRejected {
                    detail: "SetClipboardData(CF_UNICODETEXT) failed".to_owned(),
                });
            }
            let _ = CloseClipboard();
            Ok(())
        }
    }

    unsafe extern "system" fn delayed_clipboard_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = &*(l_param as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lp_create_params as LONG_PTR);
            return TRUE as LRESULT;
        }
        if msg == WM_RENDERFORMAT && (w_param as UINT) == CF_UNICODETEXT {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DelayedRenderContext;
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                let byte_len = ctx.utf16_nul.len() * size_of::<u16>();
                let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
                if !hmem.is_null() {
                    let dst = GlobalLock(hmem);
                    if !dst.is_null() {
                        core::ptr::copy_nonoverlapping(
                            ctx.utf16_nul.as_ptr(),
                            dst.cast::<u16>(),
                            ctx.utf16_nul.len(),
                        );
                        let _ = GlobalUnlock(hmem);
                        if !SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                            ctx.rendered_receipt = true;
                        } else {
                            let _ = GlobalFree(hmem);
                        }
                    } else {
                        let _ = GlobalFree(hmem);
                    }
                }
            }
            return 0;
        }
        if msg == WM_RENDERALLFORMATS {
            return 0;
        }
        DefWindowProcW(hwnd, msg, w_param, l_param)
    }
}
