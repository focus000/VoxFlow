#![allow(dead_code, non_camel_case_types, non_snake_case)]

use core::ffi::c_void;
use core::mem::size_of;

pub type HANDLE = *mut c_void;
pub type HWND = *mut c_void;
pub type HINSTANCE = *mut c_void;
pub type HMODULE = *mut c_void;
pub type HICON = *mut c_void;
pub type HCURSOR = *mut c_void;
pub type HBRUSH = *mut c_void;
pub type HMENU = *mut c_void;
pub type HDC = *mut c_void;
pub type HBITMAP = *mut c_void;
pub type HFONT = *mut c_void;
pub type HGDIOBJ = *mut c_void;
pub type HHOOK = *mut c_void;
pub type HMONITOR = *mut c_void;
pub type HGLOBAL = *mut c_void;
pub type HKEY = *mut c_void;

pub type BOOL = i32;
pub type UINT = u32;
pub type DWORD = u32;
pub type WORD = u16;
pub type LONG = i32;
pub type LONG_PTR = isize;
pub type WPARAM = usize;
pub type LPARAM = isize;
pub type LRESULT = isize;
pub type HRESULT = i32;
pub type LSTATUS = i32;

pub type WNDPROC = Option<unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT>;
pub type HOOKPROC = Option<unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT>;
pub type FARPROC = Option<unsafe extern "system" fn() -> isize>;

pub const FALSE: BOOL = 0;
pub const TRUE: BOOL = 1;

pub const INVALID_HANDLE_VALUE: HANDLE = (-1_isize) as HANDLE;
pub const HWND_TOPMOST: HWND = (-1_isize) as HWND;
pub const HWND_MESSAGE: HWND = (-3_isize) as HWND;
pub const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: HANDLE = (-4_isize) as HANDLE;

pub const HKEY_CURRENT_USER: HKEY = 0x8000_0001_usize as HKEY;
pub const KEY_READ: DWORD = 0x20019;
pub const REG_DWORD: DWORD = 4;
pub const ERROR_SUCCESS: LSTATUS = 0;
pub const ERROR_PIPE_CONNECTED: DWORD = 535;
pub const ATTACH_PARENT_PROCESS: DWORD = 0xFFFF_FFFF;

pub const WS_POPUP: DWORD = 0x8000_0000;
pub const WS_EX_TOPMOST: DWORD = 0x0000_0008;
pub const WS_EX_TRANSPARENT: DWORD = 0x0000_0020;
pub const WS_EX_TOOLWINDOW: DWORD = 0x0000_0080;
pub const WS_EX_LAYERED: DWORD = 0x0008_0000;
pub const WS_EX_NOACTIVATE: DWORD = 0x0800_0000;

pub const SW_HIDE: i32 = 0;
pub const SW_SHOWNOACTIVATE: i32 = 4;

pub const SWP_NOSIZE: UINT = 0x0001;
pub const SWP_NOMOVE: UINT = 0x0002;
pub const SWP_NOZORDER: UINT = 0x0004;
pub const SWP_NOACTIVATE: UINT = 0x0010;
pub const SWP_SHOWWINDOW: UINT = 0x0040;
pub const SWP_HIDEWINDOW: UINT = 0x0080;

pub const WM_DESTROY: UINT = 0x0002;
pub const WM_CLOSE: UINT = 0x0010;
pub const WM_QUIT: UINT = 0x0012;
pub const WM_ERASEBKGND: UINT = 0x0014;
pub const WM_SETTINGCHANGE: UINT = 0x001A;
pub const WM_MOUSEACTIVATE: UINT = 0x0021;
pub const WM_NCCREATE: UINT = 0x0081;
pub const WM_NCACTIVATE: UINT = 0x0086;
pub const WM_KEYDOWN: UINT = 0x0100;
pub const WM_KEYUP: UINT = 0x0101;
pub const WM_COMMAND: UINT = 0x0111;
pub const WM_TIMER: UINT = 0x0113;
pub const WM_SYSKEYDOWN: UINT = 0x0104;
pub const WM_SYSKEYUP: UINT = 0x0105;
pub const WM_RBUTTONUP: UINT = 0x0205;
pub const WM_LBUTTONDBLCLK: UINT = 0x0203;
pub const WM_CONTEXTMENU: UINT = 0x007B;
pub const WM_DPICHANGED: UINT = 0x02E0;
pub const WM_RENDERFORMAT: UINT = 0x0305;
pub const WM_RENDERALLFORMATS: UINT = 0x0306;
pub const WM_APP: UINT = 0x8000;

