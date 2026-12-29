use core::ffi::{c_char, CStr};
use std::env;
use std::ffi::CString;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use voxflow_core::{
    truncate_utf8_grapheme_safe, HudContextBadge, HudViewModel, TriggerMode, VoxError, VoxResult,
    VoxSessionState,
};
use voxflow_ffi::{
    VfHudSnapshot, VF_CONTEXT_CHAT_MESSAGING, VF_CONTEXT_CODE_IDE, VF_CONTEXT_EMAIL,
    VF_CONTEXT_PROSE_DOCUMENT, VF_CONTEXT_SELECTED_TEXT_COMMAND, VF_CONTEXT_TERMINAL_CLI,
    VF_HUD_GHOST_BUF_CAP, VF_HUD_LABEL_BUF_CAP, VF_OK, VF_STATE_CAPTURING,
    VF_STATE_COMMITTED_WATCH, VF_STATE_IDLE, VF_STATE_INJECTING, VF_STATE_NOTICE,
    VF_STATE_POLISHING, VF_TRIGGER_HANDS_FREE_LOCKED, VF_TRIGGER_PUSH_TO_TALK,
    VF_TRIGGER_TOGGLE_TO_TALK,
};

use crate::ipc::IpcContextPayload;

pub const VF_LINUX_HUD_NONE: u32 = 0;
pub const VF_LINUX_HUD_WAYLAND_LAYER_SHELL: u32 = 1;
pub const VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND: u32 = 2;
pub const VF_LINUX_HUD_X11_OVERRIDE_REDIRECT: u32 = 3;

pub const VF_LINUX_HOTKEY_EVENT_NONE: u32 = 0;
pub const VF_LINUX_HOTKEY_EVENT_TRIGGER_DOWN: u32 = 1;
pub const VF_LINUX_HOTKEY_EVENT_TRIGGER_UP: u32 = 2;
pub const VF_LINUX_HOTKEY_EVENT_ESCAPE: u32 = 3;

/// Display server backend selected for the Linux non-activating floating HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxHudBackend {
    HeadlessNone,
    WaylandLayerShell,
    SuppressedMutterWayland,
    X11OverrideRedirect,
}

impl LinuxHudBackend {
    pub const fn from_tag(tag: u32) -> Self {
        match tag {
            VF_LINUX_HUD_WAYLAND_LAYER_SHELL => Self::WaylandLayerShell,
            VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND => Self::SuppressedMutterWayland,
            VF_LINUX_HUD_X11_OVERRIDE_REDIRECT => Self::X11OverrideRedirect,
            _ => Self::HeadlessNone,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HeadlessNone => "headless_none",
            Self::WaylandLayerShell => "wayland_wlr_layer_shell_v1",
            Self::SuppressedMutterWayland => "suppressed_gnome_mutter_wayland_guard",
            Self::X11OverrideRedirect => "x11_override_redirect_argb_clickthrough",
        }
    }
}

/// Structured X11/Xvfb and Wayland-guard HUD self-test verification report.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfLinuxHudSelfTestReport {
    pub backend_tag: u32,
    pub override_redirect: bool,
    pub has_rgba_32bit_visual: bool,
    pub has_notification_type_atom: bool,
    pub has_above_state_atom: bool,
    pub input_shape_is_empty: bool,
    pub focus_preserved_across_all_states: bool,
    pub saw_176x40: bool,
    pub saw_212x40: bool,
    pub saw_380x88: bool,
    pub unmapped_on_idle: bool,
    pub mutter_guard_verified: bool,
    pub wayland_layer_shell_guard_verified: bool,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawLinuxHotkeyStatus {
    display_connected: bool,
    grab_succeeded: bool,
    used_fallback: bool,
    escape_grabbed: bool,
    requested_shortcut: [c_char; 32],
    active_shortcut: [c_char; 32],
    error_detail: [c_char; 128],
}

