use voxflow_core::{HudCapsuleGeometry, HudSignalKind, HudViewModel};

use crate::tokens_win32::{dip_to_px, PremulArgb32, ResolvedHudPalette, Win32Tokens};

/// Portable 32-bit premultiplied BGRA (`0xAARRGGBB`) frame buffer rendered identically in unit
/// tests and Win32 `UpdateLayeredWindow` (`AC_SRC_ALPHA`).
#[derive(Debug, Clone)]
pub struct CapsuleCanvas {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u32>,
}

impl CapsuleCanvas {
    pub fn new(width: i32, height: i32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        Self {
            width: w,
            height: h,
            pixels: vec![0_u32; (w as usize) * (h as usize)],
        }
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    pub fn pixel_at(&self, x: i32, y: i32) -> PremulArgb32 {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return PremulArgb32::TRANSPARENT;
        }
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        PremulArgb32(self.pixels[idx])
    }

    pub fn blend_pixel(&mut self, x: i32, y: i32, src: PremulArgb32) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height || src.a() == 0 {
            return;
        }
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        let dst = PremulArgb32(self.pixels[idx]);
        self.pixels[idx] = src.blend_over(dst).0;
    }

    /// Anti-aliased signed-distance-field rounded squircle fill + 1px inner specular/hairline stroke.
    pub fn fill_rounded_rect_sdf(
        &mut self,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        radius: f32,
        fill: PremulArgb32,
        border_opt: Option<(PremulArgb32, PremulArgb32)>,
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = radius.clamp(0.0, 0.5 * w.min(h));
        let cx = x0 + 0.5 * w;
        let cy = y0 + 0.5 * h;
        let half_w = 0.5 * w - r;
        let half_h = 0.5 * h - r;

        let min_x = (x0.floor() as i32 - 1).max(0);
        let max_x = ((x0 + w).ceil() as i32 + 1).min(self.width - 1);
        let min_y = (y0.floor() as i32 - 1).max(0);
        let max_y = ((y0 + h).ceil() as i32 + 1).min(self.height - 1);

        for py in min_y..=max_y {
            let fy = (py as f32) + 0.5;
            let qy = (fy - cy).abs() - half_h;
            for px in min_x..=max_x {
                let fx = (px as f32) + 0.5;
                let qx = (fx - cx).abs() - half_w;
                let out_dist = qx.max(0.0).hypot(qy.max(0.0));
                let in_dist = qx.max(qy).min(0.0);
                let sdf = out_dist + in_dist - r;

                let fill_cov = (0.5 - sdf).clamp(0.0, 1.0);
                if fill_cov > 0.0 {
                    self.blend_pixel(px, py, fill.scale_coverage(fill_cov));
                }

                if let Some((specular_top, hairline)) = border_opt {
                    let ring_cov = (1.0 - (sdf + 0.5).abs()).clamp(0.0, 1.0) * fill_cov;
                    if ring_cov > 0.0 {
                        let top_mix = ((cy - fy) / (0.5 * h).max(1.0)).clamp(0.0, 1.0);
                        let stroke = if top_mix > 0.35 {
                            specular_top
                        } else {
                            hairline
                        };
                        self.blend_pixel(px, py, stroke.scale_coverage(ring_cov));
                    }
                }
            }
        }
    }

    pub fn fill_circle_sdf(&mut self, cx: f32, cy: f32, radius: f32, color: PremulArgb32) {
        let min_x = ((cx - radius - 1.0).floor() as i32).max(0);
        let max_x = ((cx + radius + 1.0).ceil() as i32).min(self.width - 1);
        let min_y = ((cy - radius - 1.0).floor() as i32).max(0);
        let max_y = ((cy + radius + 1.0).ceil() as i32).min(self.height - 1);

        for py in min_y..=max_y {
            let dy = (py as f32 + 0.5) - cy;
            for px in min_x..=max_x {
                let dx = (px as f32 + 0.5) - cx;
                let sdf = dx.hypot(dy) - radius;
                let cov = (0.5 - sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color.scale_coverage(cov));
                }
            }
        }
    }

    /// Draws fixed-advance 5x7 bitmap ASCII characters (`tabular-nums` guaranteed: every digit and
    /// character occupies an identical `6 * scale` horizontal advance, `break-ui` #3).
    pub fn draw_tabular_ascii(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        scale: i32,
        color: PremulArgb32,
        top_fade_origin_y: Option<(i32, i32)>,
    ) {
        let s = scale.max(1);
        let mut cursor_x = x;
        for ch in text.chars() {
            let rows = glyph_5x7(ch);
            for (row_idx, &row_bits) in rows.iter().enumerate() {
                for col_idx in 0..5 {
                    if (row_bits & (1 << (4 - col_idx))) != 0 {
                        for dy in 0..s {
                            let py = y + (row_idx as i32) * s + dy;
                            let fade = if let Some((fade_top, fade_px)) = top_fade_origin_y {
                                ((py - fade_top) as f32 / (fade_px.max(1) as f32)).clamp(0.0, 1.0)
                            } else {
                                1.0
                            };
                            let shaded = color.scale_coverage(fade);
                            for dx in 0..s {
                                self.blend_pixel(cursor_x + col_idx * s + dx, py, shaded);
                            }
                        }
                    }
                }
            }
            cursor_x += 6 * s;
        }
    }

    /// Draws the password/secure-field padlock glyph (`break-ui` #11).
    pub fn draw_padlock_icon(&mut self, x: f32, y: f32, size: f32, color: PremulArgb32) {
        let body_w = (size * 0.78).max(6.0);
        let body_h = (size * 0.54).max(5.0);
        let body_x = x + 0.5 * (size - body_w);
        let body_y = y + size - body_h;
        self.fill_rounded_rect_sdf(body_x, body_y, body_w, body_h, 2.0, color, None);

        let shackle_r = 0.24 * size;
        let cx = x + 0.5 * size;
        let cy = body_y;
        let stroke = (size * 0.12).max(1.3);
        let min_x = ((cx - shackle_r - stroke - 1.0).floor() as i32).max(0);
        let max_x = ((cx + shackle_r + stroke + 1.0).ceil() as i32).min(self.width - 1);
        let min_y = ((cy - shackle_r - stroke - 1.0).floor() as i32).max(0);
        let max_y = (cy.ceil() as i32).min(self.height - 1);

        for py in min_y..=max_y {
            let dy = (py as f32 + 0.5) - cy;
            for px in min_x..=max_x {
                let dx = (px as f32 + 0.5) - cx;
                let dist = dx.hypot(dy);
                let ring_sdf = (dist - shackle_r).abs() - 0.5 * stroke;
                let cov = (0.5 - ring_sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color.scale_coverage(cov));
                }
            }
        }
    }
}

