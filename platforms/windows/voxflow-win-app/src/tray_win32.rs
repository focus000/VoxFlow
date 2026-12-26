use voxflow_core::HudSignalKind;

use crate::hud_win32::CapsuleCanvas;
use crate::tokens_win32::{PremulArgb32, Win32Tokens};

pub const TRAY_CMD_TOGGLE_HANDS_FREE: u32 = 1001;
pub const TRAY_CMD_SHOW_SUMMARY: u32 = 1002;
pub const TRAY_CMD_QUIT: u32 = 1003;

/// Live Windows 10/11 theme and accessibility preferences read from Registry and `SystemParametersInfoW`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Win32ThemePreferences {
    pub is_light_theme: bool,
    pub is_system_light_taskbar: bool,
    pub reduced_transparency: bool,
    pub reduced_motion: bool,
    pub text_scale: f32,
}

impl Default for Win32ThemePreferences {
    fn default() -> Self {
        Self {
            is_light_theme: false,
            is_system_light_taskbar: false,
            reduced_transparency: false,
            reduced_motion: false,
            text_scale: 1.0,
        }
    }
}

/// Renders a crisp 32x32 premultiplied ARGB tray icon (`0xAARRGGBB`) adapting to Windows taskbar
/// light/dark appearance and active [`HudSignalKind`].
pub fn render_tray_icon_32x32(
    signal: HudSignalKind,
    is_system_light_taskbar: bool,
    tokens: &Win32Tokens,
) -> Vec<u32> {
    let mut canvas = CapsuleCanvas::new(32, 32);
    let palette = tokens.resolve_palette(is_system_light_taskbar, false);

    let fg = if is_system_light_taskbar {
        PremulArgb32::from_unit_rgba(0.10, 0.11, 0.13, 0.96)
    } else {
        PremulArgb32::from_unit_rgba(0.96, 0.96, 0.95, 0.96)
    };

    let heights = [10.0_f32, 18.0, 24.0, 16.0, 10.0];
    let bar_w = 3.2_f32;
    let gap = 2.2_f32;
    let start_x = 3.8_f32;
    for (i, &bh) in heights.iter().enumerate() {
        let bx = start_x + (i as f32) * (bar_w + gap);
        let by = 16.0 - 0.5 * bh;
        canvas.fill_rounded_rect_sdf(bx, by, bar_w, bh, 1.6, fg, None);
    }

    let badge_color = match signal {
        HudSignalKind::Hidden => None,
        HudSignalKind::RecordingVermilion => Some(palette.signal_rec),
        HudSignalKind::LatchedAmber | HudSignalKind::AlertAmber => Some(palette.signal_locked),
        HudSignalKind::PolishingCerulean => Some(palette.signal_polish),
        HudSignalKind::ReadyJade => Some(palette.signal_ok),
    };
    if let Some(dot) = badge_color {
        canvas.fill_circle_sdf(26.0, 25.5, 4.5, dot);
    }

    canvas.pixels
}

/// Minimalist 3-item system tray command selected by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleHandsFree,
    ShowSummaryToast,
    Quit,
}

impl TrayAction {
    pub const fn from_menu_id(cmd_id: u32) -> Option<Self> {
        match cmd_id {
            TRAY_CMD_TOGGLE_HANDS_FREE => Some(Self::ToggleHandsFree),
            TRAY_CMD_SHOW_SUMMARY => Some(Self::ShowSummaryToast),
            TRAY_CMD_QUIT => Some(Self::Quit),
            _ => None,
        }
    }
}

#[cfg(windows)]
pub mod win32_tray {
    use super::*;
    use crate::win32_abi::*;
    use core::ffi::c_void;
    use core::mem::{size_of, zeroed};
    use std::fs;
    use std::path::Path;

    pub const WM_TRAY_CALLBACK: UINT = WM_APP + 0x55;
    const TRAY_ICON_UID: UINT = 1;