impl Default for RawLinuxHotkeyStatus {
    fn default() -> Self {
        Self {
            display_connected: false,
            grab_succeeded: false,
            used_fallback: false,
            escape_grabbed: false,
            requested_shortcut: [0; 32],
            active_shortcut: [0; 32],
            error_detail: [0; 128],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawLinuxHotkeyEvent {
    kind: u32,
    x11_time_ms: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawLinuxX11WindowContext {
    found: bool,
    window_xid: u64,
    wm_instance: [c_char; 128],
    wm_class: [c_char; 128],
    window_title: [c_char; 256],
}

impl Default for RawLinuxX11WindowContext {
    fn default() -> Self {
        Self {
            found: false,
            window_xid: 0,
            wm_instance: [0; 128],
            wm_class: [0; 128],
            window_title: [0; 256],
        }
    }
}

/// Physical X11 global hotkey event emitted after synthetic auto-repeat filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEventKind {
    TriggerDown,
    TriggerUp,
    Escape,
}

/// Timestamped X11 global hotkey event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinuxHotkeyEvent {
    pub kind: HotkeyEventKind,
    pub x11_time_ms: u64,
}

/// Diagnostic snapshot of the X11 root-window hotkey grabber.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxHotkeyStatus {
    pub display_connected: bool,
    pub grab_succeeded: bool,
    pub used_fallback: bool,
    pub escape_grabbed: bool,
    pub requested_shortcut: String,
    pub active_shortcut: String,
    pub error_detail: String,
}

/// Active X11 window metadata read from `_NET_ACTIVE_WINDOW` (`WM_CLASS` and `_NET_WM_NAME`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct X11WindowContext {
    pub found: bool,
    pub window_xid: u64,
    pub wm_instance: String,
    pub wm_class: String,
    pub window_title: String,
}

#[derive(Debug, Default, Deserialize)]
struct LinuxUserConfigFile {
    #[serde(default)]
    trigger_key: Option<String>,
    #[serde(default)]
    allow_fallback: Option<bool>,
}

#[cfg(target_os = "linux")]
extern "C" {
    fn vf_linux_classify_hud_backend(
        wayland_display: *const c_char,
        x11_display: *const c_char,
        xdg_current_desktop: *const c_char,
        layer_shell_supported: bool,
    ) -> u32;
    fn vf_linux_desktop_init(out_backend_tag: *mut u32) -> i32;
    fn vf_linux_desktop_apply_hud(snapshot: *const VfHudSnapshot) -> i32;
    fn vf_linux_desktop_pump_events();
    fn vf_linux_desktop_take_tray_toggle_requests() -> u32;
    fn vf_linux_desktop_take_tray_cancel_requests() -> u32;
    fn vf_linux_desktop_shutdown();
    fn vf_linux_x11_hotkey_init(
        preferred_shortcut: *const c_char,
        allow_fallback: bool,
        out_status: *mut RawLinuxHotkeyStatus,
    ) -> i32;
    fn vf_linux_x11_hotkey_get_status(out_status: *mut RawLinuxHotkeyStatus);
    fn vf_linux_x11_set_escape_grab(active: bool) -> i32;
    fn vf_linux_x11_poll_hotkey_event(out_event: *mut RawLinuxHotkeyEvent) -> bool;
    fn vf_linux_x11_hotkey_shutdown();
    fn vf_linux_x11_query_active_window(out_ctx: *mut RawLinuxX11WindowContext) -> i32;
    fn vf_linux_x11_has_xtest() -> bool;
    fn vf_linux_clipboard_get_utf8(
        out_utf8: *mut *mut c_char,
        out_len: *mut usize,
        out_has_text: *mut bool,
    ) -> i32;
    fn vf_linux_clipboard_free_utf8(utf8_ptr: *mut c_char);
    fn vf_linux_clipboard_set_utf8(utf8_ptr: *const c_char, utf8_len: usize) -> i32;
    fn vf_linux_x11_send_paste_shortcut(terminal_shift: bool) -> i32;
    fn vf_linux_hud_self_test(out_report: *mut VfLinuxHudSelfTestReport) -> i32;
}

fn read_fixed_c_buf(buf: &[c_char]) -> String {
    let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..nul_pos].iter().map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn write_fixed_c_buf<const N: usize>(dst: &mut [c_char; N], text: &str) -> usize {
    dst.fill(0);
    if N <= 1 || text.is_empty() {
        return 0;
    }
    let safe = truncate_utf8_grapheme_safe(text, N - 1);
    for (idx, byte) in safe.as_bytes().iter().enumerate() {
        dst[idx] = *byte as c_char;
    }
    safe.len()
}

