use core::ffi::c_char;

use serde::{Deserialize, Serialize};
use voxflow_core::{
    truncate_utf8_grapheme_safe, HudContextBadge, HudViewModel, TriggerMode, VoxError, VoxResult,
    VoxSessionState,
};
use voxflow_types::BeanPhaseTag;
use voxflow_ffi::{
    VfHudSnapshot, VF_CONTEXT_CHAT_MESSAGING, VF_CONTEXT_CODE_IDE, VF_CONTEXT_EMAIL,
    VF_CONTEXT_PROSE_DOCUMENT, VF_CONTEXT_SELECTED_TEXT_COMMAND, VF_CONTEXT_TERMINAL_CLI,
    VF_HUD_GHOST_BUF_CAP, VF_HUD_LABEL_BUF_CAP, VF_STATE_CAPTURING, VF_STATE_COMMITTED_WATCH,
    VF_STATE_IDLE, VF_STATE_INJECTING, VF_STATE_NOTICE, VF_STATE_POLISHING,
    VF_TRIGGER_HANDS_FREE_LOCKED, VF_TRIGGER_PUSH_TO_TALK, VF_TRIGGER_TOGGLE_TO_TALK,
};
#[cfg(target_os = "linux")]
use voxflow_ffi::VF_OK;

pub const VF_LINUX_HUD_NONE: u32 = 0;
pub const VF_LINUX_HUD_WAYLAND_LAYER_SHELL: u32 = 1;
pub const VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND: u32 = 2;
pub const VF_LINUX_HUD_X11_OVERRIDE_REDIRECT: u32 = 3;

pub const VF_LINUX_TRAY_ACTION_NONE: u32 = 0;
pub const VF_LINUX_TRAY_ACTION_PAIR_BEAN: u32 = 1;
pub const VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC: u32 = 2;
pub const VF_LINUX_TRAY_ACTION_UNPAIR_BEAN: u32 = 3;
pub const VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION: u32 = 4;

/// User action clicked inside the `StatusNotifierItem` GTK system-tray popup menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxTrayAction {
    PairBean,
    ToggleBeanHotMic,
    UnpairBean,
    ToggleDictation,
}

impl LinuxTrayAction {
    pub const fn from_tag(tag: u32) -> Option<Self> {
        match tag {
            VF_LINUX_TRAY_ACTION_PAIR_BEAN => Some(Self::PairBean),
            VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC => Some(Self::ToggleBeanHotMic),
            VF_LINUX_TRAY_ACTION_UNPAIR_BEAN => Some(Self::UnpairBean),
            VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION => Some(Self::ToggleDictation),
            _ => None,
        }
    }
}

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
    fn vf_linux_desktop_set_bean_tray_state(
        bean_phase_tag: u32,
        hot_mic_standby: bool,
        bean_battery_pct: i32,
        bean_status_utf8: *const c_char,
    );
    fn vf_linux_desktop_poll_tray_action() -> u32;
    fn vf_linux_desktop_shutdown();
    fn vf_linux_x11_send_paste_shortcut(terminal_shift: bool) -> i32;
    fn vf_linux_hud_self_test(out_report: *mut VfLinuxHudSelfTestReport) -> i32;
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
        use std::ffi::CString;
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
        let has_wayland = wayland_display.is_some_and(|s| !s.is_empty());
        let has_x11 = x11_display.is_some_and(|s| !s.is_empty());
        let _is_gnome = xdg_current_desktop
            .is_some_and(|s| s.to_ascii_lowercase().contains("gnome"));
        if has_wayland {
            if layer_shell_supported {
                LinuxHudBackend::WaylandLayerShell
            } else {
                LinuxHudBackend::SuppressedMutterWayland
            }
        } else if has_x11 {
            LinuxHudBackend::X11OverrideRedirect
        } else {
            LinuxHudBackend::HeadlessNone
        }
    }
}

const fn bean_phase_to_ffi_tag(phase: BeanPhaseTag) -> u32 {
    match phase {
        BeanPhaseTag::Unpaired => 0,
        BeanPhaseTag::Scanning => 1,
        BeanPhaseTag::Connecting => 2,
        BeanPhaseTag::Handshaking => 3,
        BeanPhaseTag::AwaitingCaseButton => 4,
        BeanPhaseTag::AuthLocked => 5,
        BeanPhaseTag::ReadyIdle => 6,
        BeanPhaseTag::StartingStream => 7,
        BeanPhaseTag::StreamingLive => 8,
        BeanPhaseTag::DrainingTail => 9,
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
        #[cfg(target_os = "linux")]
        unsafe {
            vf_linux_desktop_pump_events();
        }
    }

    pub fn set_bean_tray_state(
        &self,
        phase: BeanPhaseTag,
        hot_mic_standby: bool,
        bean_battery_pct: Option<u8>,
        status_text: &str,
    ) {
        let phase_tag = bean_phase_to_ffi_tag(phase);
        #[cfg(target_os = "linux")]
        {
            let status_c = std::ffi::CString::new(status_text).ok();
            let status_ptr = status_c.as_ref().map_or(core::ptr::null(), |c| c.as_ptr());
            let pct = bean_battery_pct.map_or(-1_i32, i32::from);
            unsafe {
                vf_linux_desktop_set_bean_tray_state(phase_tag, hot_mic_standby, pct, status_ptr);
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (phase_tag, hot_mic_standby, bean_battery_pct, status_text);
        }
    }

    pub fn poll_tray_action(&self) -> Option<LinuxTrayAction> {
        #[cfg(target_os = "linux")]
        {
            let tag = unsafe { vf_linux_desktop_poll_tray_action() };
            LinuxTrayAction::from_tag(tag)
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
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

/// Sends `Ctrl+V` or `Ctrl+Shift+V` over native X11 `XTest` extension.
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