/// Renders a complete [`HudViewModel`] into a [`CapsuleCanvas`] using `ui/tokens/win32-tokens.json`.
pub fn render_capsule_frame(
    vm: &HudViewModel,
    tokens: &Win32Tokens,
    dpi: u32,
    text_scale: f32,
    is_light_theme: bool,
    reduced_transparency: bool,
) -> CapsuleCanvas {
    let w_px = dip_to_px(vm.width_pt, dpi, text_scale);
    let h_px = dip_to_px(vm.height_pt, dpi, text_scale);
    let mut canvas = CapsuleCanvas::new(w_px, h_px);
    if !vm.visible {
        return canvas;
    }

    let scale_f = (dpi.clamp(72, 480) as f32 / 96.0) * text_scale.clamp(1.0, 1.75);
    let font_scale = (scale_f.round() as i32).clamp(1, 3);
    let palette = tokens.resolve_palette(is_light_theme, reduced_transparency);
    let corner_px = (tokens.geometry_dip.corner_radius as f32 * scale_f).min(0.5 * h_px as f32);

    canvas.fill_rounded_rect_sdf(
        0.5,
        0.5,
        (w_px as f32) - 1.0,
        (h_px as f32) - 1.0,
        corner_px,
        palette.surface_hud,
        Some((palette.border_specular, palette.border_hairline)),
    );

    let (sig_solid, sig_soft) = signal_colors(vm.signal, &palette);
    let top_band_h = (40.0 * scale_f).min(h_px as f32);
    let center_y = 0.5 * top_band_h;

    let dot_x = 16.0 * scale_f;
    if vm.signal != HudSignalKind::Hidden {
        canvas.fill_circle_sdf(dot_x, center_y, 7.0 * scale_f, sig_soft);
        canvas.fill_circle_sdf(dot_x, center_y, 4.0 * scale_f, sig_solid);
    }

    let mut left_cursor = 28.0 * scale_f;
    if vm.secure_lock {
        let lock_sz = 12.0 * scale_f;
        canvas.draw_padlock_icon(
            left_cursor,
            center_y - 0.5 * lock_sz,
            lock_sz,
            palette.signal_locked,
        );
        left_cursor += 15.0 * scale_f;
    }

    let badge_chars = vm.badge_label.chars().count().min(7);
    let badge_text_w = (badge_chars as i32) * 6 * font_scale;
    let badge_pad_x = (6.0 * scale_f).round() as i32;
    let badge_w = (badge_text_w + 2 * badge_pad_x) as f32;
    let badge_h = (18.0 * scale_f).max((7 * font_scale + 6) as f32);
    let badge_y = center_y - 0.5 * badge_h;
    canvas.fill_rounded_rect_sdf(
        left_cursor,
        badge_y,
        badge_w,
        badge_h,
        0.5 * badge_h,
        palette.surface_badge,
        None,
    );
    let badge_ascii: String = vm.badge_label.chars().take(7).collect();
    canvas.draw_tabular_ascii(
        (left_cursor as i32) + badge_pad_x,
        (center_y as i32) - (7 * font_scale) / 2,
        &badge_ascii,
        font_scale,
        palette.ink_secondary,
        None,
    );
    left_cursor += badge_w + 8.0 * scale_f;

    let timer_w = ((vm.elapsed_tabular.len() as i32) * 6 * font_scale) as f32;
    let timer_x = (w_px as f32) - (12.0 * scale_f) - timer_w;
    if timer_x > left_cursor + 24.0 * scale_f {
        canvas.draw_tabular_ascii(
            timer_x.round() as i32,
            (center_y as i32) - (7 * font_scale) / 2,
            &vm.elapsed_tabular,
            font_scale,
            palette.ink_secondary,
            None,
        );
    }

    let wave_avail = (timer_x - left_cursor - 8.0 * scale_f).max(27.0 * scale_f);
    let bar_count = vm.bars.len();
    let bar_w = (2.6 * scale_f).max(2.0);
    let bar_gap = ((wave_avail - (bar_count as f32) * bar_w) / (bar_count.max(1) as f32))
        .clamp(1.5 * scale_f, 4.5 * scale_f);
    let total_wave_w = (bar_count as f32) * bar_w + ((bar_count.saturating_sub(1)) as f32) * bar_gap;
    let wave_start_x = left_cursor + 0.5 * (wave_avail - total_wave_w).max(0.0);
    let max_bar_h = 20.0 * scale_f;
    let min_bar_h = 3.2 * scale_f;

    for (idx, &level) in vm.bars.iter().enumerate() {
        let clamped = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bh = min_bar_h + clamped * (max_bar_h - min_bar_h);
        let bx = wave_start_x + (idx as f32) * (bar_w + bar_gap);
        let by = center_y - 0.5 * bh;
        let bar_color = if vm.signal == HudSignalKind::PolishingCerulean {
            palette.signal_polish
        } else if clamped > 0.72 {
            sig_solid
        } else {
            palette.ink_primary
        };
        canvas.fill_rounded_rect_sdf(bx, by, bar_w, bh, 0.5 * bar_w, bar_color, None);
    }

    if vm.geometry == HudCapsuleGeometry::GhostStream380x88 && !vm.ghost_text.is_empty() {
        let text_top = (42.0 * scale_f).round() as i32;
        let fade_px = if vm.ghost_has_top_fade {
            Some((text_top, (18.0 * scale_f).round() as i32))
        } else {
            None
        };
        let line_step = (14.0 * tokens.direct_write_typography.line_height_multiplier * scale_f)
            .round()
            .max((9 * font_scale) as f32) as i32;
        let pad_x = (16.0 * scale_f).round() as i32;
        let max_cols = (((w_px - 2 * pad_x) / (6 * font_scale)).max(8)) as usize;

        for (line_idx, raw_line) in vm.ghost_text.lines().take(2).enumerate() {
            let line_ascii: String = raw_line
                .chars()
                .map(|c| if c.is_ascii() { c } else { '?' })
                .take(max_cols)
                .collect();
            canvas.draw_tabular_ascii(
                pad_x,
                text_top + (line_idx as i32) * line_step,
                &line_ascii,
                font_scale,
                palette.ink_primary,
                fade_px,
            );
        }
    }

    canvas
}