pub const MA_NOACTIVATE: LRESULT = 3;
pub const PM_REMOVE: UINT = 0x0001;
pub const QS_ALLINPUT: DWORD = 0x04FF;
pub const WAIT_OBJECT_0: DWORD = 0;

pub const GWLP_USERDATA: i32 = -21;
pub const GWL_STYLE: i32 = -16;
pub const ES_PASSWORD: LONG = 0x0020;

pub const DWMWA_WINDOW_CORNER_PREFERENCE: DWORD = 33;
pub const DWMWCP_ROUND: DWORD = 2;
pub const DWMWA_SYSTEMBACKDROP_TYPE: DWORD = 38;
pub const DWMSBT_TRANSIENTWINDOW: DWORD = 3;

pub const ULW_ALPHA: DWORD = 0x0000_0002;
pub const AC_SRC_OVER: u8 = 0x00;
pub const AC_SRC_ALPHA: u8 = 0x01;
pub const BI_RGB: DWORD = 0;
pub const DIB_RGB_COLORS: UINT = 0;
pub const TRANSPARENT: i32 = 1;
pub const DT_LEFT: UINT = 0x0000;
pub const DT_WORDBREAK: UINT = 0x0010;
pub const DT_NOPREFIX: UINT = 0x0800;
pub const DT_END_ELLIPSIS: UINT = 0x8000;
pub const CLEARTYPE_QUALITY: DWORD = 5;
pub const DEFAULT_CHARSET: DWORD = 1;
pub const FW_NORMAL: i32 = 400;

pub const MONITOR_DEFAULTTONEAREST: DWORD = 0x0000_0002;
pub const SPI_GETCLIENTAREAANIMATION: UINT = 0x1042;

pub const WH_KEYBOARD_LL: i32 = 13;
pub const HC_ACTION: i32 = 0;
pub const LLKHF_INJECTED: DWORD = 0x0000_0010;
pub const LLKHF_UP: DWORD = 0x0000_0080;
pub const THREAD_PRIORITY_HIGHEST: i32 = 2;

pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_LWIN: u16 = 0x5B;
pub const VK_RWIN: u16 = 0x5C;
pub const VK_F14: u16 = 0x7D;
pub const VK_LSHIFT: u16 = 0xA0;
pub const VK_RSHIFT: u16 = 0xA1;
pub const VK_LCONTROL: u16 = 0xA2;
pub const VK_RCONTROL: u16 = 0xA3;
pub const VK_LMENU: u16 = 0xA4;
pub const VK_RMENU: u16 = 0xA5;
pub const VK_V: u16 = 0x56;

pub const INPUT_KEYBOARD: DWORD = 1;
pub const KEYEVENTF_KEYUP: DWORD = 0x0002;
pub const KEYEVENTF_UNICODE: DWORD = 0x0004;

pub const CF_TEXT: UINT = 1;
pub const CF_BITMAP: UINT = 2;
pub const CF_METAFILEPICT: UINT = 3;
pub const CF_OEMTEXT: UINT = 7;
pub const CF_DIB: UINT = 8;
pub const CF_PALETTE: UINT = 9;
pub const CF_UNICODETEXT: UINT = 13;
pub const CF_ENHMETAFILE: UINT = 14;
pub const CF_HDROP: UINT = 15;
pub const CF_DIBV5: UINT = 17;
pub const GMEM_MOVEABLE: UINT = 0x0002;