fn raw_hotkey_status_to_rust(raw: &RawLinuxHotkeyStatus) -> LinuxHotkeyStatus {
    LinuxHotkeyStatus {
        display_connected: raw.display_connected,
        grab_succeeded: raw.grab_succeeded,
        used_fallback: raw.used_fallback,
        escape_grabbed: raw.escape_grabbed,
        requested_shortcut: read_fixed_c_buf(&raw.requested_shortcut),
        active_shortcut: read_fixed_c_buf(&raw.active_shortcut),
        error_detail: read_fixed_c_buf(&raw.error_detail),
    }
}

/// Resolves the optional Linux trigger configuration file path (`$XDG_CONFIG_HOME/voxflow/config.json`).
pub fn resolve_linux_config_path() -> Option<PathBuf> {
    if let Some(override_cfg) = env::var_os("VOXFLOW_CONFIG_PATH") {
        if !override_cfg.is_empty() {
            return Some(PathBuf::from(override_cfg));
        }
    }
    if let Some(xdg_cfg) = env::var_os("XDG_CONFIG_HOME") {
        if !xdg_cfg.is_empty() {
            return Some(PathBuf::from(xdg_cfg).join("voxflow/config.json"));
        }
    }
    if let Some(home) = env::var_os("HOME") {
        if !home.is_empty() {
            return Some(PathBuf::from(home).join(".config/voxflow/config.json"));
        }
    }
    None
}

/// Resolves `(preferred_shortcut, allow_fallback)` from `VOXFLOW_TRIGGER_KEY` or `config.json` content.
pub fn resolve_trigger_key_from_sources(
    env_trigger: Option<&str>,
    config_json: Option<&str>,
) -> (String, bool) {
    if let Some(raw_env) = env_trigger {
        let trimmed = raw_env.trim();
        if !trimmed.is_empty() {
            let is_auto = trimmed.eq_ignore_ascii_case("default")
                || trimmed.eq_ignore_ascii_case("auto");
            let key = if is_auto { "f5" } else { trimmed };
            return (key.to_owned(), is_auto);
        }
    }

    if let Some(raw_json) = config_json {
        if let Ok(parsed) = serde_json::from_str::<LinuxUserConfigFile>(raw_json) {
            if let Some(raw_key) = parsed.trigger_key {
                let trimmed = raw_key.trim();
                if !trimmed.is_empty() {
                    let is_auto = trimmed.eq_ignore_ascii_case("default")
                        || trimmed.eq_ignore_ascii_case("auto");
                    let key = if is_auto { "f5" } else { trimmed };
                    let allow_fb = parsed.allow_fallback.unwrap_or(is_auto);
                    return (key.to_owned(), allow_fb);
                }
            }
        }
    }

    ("f5".to_owned(), true)
}

/// Resolves the active Linux global trigger shortcut and fallback policy from environment or `~/.config/voxflow/config.json`.
pub fn resolve_trigger_key_config() -> (String, bool) {
    let env_val = env::var("VOXFLOW_TRIGGER_KEY").ok();
    let cfg_val = resolve_linux_config_path().and_then(|p| fs::read_to_string(p).ok());
    resolve_trigger_key_from_sources(env_val.as_deref(), cfg_val.as_deref())
}