fn signal_colors(
    signal: HudSignalKind,
    palette: &ResolvedHudPalette,
) -> (PremulArgb32, PremulArgb32) {
    match signal {
        HudSignalKind::Hidden => (PremulArgb32::TRANSPARENT, PremulArgb32::TRANSPARENT),
        HudSignalKind::RecordingVermilion => (palette.signal_rec, palette.signal_rec_soft),
        HudSignalKind::LatchedAmber | HudSignalKind::AlertAmber => {
            (palette.signal_locked, palette.signal_locked_soft)
        }
        HudSignalKind::PolishingCerulean => (palette.signal_polish, palette.signal_polish_soft),
        HudSignalKind::ReadyJade => (palette.signal_ok, palette.signal_ok_soft),
    }
}

const fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '?' => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        ' ' => [0; 7],
        _ => [0x0E, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0E],
    }
}

#[cfg(windows)]
pub mod win32_window {
    use super::*;
    use crate::ipc_protocol::CaretScreenRect;
    use crate::tray_win32::Win32ThemePreferences;
    use crate::win32_abi::*;
    use core::ffi::c_void;
    use core::mem::{size_of, zeroed};

    const CAPSULE_WND_CLASS: &str = "VoxFlowNonActivatingCapsuleHud";

    /// Enables Per-Monitor DPI v2 before any Win32 window creation (`win32-tokens.json` contract).
    pub fn enable_per_monitor_dpi_v2() {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    pub struct Win32CapsuleWindow {
        hwnd: HWND,
        tokens: Win32Tokens,
        currently_visible: bool,
    }

    impl Win32CapsuleWindow {
        pub fn create(tokens: Win32Tokens) -> Result<Self, String> {
            enable_per_monitor_dpi_v2();
            let class_wide = to_wide_nul(CAPSULE_WND_CLASS);
            let hinst = unsafe { GetModuleHandleW(core::ptr::null()) };

            let wc = WNDCLASSEXW {
                cb_size: size_of::<WNDCLASSEXW>() as UINT,
                style: 0,
                lpfn_wnd_proc: Some(capsule_wnd_proc),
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
            unsafe {
                let _ = RegisterClassExW(&wc);
            }

            let title_wide = to_wide_nul("");
            // WS_EX_NOACTIVATE + WS_EX_TOOLWINDOW + WS_EX_LAYERED + WS_EX_TOPMOST enforces NoFocusSteal.
            let ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hwnd = unsafe {
                CreateWindowExW(
                    ex_style,
                    class_wide.as_ptr(),
                    title_wide.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    176,
                    40,
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    hinst,
                    core::ptr::null_mut(),
                )
            };
            if hwnd.is_null() {
                return Err("CreateWindowExW failed for VoxFlow capsule HUD".to_owned());
            }

            unsafe {
                let corner_pref: DWORD = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&corner_pref as *const DWORD).cast::<c_void>(),
                    size_of::<DWORD>() as DWORD,
                );
                let backdrop_type: DWORD = DWMSBT_TRANSIENTWINDOW;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    (&backdrop_type as *const DWORD).cast::<c_void>(),
                    size_of::<DWORD>() as DWORD,
                );
            }

            Ok(Self {
                hwnd,
                tokens,
                currently_visible: false,
            })
        }