pub const PROCESS_QUERY_LIMITED_INFORMATION: DWORD = 0x1000;

pub const PIPE_ACCESS_DUPLEX: DWORD = 0x0000_0003;
pub const PIPE_TYPE_BYTE: DWORD = 0x0000_0000;
pub const PIPE_READMODE_BYTE: DWORD = 0x0000_0000;
pub const PIPE_WAIT: DWORD = 0x0000_0000;
pub const PIPE_REJECT_REMOTE_CLIENTS: DWORD = 0x0000_0008;
pub const PIPE_UNLIMITED_INSTANCES: DWORD = 255;

pub const NIM_ADD: DWORD = 0x0000_0000;
pub const NIM_MODIFY: DWORD = 0x0000_0001;
pub const NIM_DELETE: DWORD = 0x0000_0002;
pub const NIM_SETVERSION: DWORD = 0x0000_0004;
pub const NIF_MESSAGE: UINT = 0x0000_0001;
pub const NIF_ICON: UINT = 0x0000_0002;
pub const NIF_TIP: UINT = 0x0000_0004;
pub const NIF_INFO: UINT = 0x0000_0010;
pub const NIF_SHOWTIP: UINT = 0x0000_0080;
pub const NIIF_INFO: DWORD = 0x0000_0001;
pub const NIIF_NOSOUND: DWORD = 0x0000_0010;
pub const NOTIFYICON_VERSION_4: UINT = 4;