/// Converts a domain [`HudViewModel`] and [`VoxSessionState`] into the C99 [`VfHudSnapshot`] struct.
pub fn hud_view_model_to_ffi(vm: &HudViewModel, state: &VoxSessionState) -> VfHudSnapshot {
    let mut out = VfHudSnapshot::default();
    out.visible = vm.visible;
    out.can_take_focus = false;
    out.secure_lock = vm.secure_lock;
    out.ghost_has_top_fade = vm.ghost_has_top_fade;
    out.state_tag = match state {
        VoxSessionState::Idle => VF_STATE_IDLE,
        VoxSessionState::Capturing { .. } => VF_STATE_CAPTURING,
        VoxSessionState::Polishing { .. } => VF_STATE_POLISHING,
        VoxSessionState::Injecting { .. } => VF_STATE_INJECTING,
        VoxSessionState::CommittedWatch { .. } => VF_STATE_COMMITTED_WATCH,
        VoxSessionState::Notice { .. } => VF_STATE_NOTICE,
    };
    out.trigger_mode = match vm.trigger_mode.unwrap_or(TriggerMode::PushToTalk) {
        TriggerMode::PushToTalk => VF_TRIGGER_PUSH_TO_TALK,
        TriggerMode::ToggleToTalk => VF_TRIGGER_TOGGLE_TO_TALK,
        TriggerMode::HandsFreeLocked => VF_TRIGGER_HANDS_FREE_LOCKED,
    };
    out.geometry_tag = vm.geometry.discriminant_u32();
    out.signal_tag = vm.signal.discriminant_u32();
    out.context_badge_tag = match vm.context_badge {
        HudContextBadge::Prose => VF_CONTEXT_PROSE_DOCUMENT,
        HudContextBadge::CodeIde => VF_CONTEXT_CODE_IDE,
        HudContextBadge::TerminalCli => VF_CONTEXT_TERMINAL_CLI,
        HudContextBadge::ChatMessaging => VF_CONTEXT_CHAT_MESSAGING,
        HudContextBadge::Email => VF_CONTEXT_EMAIL,
        HudContextBadge::SelectedTextCommand => VF_CONTEXT_SELECTED_TEXT_COMMAND,
    };
    out.width_pt = vm.width_pt;
    out.height_pt = vm.height_pt;
    out.corner_radius_pt = vm.corner_radius_pt;
    out.ghost_visual_lines = vm.ghost_visual_lines as u16;
    out.session_id = vm.session_id.map_or(0, |s| s.as_u64());
    out.elapsed_ms = vm.elapsed.as_u64();
    out.rms_dbfs = vm.rms_db.as_f32();
    out.bars = vm.bars;

    let _ = write_fixed_c_buf::<VF_HUD_LABEL_BUF_CAP>(&mut out.elapsed_label, &vm.elapsed_tabular);
    let _ = write_fixed_c_buf::<VF_HUD_LABEL_BUF_CAP>(&mut out.badge_label, &vm.badge_label);
    out.ghost_utf8_len =
        write_fixed_c_buf::<VF_HUD_GHOST_BUF_CAP>(&mut out.ghost_utf8, &vm.ghost_text);
    out
}

/// Pure display-backend classification testing Wayland `zwlr_layer_shell_v1`, GNOME Mutter guard, and X11.
pub fn classify_hud_backend(
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
    xdg_current_desktop: Option<&str>,
    layer_shell_supported: bool,
) -> LinuxHudBackend {
    #[cfg(target_os = "linux")]
    {
        let wl = wayland_display.and_then(|s| CString::new(s).ok());
        let x11 = x11_display.and_then(|s| CString::new(s).ok());
        let desk = xdg_current_desktop.and_then(|s| CString::new(s).ok());
        let tag = unsafe {
            vf_linux_classify_hud_backend(
                wl.as_ref().map_or(core::ptr::null(), |c| c.as_ptr()),
                x11.as_ref().map_or(core::ptr::null(), |c| c.as_ptr()),
                desk.as_ref().map_or(core::ptr::null(), |c| c.as_ptr()),
                layer_shell_supported,
            )
        };
        LinuxHudBackend::from_tag(tag)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (
            wayland_display,
            x11_display,
            xdg_current_desktop,
            layer_shell_supported,
        );
        LinuxHudBackend::HeadlessNone
    }
}

/// Pumps pending GLib, GTK, X11 SelectionRequest, and D-Bus StatusNotifierItem events.
pub fn desktop_pump_events() {
    #[cfg(target_os = "linux")]
    unsafe {
        vf_linux_desktop_pump_events();
    }
}