        pub fn hwnd(&self) -> HWND {
            self.hwnd
        }

        pub fn present(
            &mut self,
            vm: &HudViewModel,
            theme: Win32ThemePreferences,
            caret_hint: Option<CaretScreenRect>,
        ) {
            if !vm.visible {
                if self.currently_visible {
                    unsafe {
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                    }
                    self.currently_visible = false;
                }
                return;
            }

            let dpi = unsafe {
                let d = GetDpiForWindow(self.hwnd);
                if d == 0 {
                    let sys = GetDpiForSystem();
                    if sys == 0 { 96 } else { sys }
                } else {
                    d
                }
            };

            let mut canvas = render_capsule_frame(
                vm,
                &self.tokens,
                dpi,
                theme.text_scale,
                theme.is_light_theme,
                theme.reduced_transparency,
            );

            let (dst_x, dst_y) = compute_hud_anchor(
                self.hwnd,
                canvas.width,
                canvas.height,
                dpi,
                self.tokens.window_contract.bottom_offset_dip,
                caret_hint,
            );

            unsafe {
                let screen_dc = GetDC(core::ptr::null_mut());
                let mem_dc = CreateCompatibleDC(screen_dc);
                if !mem_dc.is_null() {
                    let mut bmi: BITMAPINFO = zeroed();
                    bmi.bmi_header.bi_size = size_of::<BITMAPINFOHEADER>() as DWORD;
                    bmi.bmi_header.bi_width = canvas.width;
                    bmi.bmi_header.bi_height = -canvas.height;
                    bmi.bmi_header.bi_planes = 1;
                    bmi.bmi_header.bi_bit_count = 32;
                    bmi.bmi_header.bi_compression = BI_RGB;

                    let mut bits_ptr: *mut c_void = core::ptr::null_mut();
                    let dib = CreateDIBSection(
                        mem_dc,
                        &bmi,
                        DIB_RGB_COLORS,
                        &mut bits_ptr,
                        core::ptr::null_mut(),
                        0,
                    );
                    if !dib.is_null() && !bits_ptr.is_null() {
                        let old_bmp = SelectObject(mem_dc, dib);

                        if vm.geometry == HudCapsuleGeometry::GhostStream380x88
                            && !vm.ghost_text.is_empty()
                            && !vm.ghost_text.is_ascii()
                        {
                            overlay_unicode_ghost_text_gdi(
                                mem_dc,
                                &mut canvas,
                                &vm.ghost_text,
                                vm.ghost_has_top_fade,
                                dpi,
                                theme,
                            );
                        }

                        core::ptr::copy_nonoverlapping(
                            canvas.pixels.as_ptr(),
                            bits_ptr.cast::<u32>(),
                            canvas.pixels.len(),
                        );

                        let dst_pt = POINT { x: dst_x, y: dst_y };
                        let size = SIZE {
                            cx: canvas.width,
                            cy: canvas.height,
                        };
                        let src_pt = POINT { x: 0, y: 0 };
                        let blend = BLENDFUNCTION {
                            blend_op: AC_SRC_OVER,
                            blend_flags: 0,
                            source_constant_alpha: 255,
                            alpha_format: AC_SRC_ALPHA,
                        };
                        let _ = UpdateLayeredWindow(
                            self.hwnd,
                            screen_dc,
                            &dst_pt,
                            &size,
                            mem_dc,
                            &src_pt,
                            0,
                            &blend,
                            ULW_ALPHA,
                        );

                        let _ = SelectObject(mem_dc, old_bmp);
                        let _ = DeleteObject(dib);
                    }
                    let _ = DeleteDC(mem_dc);
                }
                if !screen_dc.is_null() {
                    let _ = ReleaseDC(core::ptr::null_mut(), screen_dc);
                }

                if !self.currently_visible {
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        dst_x,
                        dst_y,
                        canvas.width,
                        canvas.height,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    self.currently_visible = true;
                }
            }
        }
    }

    impl Drop for Win32CapsuleWindow {
        fn drop(&mut self) {
            if !self.hwnd.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    unsafe fn overlay_unicode_ghost_text_gdi(
        mem_dc: HDC,
        canvas: &mut CapsuleCanvas,
        ghost_text: &str,
        has_top_fade: bool,
        dpi: u32,
        theme: Win32ThemePreferences,
    ) {
        let scale_f = (dpi.clamp(72, 480) as f32 / 96.0) * theme.text_scale.clamp(1.0, 1.75);
        let text_top = (42.0 * scale_f).round() as i32;
        let pad_x = (16.0 * scale_f).round() as i32;
        let box_w = (canvas.width - 2 * pad_x).max(16);
        let box_h = (canvas.height - text_top - (6.0 * scale_f) as i32).max(12);

        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmi_header.bi_size = size_of::<BITMAPINFOHEADER>() as DWORD;
        bmi.bmi_header.bi_width = box_w;
        bmi.bmi_header.bi_height = -box_h;
        bmi.bmi_header.bi_planes = 1;
        bmi.bmi_header.bi_bit_count = 32;
        bmi.bmi_header.bi_compression = BI_RGB;

        let text_dc = CreateCompatibleDC(mem_dc);
        if text_dc.is_null() {
            return;
        }
        let mut mask_bits: *mut c_void = core::ptr::null_mut();
        let mask_dib = CreateDIBSection(
            text_dc,
            &bmi,
            DIB_RGB_COLORS,
            &mut mask_bits,
            core::ptr::null_mut(),
            0,
        );
        if !mask_dib.is_null() && !mask_bits.is_null() {
            let old_bmp = SelectObject(text_dc, mask_dib);
            let font_px = -((14.0 * scale_f).round() as i32).max(12);
            let face = to_wide_nul("Segoe UI");
            let font = CreateFontW(
                font_px,
                0,
                0,
                0,
                FW_NORMAL,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                0,
                0,
                CLEARTYPE_QUALITY,
                0,
                face.as_ptr(),
            );
            let old_font = if !font.is_null() {
                SelectObject(text_dc, font)
            } else {
                core::ptr::null_mut()
            };

            let _ = SetBkMode(text_dc, TRANSPARENT);
            let _ = SetTextColor(text_dc, 0x00FF_FFFF);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: box_w,
                bottom: box_h,
            };
            let wide: Vec<u16> = ghost_text.encode_utf16().collect();
            let _ = DrawTextW(
                text_dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut rc,
                DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS,
            );

            let slice = core::slice::from_raw_parts(
                mask_bits.cast::<u32>(),
                (box_w as usize) * (box_h as usize),
            );
            let fade_px = (18.0 * scale_f).round().max(1.0);
            let (ir, ig, ib) = if theme.is_light_theme {
                (0.0946_f32, 0.1049_f32, 0.1254_f32)
            } else {
                (0.956_f32, 0.952_f32, 0.944_f32)
            };

            for row in 0..box_h {
                let fade = if has_top_fade {
                    ((row as f32) / fade_px).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                for col in 0..box_w {
                    let px = slice[(row as usize) * (box_w as usize) + (col as usize)];
                    let lum = (((px >> 16) & 0xFF) + ((px >> 8) & 0xFF) + (px & 0xFF)) as f32
                        / (3.0 * 255.0);
                    if lum > 0.02 {
                        let ink = PremulArgb32::from_unit_rgba(ir, ig, ib, lum * fade);
                        canvas.blend_pixel(pad_x + col, text_top + row, ink);
                    }
                }
            }

            if !font.is_null() {
                let _ = SelectObject(text_dc, old_font);
                let _ = DeleteObject(font);
            }
            let _ = SelectObject(text_dc, old_bmp);
            let _ = DeleteObject(mask_dib);
        }
        let _ = DeleteDC(text_dc);
    }

    fn compute_hud_anchor(
        capsule_hwnd: HWND,
        width: i32,
        height: i32,
        dpi: u32,
        bottom_offset_dip: i32,
        caret_hint: Option<CaretScreenRect>,
    ) -> (i32, i32) {
        unsafe {
            let fg = GetForegroundWindow();
            let hmon = if let Some(caret) = caret_hint.filter(|c| c.is_non_empty()) {
                MonitorFromPoint(
                    POINT {
                        x: caret.left,
                        y: caret.bottom,
                    },
                    MONITOR_DEFAULTTONEAREST,
                )
            } else if !fg.is_null() {
                MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromWindow(capsule_hwnd, MONITOR_DEFAULTTONEAREST)
            };

            let mut mi = MONITORINFO {
                cb_size: size_of::<MONITORINFO>() as DWORD,
                ..Default::default()
            };
            if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != FALSE {
                let work_w = (mi.rc_work.right - mi.rc_work.left).max(width);
                let bottom_px = ((bottom_offset_dip as f32) * (dpi as f32 / 96.0)).round() as i32;
                let x = mi.rc_work.left + (work_w - width) / 2;
                let y = (mi.rc_work.bottom - height - bottom_px).max(mi.rc_work.top + 8);
                return (x, y);
            }
            (200, 720)
        }
    }

    unsafe extern "system" fn capsule_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        match msg {
            // Returning MA_NOACTIVATE prevents mouse clicks on the HUD from deactivating the host editor.
            WM_MOUSEACTIVATE => MA_NOACTIVATE,
            WM_ERASEBKGND => 1,
            _ => DefWindowProcW(hwnd, msg, w_param, l_param),
        }
    }
}