pub const MF_STRING: UINT = 0x0000_0000;
pub const MF_GRAYED: UINT = 0x0000_0001;
pub const MF_DISABLED: UINT = 0x0000_0002;
pub const MF_SEPARATOR: UINT = 0x0000_0800;
pub const MF_CHECKED: UINT = 0x0000_0008;
pub const TPM_RIGHTBUTTON: UINT = 0x0002;
pub const TPM_BOTTOMALIGN: UINT = 0x0020;
pub const TPM_NONOTIFY: UINT = 0x0080;
pub const TPM_RETURNCMD: UINT = 0x0100;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct POINT {
    pub x: LONG,
    pub y: LONG,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SIZE {
    pub cx: LONG,
    pub cy: LONG,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RECT {
    pub left: LONG,
    pub top: LONG,
    pub right: LONG,
    pub bottom: LONG,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MSG {
    pub hwnd: HWND,
    pub message: UINT,
    pub w_param: WPARAM,
    pub l_param: LPARAM,
    pub time: DWORD,
    pub pt: POINT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WNDCLASSEXW {
    pub cb_size: UINT,
    pub style: UINT,
    pub lpfn_wnd_proc: WNDPROC,
    pub cb_cls_extra: i32,
    pub cb_wnd_extra: i32,
    pub h_instance: HINSTANCE,
    pub h_icon: HICON,
    pub h_cursor: HCURSOR,
    pub hbr_background: HBRUSH,
    pub lpsz_menu_name: *const u16,
    pub lpsz_class_name: *const u16,
    pub h_icon_sm: HICON,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CREATESTRUCTW {
    pub lp_create_params: *mut c_void,
    pub h_instance: HINSTANCE,
    pub h_menu: HMENU,
    pub hwnd_parent: HWND,
    pub cy: i32,
    pub cx: i32,
    pub y: i32,
    pub x: i32,
    pub style: LONG,
    pub lpsz_name: *const u16,
    pub lpsz_class: *const u16,
    pub dw_ex_style: DWORD,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BLENDFUNCTION {
    pub blend_op: u8,
    pub blend_flags: u8,
    pub source_constant_alpha: u8,
    pub alpha_format: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct BITMAPINFOHEADER {
    pub bi_size: DWORD,
    pub bi_width: LONG,
    pub bi_height: LONG,
    pub bi_planes: WORD,
    pub bi_bit_count: WORD,
    pub bi_compression: DWORD,
    pub bi_size_image: DWORD,
    pub bi_x_pels_per_meter: LONG,
    pub bi_y_pels_per_meter: LONG,
    pub bi_clr_used: DWORD,
    pub bi_clr_important: DWORD,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct BITMAPINFO {
    pub bmi_header: BITMAPINFOHEADER,
    pub bmi_colors: [u32; 1],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MONITORINFO {
    pub cb_size: DWORD,
    pub rc_monitor: RECT,
    pub rc_work: RECT,
    pub dw_flags: DWORD,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KBDLLHOOKSTRUCT {
    pub vk_code: DWORD,
    pub scan_code: DWORD,
    pub flags: DWORD,
    pub time: DWORD,
    pub dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MOUSEINPUT {
    pub dx: LONG,
    pub dy: LONG,
    pub mouse_data: DWORD,
    pub dw_flags: DWORD,
    pub time: DWORD,
    pub dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KEYBDINPUT {
    pub w_vk: WORD,
    pub w_scan: WORD,
    pub dw_flags: DWORD,
    pub time: DWORD,
    pub dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union INPUT_UNION {
    pub mi: MOUSEINPUT,
    pub ki: KEYBDINPUT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct INPUT {
    pub input_type: DWORD,
    pub u: INPUT_UNION,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ICONINFO {
    pub f_icon: BOOL,
    pub x_hotspot: DWORD,
    pub y_hotspot: DWORD,
    pub hbm_mask: HBITMAP,
    pub hbm_color: HBITMAP,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GUITHREADINFO {
    pub cb_size: DWORD,
    pub flags: DWORD,
    pub hwnd_active: HWND,
    pub hwnd_focus: HWND,
    pub hwnd_capture: HWND,
    pub hwnd_menu_owner: HWND,
    pub hwnd_move_size: HWND,
    pub hwnd_caret: HWND,
    pub rc_caret: RECT,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct GUID {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NOTIFYICONDATAW {
    pub cb_size: DWORD,
    pub h_wnd: HWND,
    pub u_id: UINT,
    pub u_flags: UINT,
    pub u_callback_message: UINT,
    pub h_icon: HICON,
    pub sz_tip: [u16; 128],
    pub dw_state: DWORD,
    pub dw_state_mask: DWORD,
    pub sz_info: [u16; 256],
    pub u_timeout_or_version: UINT,
    pub sz_info_title: [u16; 64],
    pub dw_info_flags: DWORD,
    pub guid_item: GUID,
    pub h_balloon_icon: HICON,
}

const _: () = assert!(size_of::<INPUT>() == 40);
const _: () = assert!(size_of::<MSG>() == 48);
const _: () = assert!(size_of::<WNDCLASSEXW>() == 80);
const _: () = assert!(size_of::<KBDLLHOOKSTRUCT>() == 24);
const _: () = assert!(size_of::<MONITORINFO>() == 40);
const _: () = assert!(size_of::<ICONINFO>() == 32);
const _: () = assert!(size_of::<GUITHREADINFO>() == 72);
const _: () = assert!(size_of::<NOTIFYICONDATAW>() == 976);

pub fn to_wide_nul(s: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = s.encode_utf16().collect();
    wide.push(0);
    wide
}

pub fn from_wide_slice(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

extern "C" {
    pub fn vf_win32_query_uia_focus(
        out_is_password: *mut u8,
        out_selection: *mut u16,
        max_chars: u32,
        out_selection_len: *mut u32,
    ) -> i32;
}

extern "system" {
    pub fn GetModuleHandleW(lp_module_name: *const u16) -> HMODULE;
    pub fn GetModuleFileNameW(h_module: HMODULE, lp_filename: *mut u16, n_size: DWORD) -> DWORD;
    pub fn GetCurrentThreadId() -> DWORD;
    pub fn GetCurrentProcessId() -> DWORD;
    pub fn ProcessIdToSessionId(dw_process_id: DWORD, p_session_id: *mut DWORD) -> BOOL;
    pub fn GetCurrentThread() -> HANDLE;
    pub fn SetThreadPriority(h_thread: HANDLE, n_priority: i32) -> BOOL;
    pub fn GetTickCount64() -> u64;
    pub fn OpenProcess(dw_desired_access: DWORD, b_inherit_handle: BOOL, dw_process_id: DWORD) -> HANDLE;
    pub fn QueryFullProcessImageNameW(
        h_process: HANDLE,
        dw_flags: DWORD,
        lp_exe_name: *mut u16,
        lpdw_size: *mut DWORD,
    ) -> BOOL;
    pub fn CloseHandle(h_object: HANDLE) -> BOOL;
    pub fn GetLastError() -> DWORD;
    pub fn CreateNamedPipeW(
        lp_name: *const u16,
        dw_open_mode: DWORD,
        dw_pipe_mode: DWORD,
        n_max_instances: DWORD,
        n_out_buffer_size: DWORD,
        n_in_buffer_size: DWORD,
        n_default_time_out: DWORD,
        lp_security_attributes: *mut c_void,
    ) -> HANDLE;
    pub fn ConnectNamedPipe(h_named_pipe: HANDLE, lp_overlapped: *mut c_void) -> BOOL;
    pub fn DisconnectNamedPipe(h_named_pipe: HANDLE) -> BOOL;
    pub fn FlushFileBuffers(h_file: HANDLE) -> BOOL;
    pub fn ReadFile(
        h_file: HANDLE,
        lp_buffer: *mut c_void,
        n_number_of_bytes_to_read: DWORD,
        lp_number_of_bytes_read: *mut DWORD,
        lp_overlapped: *mut c_void,
    ) -> BOOL;
    pub fn WriteFile(
        h_file: HANDLE,
        lp_buffer: *const c_void,
        n_number_of_bytes_to_write: DWORD,
        lp_number_of_bytes_written: *mut DWORD,
        lp_overlapped: *mut c_void,
    ) -> BOOL;
    pub fn GlobalAlloc(u_flags: UINT, dw_bytes: usize) -> HGLOBAL;
    pub fn GlobalFree(h_mem: HGLOBAL) -> HGLOBAL;
    pub fn GlobalLock(h_mem: HGLOBAL) -> *mut c_void;
    pub fn GlobalUnlock(h_mem: HGLOBAL) -> BOOL;
    pub fn GlobalSize(h_mem: HGLOBAL) -> usize;
    pub fn LoadLibraryW(lp_lib_file_name: *const u16) -> HMODULE;
    pub fn FreeLibrary(h_lib_module: HMODULE) -> BOOL;
    pub fn GetProcAddress(h_module: HMODULE, lp_proc_name: *const u8) -> FARPROC;
    pub fn AttachConsole(dw_process_id: DWORD) -> BOOL;
    pub fn Sleep(dw_milliseconds: DWORD);

    pub fn SetProcessDpiAwarenessContext(value: HANDLE) -> BOOL;
    pub fn GetDpiForWindow(hwnd: HWND) -> UINT;
    pub fn GetDpiForSystem() -> UINT;
    pub fn SystemParametersInfoW(
        ui_action: UINT,
        ui_param: UINT,
        pv_param: *mut c_void,
        f_win_ini: UINT,
    ) -> BOOL;
    pub fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> WORD;
    pub fn CreateWindowExW(
        dw_ex_style: DWORD,
        lp_class_name: *const u16,
        lp_window_name: *const u16,
        dw_style: DWORD,
        x: i32,
        y: i32,
        n_width: i32,
        n_height: i32,
        h_wnd_parent: HWND,
        h_menu: HMENU,
        h_instance: HINSTANCE,
        lp_param: *mut c_void,
    ) -> HWND;
    pub fn DestroyWindow(h_wnd: HWND) -> BOOL;
    pub fn DefWindowProcW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
    pub fn ShowWindow(h_wnd: HWND, n_cmd_show: i32) -> BOOL;
    pub fn SetWindowPos(
        h_wnd: HWND,
        h_wnd_insert_after: HWND,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        u_flags: UINT,
    ) -> BOOL;
    pub fn UpdateLayeredWindow(
        h_wnd: HWND,
        hdc_dst: HDC,
        ppt_dst: *const POINT,
        psize: *const SIZE,
        hdc_src: HDC,
        ppt_src: *const POINT,
        cr_key: DWORD,
        pblend: *const BLENDFUNCTION,
        dw_flags: DWORD,
    ) -> BOOL;
    pub fn GetWindowLongPtrW(h_wnd: HWND, n_index: i32) -> LONG_PTR;
    pub fn SetWindowLongPtrW(h_wnd: HWND, n_index: i32, dw_new_long: LONG_PTR) -> LONG_PTR;
    pub fn GetWindowLongW(h_wnd: HWND, n_index: i32) -> LONG;
    pub fn GetMessageW(
        lp_msg: *mut MSG,
        h_wnd: HWND,
        w_msg_filter_min: UINT,
        w_msg_filter_max: UINT,
    ) -> BOOL;
    pub fn PeekMessageW(
        lp_msg: *mut MSG,
        h_wnd: HWND,
        w_msg_filter_min: UINT,
        w_msg_filter_max: UINT,
        w_remove_msg: UINT,
    ) -> BOOL;
    pub fn TranslateMessage(lp_msg: *const MSG) -> BOOL;
    pub fn DispatchMessageW(lp_msg: *const MSG) -> LRESULT;
    pub fn PostMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> BOOL;
    pub fn PostThreadMessageW(
        id_thread: DWORD,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> BOOL;
    pub fn PostQuitMessage(n_exit_code: i32);
    pub fn SetTimer(h_wnd: HWND, n_id_event: usize, u_elapse: UINT, lp_timer_func: *const c_void) -> usize;
    pub fn KillTimer(h_wnd: HWND, u_id_event: usize) -> BOOL;
    pub fn MsgWaitForMultipleObjects(
        n_count: DWORD,
        p_handles: *const HANDLE,
        f_wait_all: BOOL,
        dw_milliseconds: DWORD,
        dw_wake_mask: DWORD,
    ) -> DWORD;
    pub fn SetWindowsHookExW(
        id_hook: i32,
        lpfn: HOOKPROC,
        hmod: HINSTANCE,
        dw_thread_id: DWORD,
    ) -> HHOOK;
    pub fn UnhookWindowsHookEx(hhk: HHOOK) -> BOOL;
    pub fn CallNextHookEx(hhk: HHOOK, n_code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
    pub fn GetAsyncKeyState(v_key: i32) -> i16;
    pub fn SendInput(c_inputs: UINT, p_inputs: *const INPUT, cb_size: i32) -> UINT;
    pub fn GetForegroundWindow() -> HWND;
    pub fn GetWindowThreadProcessId(h_wnd: HWND, lpdw_process_id: *mut DWORD) -> DWORD;
    pub fn GetWindowTextW(h_wnd: HWND, lp_string: *mut u16, n_max_count: i32) -> i32;
    pub fn GetClassNameW(h_wnd: HWND, lp_class_name: *mut u16, n_max_count: i32) -> i32;
    pub fn GetGUIThreadInfo(id_thread: DWORD, pgui: *mut GUITHREADINFO) -> BOOL;
    pub fn MonitorFromPoint(pt: POINT, dw_flags: DWORD) -> HMONITOR;
    pub fn MonitorFromWindow(hwnd: HWND, dw_flags: DWORD) -> HMONITOR;
    pub fn GetMonitorInfoW(h_monitor: HMONITOR, lpmi: *mut MONITORINFO) -> BOOL;
    pub fn GetDC(h_wnd: HWND) -> HDC;
    pub fn ReleaseDC(h_wnd: HWND, h_dc: HDC) -> i32;
    pub fn DrawTextW(
        hdc: HDC,
        lpch_text: *const u16,
        cch_text: i32,
        lprc: *mut RECT,
        format: UINT,
    ) -> i32;
    pub fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    pub fn SetTextColor(hdc: HDC, color: DWORD) -> DWORD;
    pub fn CreateIconIndirect(piconinfo: *const ICONINFO) -> HICON;
    pub fn DestroyIcon(h_icon: HICON) -> BOOL;
    pub fn CreatePopupMenu() -> HMENU;
    pub fn AppendMenuW(
        h_menu: HMENU,
        u_flags: UINT,
        u_id_new_item: usize,
        lp_new_item: *const u16,
    ) -> BOOL;
    pub fn DestroyMenu(h_menu: HMENU) -> BOOL;
    pub fn SetForegroundWindow(h_wnd: HWND) -> BOOL;
    pub fn TrackPopupMenuEx(
        hmenu: HMENU,
        fu_flags: UINT,
        x: i32,
        y: i32,
        hwnd: HWND,
        lptpm: *mut c_void,
    ) -> BOOL;
    pub fn GetCursorPos(lp_point: *mut POINT) -> BOOL;
    pub fn OpenClipboard(h_wnd_new_owner: HWND) -> BOOL;
    pub fn CloseClipboard() -> BOOL;
    pub fn EmptyClipboard() -> BOOL;
    pub fn GetClipboardSequenceNumber() -> DWORD;
    pub fn SetClipboardData(u_format: UINT, h_mem: HANDLE) -> HANDLE;
    pub fn GetClipboardData(u_format: UINT) -> HANDLE;
    pub fn EnumClipboardFormats(format: UINT) -> UINT;

    pub fn CreateCompatibleDC(hdc: HDC) -> HDC;
    pub fn DeleteDC(hdc: HDC) -> BOOL;
    pub fn CreateDIBSection(
        hdc: HDC,
        pbmi: *const BITMAPINFO,
        usage: UINT,
        ppv_bits: *mut *mut c_void,
        h_section: HANDLE,
        offset: DWORD,
    ) -> HBITMAP;
    pub fn CreateBitmap(
        n_width: i32,
        n_height: i32,
        n_planes: UINT,
        n_bit_count: UINT,
        lp_bits: *const c_void,
    ) -> HBITMAP;
    pub fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
    pub fn DeleteObject(ho: HGDIOBJ) -> BOOL;
    pub fn CreateFontW(
        c_height: i32,
        c_width: i32,
        c_escapement: i32,
        c_orientation: i32,
        c_weight: i32,
        b_italic: DWORD,
        b_underline: DWORD,
        b_strike_out: DWORD,
        i_char_set: DWORD,
        i_out_precision: DWORD,
        i_clip_precision: DWORD,
        i_quality: DWORD,
        i_pitch_and_family: DWORD,
        psz_face_name: *const u16,
    ) -> HFONT;

    pub fn DwmSetWindowAttribute(
        hwnd: HWND,
        dw_attribute: DWORD,
        pv_attribute: *const c_void,
        cb_attribute: DWORD,
    ) -> HRESULT;

    pub fn RegOpenKeyExW(
        h_key: HKEY,
        lp_sub_key: *const u16,
        ul_options: DWORD,
        sam_desired: DWORD,
        phk_result: *mut HKEY,
    ) -> LSTATUS;
    pub fn RegQueryValueExW(
        h_key: HKEY,
        lp_value_name: *const u16,
        lp_reserved: *mut DWORD,
        lp_type: *mut DWORD,
        lp_data: *mut u8,
        lpcb_data: *mut DWORD,
    ) -> LSTATUS;
    pub fn RegCloseKey(h_key: HKEY) -> LSTATUS;

    pub fn Shell_NotifyIconW(dw_message: DWORD, lp_data: *mut NOTIFYICONDATAW) -> BOOL;
}