/// Atomically drains pending primary clicks (`Activate`) on the `StatusNotifierItem` system tray icon.
pub fn take_tray_toggle_requests() -> u32 {
    #[cfg(target_os = "linux")]
    {
        unsafe { vf_linux_desktop_take_tray_toggle_requests() }
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

/// Atomically drains pending secondary clicks (`SecondaryActivate`) on the `StatusNotifierItem` system tray icon.
pub fn take_tray_cancel_requests() -> u32 {
    #[cfg(target_os = "linux")]
    {
        unsafe { vf_linux_desktop_take_tray_cancel_requests() }
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

/// Safe RAII handle driving the Linux GTK/Wayland/X11 HUD and StatusNotifierItem system tray.
pub struct DesktopHudHandle {
    backend: LinuxHudBackend,
}

impl DesktopHudHandle {
    pub fn init() -> VoxResult<Self> {
        #[cfg(target_os = "linux")]
        {
            let mut tag = VF_LINUX_HUD_NONE;
            let rc = unsafe { vf_linux_desktop_init(&mut tag) };
            if rc != VF_OK {
                return Err(VoxError::ContextUnavailable {
                    detail: format!("failed initializing Linux desktop HUD bridge (code {rc})"),
                });
            }
            Ok(Self {
                backend: LinuxHudBackend::from_tag(tag),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(Self {
                backend: LinuxHudBackend::HeadlessNone,
            })
        }
    }

    pub const fn backend(&self) -> LinuxHudBackend {
        self.backend
    }

    pub fn apply_snapshot(&self, vm: &HudViewModel, state: &VoxSessionState) -> VoxResult<()> {
        #[cfg(target_os = "linux")]
        {
            let ffi_snap = hud_view_model_to_ffi(vm, state);
            let rc = unsafe { vf_linux_desktop_apply_hud(&ffi_snap) };
            if rc != VF_OK {
                return Err(VoxError::ContextUnavailable {
                    detail: format!("failed updating Linux HUD snapshot (code {rc})"),
                });
            }
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (vm, state);
            Ok(())
        }
    }

    pub fn pump_events(&self) {
        desktop_pump_events();
    }
}

impl Drop for DesktopHudHandle {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            vf_linux_desktop_shutdown();
        }
    }
}

/// Safe RAII handle owning the dedicated X11 root-window global hotkey and dynamic Escape grabber.
pub struct X11HotkeyHandle {
    initial_status: LinuxHotkeyStatus,
}

impl X11HotkeyHandle {
    pub fn init_from_config() -> Self {
        let (preferred, allow_fallback) = resolve_trigger_key_config();
        Self::init_explicit(&preferred, allow_fallback)
    }

    pub fn init_explicit(preferred_shortcut: &str, allow_fallback: bool) -> Self {
        #[cfg(target_os = "linux")]
        {
            let c_pref = CString::new(preferred_shortcut)
                .unwrap_or_else(|_| CString::new("f5").expect("static cstr"));
            let mut raw = RawLinuxHotkeyStatus::default();
            let _ = unsafe { vf_linux_x11_hotkey_init(c_pref.as_ptr(), allow_fallback, &mut raw) };
            Self {
                initial_status: raw_hotkey_status_to_rust(&raw),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = allow_fallback;
            Self {
                initial_status: LinuxHotkeyStatus {
                    requested_shortcut: preferred_shortcut.to_owned(),
                    active_shortcut: "none".to_owned(),
                    error_detail: "X11 hotkeys only supported on Linux".to_owned(),
                    ..LinuxHotkeyStatus::default()
                },
            }
        }
    }

    pub fn status(&self) -> LinuxHotkeyStatus {
        #[cfg(target_os = "linux")]
        {
            let mut raw = RawLinuxHotkeyStatus::default();
            unsafe { vf_linux_x11_hotkey_get_status(&mut raw) };
            let live = raw_hotkey_status_to_rust(&raw);
            if live.requested_shortcut.is_empty() {
                self.initial_status.clone()
            } else {
                live
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.initial_status.clone()
        }
    }

    pub fn set_escape_grab(&self, active: bool) {
        #[cfg(target_os = "linux")]
        unsafe {
            let _ = vf_linux_x11_set_escape_grab(active);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = active;
        }
    }

    pub fn poll_event(&self) -> Option<LinuxHotkeyEvent> {
        #[cfg(target_os = "linux")]
        {
            let mut raw = RawLinuxHotkeyEvent::default();
            let has_ev = unsafe { vf_linux_x11_poll_hotkey_event(&mut raw) };
            if !has_ev {
                return None;
            }
            let kind = match raw.kind {
                VF_LINUX_HOTKEY_EVENT_TRIGGER_DOWN => HotkeyEventKind::TriggerDown,
                VF_LINUX_HOTKEY_EVENT_TRIGGER_UP => HotkeyEventKind::TriggerUp,
                VF_LINUX_HOTKEY_EVENT_ESCAPE => HotkeyEventKind::Escape,
                _ => return None,
            };
            Some(LinuxHotkeyEvent {
                kind,
                x11_time_ms: raw.x11_time_ms,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }
}

impl Drop for X11HotkeyHandle {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            vf_linux_x11_hotkey_shutdown();
        }
    }
}

/// Queries X11 `_NET_ACTIVE_WINDOW` (`WM_CLASS` and `_NET_WM_NAME`) safely with non-fatal error protection.
pub fn x11_query_active_window() -> X11WindowContext {
    #[cfg(target_os = "linux")]
    {
        let mut raw = RawLinuxX11WindowContext::default();
        let rc = unsafe { vf_linux_x11_query_active_window(&mut raw) };
        if rc != VF_OK || !raw.found {
            return X11WindowContext::default();
        }
        X11WindowContext {
            found: true,
            window_xid: raw.window_xid,
            wm_instance: read_fixed_c_buf(&raw.wm_instance),
            wm_class: read_fixed_c_buf(&raw.wm_class),
            window_title: read_fixed_c_buf(&raw.window_title),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        X11WindowContext::default()
    }
}

fn is_extra_linux_terminal(token_low: &str) -> bool {
    const EXTRA_TERMINALS: &[&str] = &[
        "xfce4-terminal",
        "mate-terminal",
        "lxterminal",
        "qterminal",
        "sakura",
        "guake",
        "yakuake",
        "tilda",
        "terminology",
        "kitty",
        "alacritty",
        "wezterm",
        "gnome-terminal",
        "konsole",
        "xterm",
        "foot",
        "tilix",
        "urxvt",
        "terminator",
        "ghostty",
    ];
    token_low == "st"
        || token_low == "st-256color"
        || EXTRA_TERMINALS.iter().any(|needle| token_low.contains(needle))
}

fn is_linux_vscode_class(inst_low: &str, cls_low: &str, title_low: &str) -> bool {
    matches!(
        inst_low,
        "code" | "code-oss" | "code-insiders" | "codium" | "vscodium"
    ) || matches!(
        cls_low,
        "code" | "code-oss" | "code-insiders" | "codium" | "vscodium"
    ) || title_low.contains("visual studio code")
}

fn is_linux_browser_class(combined_low: &str) -> bool {
    const BROWSERS: &[&str] = &[
        "firefox",
        "navigator",
        "chromium",
        "google-chrome",
        "brave-browser",
        "microsoft-edge",
        "vivaldi",
        "zen-alpha",
        "epiphany",
    ];
    BROWSERS.iter().any(|b| combined_low.contains(b))
}

/// Converts an [`X11WindowContext`] snapshot into an [`IpcContextPayload`] for domain classification.
pub fn x11_window_to_ipc_context(win: &X11WindowContext, supports_preedit: bool) -> IpcContextPayload {
    if !win.found {
        return IpcContextPayload {
            supports_preedit,
            ..IpcContextPayload::default()
        };
    }

    let inst_low = win.wm_instance.trim().to_ascii_lowercase();
    let cls_low = win.wm_class.trim().to_ascii_lowercase();
    let title_low = win.window_title.trim().to_ascii_lowercase();
    let combined_low = format!("{inst_low} {cls_low}");

    let app_name = if !win.wm_class.trim().is_empty() {
        win.wm_class.trim().to_owned()
    } else {
        win.wm_instance.trim().to_owned()
    };

    let mut app_id = if is_linux_vscode_class(&inst_low, &cls_low, &title_low) {
        "com.microsoft.VSCode".to_owned()
    } else if win.wm_instance.trim().is_empty() {
        app_name.clone()
    } else if win.wm_class.trim().is_empty() || inst_low == cls_low {
        win.wm_instance.trim().to_owned()
    } else {
        format!("{} {}", win.wm_instance.trim(), win.wm_class.trim())
    };

    let is_terminal = is_extra_linux_terminal(&inst_low) || is_extra_linux_terminal(&cls_low);
    let mut is_email = false;

    if is_linux_browser_class(&combined_low) {
        if title_low.contains("gmail")
            || title_low.contains("outlook")
            || title_low.contains("proton mail")
            || title_low.contains("fastmail")
        {
            is_email = true;
        } else if title_low.contains("discord") {
            app_id.push_str(" https://discord.com");
        } else if title_low.contains("slack") {
            app_id.push_str(" https://app.slack.com");
        } else if title_low.contains("telegram") {
            app_id.push_str(" https://web.telegram.org");
        } else if title_low.contains("whatsapp") {
            app_id.push_str(" https://web.whatsapp.com");
        } else if title_low.contains("notion") {
            app_id.push_str(" https://notion.so");
        }
    }

    let is_password = inst_low.contains("polkit")
        || cls_low.contains("polkit")
        || inst_low.contains("pinentry")
        || cls_low.contains("pinentry")
        || inst_low.contains("gcr-prompter");

    IpcContextPayload {
        app_name,
        app_id,
        window_title: win.window_title.clone(),
        is_password,
        is_terminal,
        is_email,
        supports_preedit,
        ..IpcContextPayload::default()
    }
}

/// Returns `true` when X11 is reachable and advertises the `XTest` extension.
pub fn x11_has_xtest() -> bool {
    #[cfg(target_os = "linux")]
    {
        unsafe { vf_linux_x11_has_xtest() }
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Reads UTF-8 text from GTK3 `GDK_SELECTION_CLIPBOARD` without spawning external CLI tools.
pub fn gtk_clipboard_get_text() -> VoxResult<Option<String>> {
    #[cfg(target_os = "linux")]
    {
        let mut ptr: *mut c_char = core::ptr::null_mut();
        let mut len: usize = 0;
        let mut has_text = false;
        let rc = unsafe { vf_linux_clipboard_get_utf8(&mut ptr, &mut len, &mut has_text) };
        if rc != VF_OK {
            return Err(VoxError::ContextUnavailable {
                detail: format!("GTK clipboard read unavailable (status {rc})"),
            });
        }
        if !has_text || ptr.is_null() {
            return Ok(None);
        }
        let text = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        unsafe { vf_linux_clipboard_free_utf8(ptr) };
        Ok(Some(text))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(VoxError::ContextUnavailable {
            detail: "GTK clipboard only supported on Linux".to_owned(),
        })
    }
}

/// Writes UTF-8 text (or clears when `text` is `None`) onto GTK3 `GDK_SELECTION_CLIPBOARD`.
pub fn gtk_clipboard_set_text(text: Option<&str>) -> VoxResult<()> {
    #[cfg(target_os = "linux")]
    {
        let rc = match text {
            Some(s) => unsafe { vf_linux_clipboard_set_utf8(s.as_ptr().cast::<c_char>(), s.len()) },
            None => unsafe { vf_linux_clipboard_set_utf8(core::ptr::null(), 0) },
        };
        if rc == VF_OK {
            Ok(())
        } else {
            Err(VoxError::ContextUnavailable {
                detail: format!("GTK clipboard write failed (status {rc})"),
            })
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = text;
        Err(VoxError::ContextUnavailable {
            detail: "GTK clipboard only supported on Linux".to_owned(),
        })
    }
}

/// Sends `Ctrl+V` or `Ctrl+Shift+V` over native X11 `XTest` extension after clearing held non-Ctrl modifiers.
pub fn x11_send_paste_shortcut(terminal_shift: bool) -> VoxResult<()> {
    #[cfg(target_os = "linux")]
    {
        let rc = unsafe { vf_linux_x11_send_paste_shortcut(terminal_shift) };
        if rc == VF_OK {
            Ok(())
        } else {
            Err(VoxError::InjectionRejected {
                detail: format!("X11 XTest paste synthesis failed with status {rc}"),
            })
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = terminal_shift;
        Err(VoxError::ContextUnavailable {
            detail: "X11 XTest only supported on Linux".to_owned(),
        })
    }
}

/// Executes the live X11/Xvfb HUD geometry, attribute, and `NoFocusSteal` verification suite.
pub fn run_hud_self_test() -> VoxResult<VfLinuxHudSelfTestReport> {
    #[cfg(target_os = "linux")]
    {
        let mut report = VfLinuxHudSelfTestReport::default();
        let rc = unsafe { vf_linux_hud_self_test(&mut report) };
        if rc == VF_OK {
            Ok(report)
        } else {
            Err(VoxError::ContextUnavailable {
                detail: format!("HUD self-test failed (status={rc}, report={report:?})"),
            })
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(VoxError::ContextUnavailable {
            detail: "Linux HUD self-test requires Linux X11/Xvfb".to_owned(),
        })
    }
}