    /// Queries Windows 10/11 registry (`Personalize` & `Accessibility`) and `SPI_GETCLIENTAREAANIMATION`.
    pub fn query_windows_theme_preferences() -> Win32ThemePreferences {
        let personalize = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
        let apps_light = read_hkcu_dword(personalize, "AppsUseLightTheme").unwrap_or(0) != 0;
        let sys_light = read_hkcu_dword(personalize, "SystemUsesLightTheme").unwrap_or(0) != 0;
        let transparency_on =
            read_hkcu_dword(personalize, "EnableTransparency").unwrap_or(1) != 0;

        let text_scale_pct =
            read_hkcu_dword(r"Software\Microsoft\Accessibility", "TextScaleFactor").unwrap_or(100);
        let text_scale = ((text_scale_pct as f32) / 100.0).clamp(1.0, 1.75);

        let mut anim_enabled: BOOL = TRUE;
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut anim_enabled as *mut BOOL).cast::<c_void>(),
                0,
            );
        }

        Win32ThemePreferences {
            is_light_theme: apps_light,
            is_system_light_taskbar: sys_light,
            reduced_transparency: !transparency_on,
            reduced_motion: anim_enabled == FALSE,
            text_scale,
        }
    }

    fn read_hkcu_dword(subkey: &str, value_name: &str) -> Option<u32> {
        unsafe {
            let sub_wide = to_wide_nul(subkey);
            let mut hkey: HKEY = core::ptr::null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, sub_wide.as_ptr(), 0, KEY_READ, &mut hkey)
                != ERROR_SUCCESS
            {
                return None;
            }
            let val_wide = to_wide_nul(value_name);
            let mut reg_type: DWORD = 0;
            let mut data: DWORD = 0;
            let mut cb_data: DWORD = size_of::<DWORD>() as DWORD;
            let st = RegQueryValueExW(
                hkey,
                val_wide.as_ptr(),
                core::ptr::null_mut(),
                &mut reg_type,
                (&mut data as *mut DWORD).cast::<u8>(),
                &mut cb_data,
            );
            let _ = RegCloseKey(hkey);
            if st == ERROR_SUCCESS && reg_type == REG_DWORD {
                Some(data)
            } else {
                None
            }
        }
    }

    pub struct Win32TrayController {
        owner_hwnd: HWND,
        current_icon: HICON,
        last_signal: HudSignalKind,
        last_light_taskbar: bool,
        tokens: Win32Tokens,
    }

    impl Win32TrayController {
        pub fn create(
            owner_hwnd: HWND,
            tokens: Win32Tokens,
            theme: Win32ThemePreferences,
        ) -> Result<Self, String> {
            let hicon = create_argb_hicon_32(
                HudSignalKind::Hidden,
                theme.is_system_light_taskbar,
                &tokens,
            )?;

            let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
            nid.cb_size = size_of::<NOTIFYICONDATAW>() as DWORD;
            nid.h_wnd = owner_hwnd;
            nid.u_id = TRAY_ICON_UID;
            nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            nid.u_callback_message = WM_TRAY_CALLBACK;
            nid.h_icon = hicon;
            copy_wide_truncated(&mut nid.sz_tip, "VoxFlow Voice Input (Hold Right Alt to speak)");

            let added = unsafe { Shell_NotifyIconW(NIM_ADD, &mut nid) };
            if added == FALSE {
                unsafe {
                    let _ = DestroyIcon(hicon);
                }
                return Err("Shell_NotifyIconW(NIM_ADD) failed".to_owned());
            }

            nid.u_timeout_or_version = NOTIFYICON_VERSION_4;
            unsafe {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &mut nid);
            }

            Ok(Self {
                owner_hwnd,
                current_icon: hicon,
                last_signal: HudSignalKind::Hidden,
                last_light_taskbar: theme.is_system_light_taskbar,
                tokens,
            })
        }

        pub fn update_state(&mut self, signal: HudSignalKind, theme: Win32ThemePreferences) {
            if signal == self.last_signal && theme.is_system_light_taskbar == self.last_light_taskbar
            {
                return;
            }
            if let Ok(new_icon) =
                create_argb_hicon_32(signal, theme.is_system_light_taskbar, &self.tokens)
            {
                let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
                nid.cb_size = size_of::<NOTIFYICONDATAW>() as DWORD;
                nid.h_wnd = self.owner_hwnd;
                nid.u_id = TRAY_ICON_UID;
                nid.u_flags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
                nid.h_icon = new_icon;
                let tip = match signal {
                    HudSignalKind::RecordingVermilion => "VoxFlow: Listening",
                    HudSignalKind::LatchedAmber => "VoxFlow: Hands-Free Active",
                    HudSignalKind::PolishingCerulean => "VoxFlow: Refining Speech",
                    _ => "VoxFlow Voice Input (Hold Right Alt to speak)",
                };
                copy_wide_truncated(&mut nid.sz_tip, tip);
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &mut nid);
                    if !self.current_icon.is_null() {
                        let _ = DestroyIcon(self.current_icon);
                    }
                }
                self.current_icon = new_icon;
                self.last_signal = signal;
                self.last_light_taskbar = theme.is_system_light_taskbar;
            }
        }

        pub fn show_balloon_notice(&self, title: &str, body: &str) {
            let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
            nid.cb_size = size_of::<NOTIFYICONDATAW>() as DWORD;
            nid.h_wnd = self.owner_hwnd;
            nid.u_id = TRAY_ICON_UID;
            nid.u_flags = NIF_INFO | NIF_SHOWTIP;
            nid.dw_info_flags = NIIF_INFO | NIIF_NOSOUND;
            copy_wide_truncated(&mut nid.sz_info_title, title);
            copy_wide_truncated(&mut nid.sz_info, body);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &mut nid);
            }
        }

        /// Shows a one-time zero-config welcome card/toast on first launch, recording an idempotent
        /// marker file inside `%LOCALAPPDATA%\VoxFlow`.
        pub fn maybe_show_first_launch_welcome(&self, data_dir: &Path) {
            let marker = data_dir.join("first_run_done.flag");
            if marker.exists() {
                return;
            }
            let _ = fs::create_dir_all(data_dir);
            let _ = fs::write(&marker, b"1\n");
            self.show_balloon_notice(
                "VoxFlow Voice Input Ready",
                "Hold Right Alt (or tap to latch, double-tap for hands-free) in any app to dictate locally.",
            );
        }

        /// Displays the minimalist 3-item native Win32 context menu at the cursor.
        pub fn show_context_menu(
            &self,
            hands_free_active: bool,
            recent_count: usize,
            lexicon_count: usize,
        ) -> Option<TrayAction> {
            unsafe {
                let hmenu = CreatePopupMenu();
                if hmenu.is_null() {
                    return None;
                }

                let hf_flags = MF_STRING | if hands_free_active { MF_CHECKED } else { 0 };
                let hf_label = to_wide_nul("Toggle Hands-Free Dictation (Double-Tap Right Alt)");
                let summary_label = to_wide_nul(&format!(
                    "Recent Transcripts ({recent_count}) & Learned Words ({lexicon_count})"
                ));
                let quit_label = to_wide_nul("Quit VoxFlow");

                let _ = AppendMenuW(
                    hmenu,
                    hf_flags,
                    TRAY_CMD_TOGGLE_HANDS_FREE as usize,
                    hf_label.as_ptr(),
                );
                let _ = AppendMenuW(
                    hmenu,
                    MF_STRING,
                    TRAY_CMD_SHOW_SUMMARY as usize,
                    summary_label.as_ptr(),
                );
                let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, core::ptr::null());
                let _ = AppendMenuW(hmenu, MF_STRING, TRAY_CMD_QUIT as usize, quit_label.as_ptr());

                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let _ = SetForegroundWindow(self.owner_hwnd);
                let cmd = TrackPopupMenuEx(
                    hmenu,
                    TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                    pt.x,
                    pt.y,
                    self.owner_hwnd,
                    core::ptr::null_mut(),
                );
                let _ = DestroyMenu(hmenu);
                TrayAction::from_menu_id(cmd as u32)
            }
        }
    }

    impl Drop for Win32TrayController {
        fn drop(&mut self) {
            unsafe {
                let mut nid: NOTIFYICONDATAW = zeroed();
                nid.cb_size = size_of::<NOTIFYICONDATAW>() as DWORD;
                nid.h_wnd = self.owner_hwnd;
                nid.u_id = TRAY_ICON_UID;
                let _ = Shell_NotifyIconW(NIM_DELETE, &mut nid);
                if !self.current_icon.is_null() {
                    let _ = DestroyIcon(self.current_icon);
                }
            }
        }
    }

    fn copy_wide_truncated(dst: &mut [u16], text: &str) {
        dst.fill(0);
        if dst.is_empty() {
            return;
        }
        let max_copy = dst.len() - 1;
        for (idx, unit) in text.encode_utf16().take(max_copy).enumerate() {
            dst[idx] = unit;
        }
    }

    fn create_argb_hicon_32(
        signal: HudSignalKind,
        is_system_light_taskbar: bool,
        tokens: &Win32Tokens,
    ) -> Result<HICON, String> {
        let pixels = render_tray_icon_32x32(signal, is_system_light_taskbar, tokens);
        unsafe {
            let screen_dc = GetDC(core::ptr::null_mut());
            let mut bmi: BITMAPINFO = zeroed();
            bmi.bmi_header.bi_size = size_of::<BITMAPINFOHEADER>() as DWORD;
            bmi.bmi_header.bi_width = 32;
            bmi.bmi_header.bi_height = -32;
            bmi.bmi_header.bi_planes = 1;
            bmi.bmi_header.bi_bit_count = 32;
            bmi.bmi_header.bi_compression = BI_RGB;

            let mut bits_ptr: *mut c_void = core::ptr::null_mut();
            let color_bmp = CreateDIBSection(
                screen_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits_ptr,
                core::ptr::null_mut(),
                0,
            );
            if !screen_dc.is_null() {
                let _ = ReleaseDC(core::ptr::null_mut(), screen_dc);
            }
            if color_bmp.is_null() || bits_ptr.is_null() {
                return Err("CreateDIBSection failed for tray HICON".to_owned());
            }

            core::ptr::copy_nonoverlapping(pixels.as_ptr(), bits_ptr.cast::<u32>(), pixels.len());
            let empty_mask = [0_u8; 128];
            let mask_bmp = CreateBitmap(32, 32, 1, 1, empty_mask.as_ptr().cast::<c_void>());

            let icon_info = ICONINFO {
                f_icon: TRUE,
                x_hotspot: 0,
                y_hotspot: 0,
                hbm_mask: mask_bmp,
                hbm_color: color_bmp,
            };
            let hicon = CreateIconIndirect(&icon_info);
            if !mask_bmp.is_null() {
                let _ = DeleteObject(mask_bmp);
            }
            let _ = DeleteObject(color_bmp);

            if hicon.is_null() {
                Err("CreateIconIndirect returned NULL".to_owned())
            } else {
                Ok(hicon)
            }
        }
    }
}
