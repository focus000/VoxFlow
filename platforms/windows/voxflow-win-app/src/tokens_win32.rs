use serde::Deserialize;

/// Raw JSON content of `ui/tokens/win32-tokens.json` embedded at compile time.
pub const EMBEDDED_WIN32_TOKENS_JSON: &str =
    include_str!("../../../../ui/tokens/win32-tokens.json");

/// Premultiplied 32-bit `0xAARRGGBB` pixel (`[B, G, R, A]` in little-endian memory) required by
/// Win32 `UpdateLayeredWindow` with `AC_SRC_ALPHA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PremulArgb32(pub u32);

impl PremulArgb32 {
    pub const TRANSPARENT: Self = Self(0);

    /// Converts normalized `[0.0, 1.0]` straight-alpha `(r, g, b, a)` into premultiplied `0xAARRGGBB`,
    /// guaranteeing `R_pm <= A`, `G_pm <= A`, `B_pm <= A` as required by Win32 `BLENDFUNCTION(AC_SRC_ALPHA)`.
    pub fn from_unit_rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        let a_clamped = if a.is_finite() { a.clamp(0.0, 1.0) } else { 0.0 };
        let r_clamped = if r.is_finite() { r.clamp(0.0, 1.0) } else { 0.0 };
        let g_clamped = if g.is_finite() { g.clamp(0.0, 1.0) } else { 0.0 };
        let b_clamped = if b.is_finite() { b.clamp(0.0, 1.0) } else { 0.0 };

        let alpha_u8 = (a_clamped * 255.0).round() as u8;
        if alpha_u8 == 0 {
            return Self::TRANSPARENT;
        }
        let r_pm = ((r_clamped * a_clamped * 255.0).round() as u8).min(alpha_u8);
        let g_pm = ((g_clamped * a_clamped * 255.0).round() as u8).min(alpha_u8);
        let b_pm = ((b_clamped * a_clamped * 255.0).round() as u8).min(alpha_u8);

        Self(
            ((alpha_u8 as u32) << 24)
                | ((r_pm as u32) << 16)
                | ((g_pm as u32) << 8)
                | (b_pm as u32),
        )
    }

    /// Scales an already-premultiplied pixel by coverage factor `cov` in `[0.0, 1.0]`.
    pub fn scale_coverage(self, cov: f32) -> Self {
        if !cov.is_finite() || cov <= 0.0 {
            return Self::TRANSPARENT;
        }
        if cov >= 1.0 {
            return self;
        }
        let a = ((self.a() as f32) * cov).round() as u8;
        if a == 0 {
            return Self::TRANSPARENT;
        }
        let r = (((self.r_pm() as f32) * cov).round() as u8).min(a);
        let g = (((self.g_pm() as f32) * cov).round() as u8).min(a);
        let b = (((self.b_pm() as f32) * cov).round() as u8).min(a);
        Self(((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
    }

    /// Porter-Duff `src OVER dst` blend in premultiplied 8-bit space.
    pub fn blend_over(self, dst: Self) -> Self {
        let sa = self.a() as u32;
        if sa == 0 {
            return dst;
        }
        if sa == 255 {
            return self;
        }
        let inv_sa = 255 - sa;
        let out_a = (sa + ((dst.a() as u32 * inv_sa + 127) / 255)).min(255) as u8;
        let out_r = ((self.r_pm() as u32) + ((dst.r_pm() as u32 * inv_sa + 127) / 255))
            .min(out_a as u32) as u8;
        let out_g = ((self.g_pm() as u32) + ((dst.g_pm() as u32 * inv_sa + 127) / 255))
            .min(out_a as u32) as u8;
        let out_b = ((self.b_pm() as u32) + ((dst.b_pm() as u32 * inv_sa + 127) / 255))
            .min(out_a as u32) as u8;
        Self(
            ((out_a as u32) << 24)
                | ((out_r as u32) << 16)
                | ((out_g as u32) << 8)
                | (out_b as u32),
        )
    }

    pub const fn a(self) -> u8 {
        ((self.0 >> 24) & 0xFF) as u8
    }

    pub const fn r_pm(self) -> u8 {
        ((self.0 >> 16) & 0xFF) as u8
    }

    pub const fn g_pm(self) -> u8 {
        ((self.0 >> 8) & 0xFF) as u8
    }

    pub const fn b_pm(self) -> u8 {
        (self.0 & 0xFF) as u8
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Win32Tokens {
    pub platform: String,
    pub window_contract: WindowContractTokens,
    pub geometry_dip: GeometryDipTokens,
    pub d2d_colors: D2dColorSchemes,
    pub direct_write_typography: TypographyTokens,
    pub motion: MotionTokens,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowContractTokens {
    pub window_styles: Vec<String>,
    pub extended_styles: Vec<String>,
    pub mouse_activate_response: String,
    pub dwm_system_backdrop_type: String,
    pub dwm_system_backdrop_value: u32,
    pub dwm_corner_preference: String,
    pub dwm_corner_preference_value: u32,
    pub dpi_awareness: String,
    pub bottom_offset_dip: i32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeometryDipTokens {
    pub compact_width: u16,
    pub compact_height: u16,
    pub latched_width: u16,
    pub stream_width: u16,
    pub stream_height: u16,
    pub stream_text_max_height: u16,
    pub corner_radius: u16,
    pub waveform_bar_count: usize,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct RgbaColorToken {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl RgbaColorToken {
    pub fn to_premul_argb32(self) -> PremulArgb32 {
        PremulArgb32::from_unit_rgba(self.r, self.g, self.b, self.a)
    }

    pub fn with_alpha(self, alpha: f32) -> PremulArgb32 {
        PremulArgb32::from_unit_rgba(self.r, self.g, self.b, alpha)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceTokens {
    pub hud: RgbaColorToken,
    pub hud_elevated: RgbaColorToken,
    pub companion: RgbaColorToken,
    pub card: RgbaColorToken,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorderTokens {
    pub hairline: RgbaColorToken,
    pub specular: RgbaColorToken,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InkTokens {
    pub primary: RgbaColorToken,
    pub secondary: RgbaColorToken,
    pub ghost: RgbaColorToken,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignalTokens {
    pub rec: RgbaColorToken,
    pub rec_soft: RgbaColorToken,
    pub locked: RgbaColorToken,
    pub locked_soft: RgbaColorToken,
    pub polish: RgbaColorToken,
    pub polish_soft: RgbaColorToken,
    pub ok: RgbaColorToken,
    pub ok_soft: RgbaColorToken,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemePalette {
    pub surface: SurfaceTokens,
    pub border: BorderTokens,
    pub ink: InkTokens,
    pub signal: SignalTokens,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReducedTransparencyTokens {
    pub light_surface_hud: RgbaColorToken,
    pub dark_surface_hud: RgbaColorToken,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct D2dColorSchemes {
    pub light: ThemePalette,
    pub dark: ThemePalette,
    pub reduced_transparency: ReducedTransparencyTokens,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypographySizesDip {
    pub micro: f32,
    pub hud: f32,
    pub body: f32,
    pub title: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypographyTokens {
    pub primary_font_families: Vec<String>,
    pub mono_font_family: String,
    pub open_type_tabular_figures_tag: String,
    pub sizes_dip: TypographySizesDip,
    pub line_height_multiplier: f32,
    pub scale_by_ui_settings_text_scale_factor: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpringTokens {
    pub stiffness: f32,
    pub damping: f32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReducedMotionOverrides {
    pub dur_press_ms: u32,
    pub dur_enter_ms: u32,
    pub dur_exit_ms: u32,
    pub dur_morph_ms: u32,
    pub dur_polish_swap_ms: u32,
    pub polish_blur_px: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionTokens {
    pub trigger_capture_start_ms: u32,
    pub ptt_toggle_hysteresis_ms: u32,
    pub enter_ms: u32,
    pub exit_ms: u32,
    pub morph_ms: u32,
    pub press_ms: u32,
    pub polish_swap_ms: u32,
    pub polish_gaussian_blur_dip: f32,
    pub cubic_bezier_out: [f32; 4],
    pub scale_enter_from: f32,
    pub waveform_spring: SpringTokens,
    pub reduced_motion_spi_flag: String,
    pub reduced_motion: ReducedMotionOverrides,
}

/// Resolved premultiplied pixel palette for a single HUD render pass.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedHudPalette {
    pub surface_hud: PremulArgb32,
    pub surface_badge: PremulArgb32,
    pub border_hairline: PremulArgb32,
    pub border_specular: PremulArgb32,
    pub ink_primary: PremulArgb32,
    pub ink_secondary: PremulArgb32,
    pub ink_ghost: PremulArgb32,
    pub signal_rec: PremulArgb32,
    pub signal_rec_soft: PremulArgb32,
    pub signal_locked: PremulArgb32,
    pub signal_locked_soft: PremulArgb32,
    pub signal_polish: PremulArgb32,
    pub signal_polish_soft: PremulArgb32,
    pub signal_ok: PremulArgb32,
    pub signal_ok_soft: PremulArgb32,
}

impl Win32Tokens {
    /// Parses the embedded `ui/tokens/win32-tokens.json` schema.
    pub fn load_embedded() -> Self {
        serde_json::from_str(EMBEDDED_WIN32_TOKENS_JSON)
            .expect("embedded ui/tokens/win32-tokens.json must match Win32Tokens schema")
    }

    /// Resolves premultiplied `0xAARRGGBB` colors for light/dark theme and Windows accessibility
    /// `EnableTransparency` preference.
    pub fn resolve_palette(&self, is_light_theme: bool, reduced_transparency: bool) -> ResolvedHudPalette {
        let base = if is_light_theme {
            &self.d2d_colors.light
        } else {
            &self.d2d_colors.dark
        };
        let surface_hud = if reduced_transparency {
            if is_light_theme {
                self.d2d_colors
                    .reduced_transparency
                    .light_surface_hud
                    .to_premul_argb32()
            } else {
                self.d2d_colors
                    .reduced_transparency
                    .dark_surface_hud
                    .to_premul_argb32()
            }
        } else {
            base.surface.hud.to_premul_argb32()
        };

        ResolvedHudPalette {
            surface_hud,
            surface_badge: base.surface.hud_elevated.to_premul_argb32(),
            border_hairline: base.border.hairline.to_premul_argb32(),
            border_specular: base.border.specular.to_premul_argb32(),
            ink_primary: base.ink.primary.to_premul_argb32(),
            ink_secondary: base.ink.secondary.to_premul_argb32(),
            ink_ghost: base.ink.ghost.to_premul_argb32(),
            signal_rec: base.signal.rec.to_premul_argb32(),
            signal_rec_soft: base.signal.rec_soft.to_premul_argb32(),
            signal_locked: base.signal.locked.to_premul_argb32(),
            signal_locked_soft: base.signal.locked_soft.to_premul_argb32(),
            signal_polish: base.signal.polish.to_premul_argb32(),
            signal_polish_soft: base.signal.polish_soft.to_premul_argb32(),
            signal_ok: base.signal.ok.to_premul_argb32(),
            signal_ok_soft: base.signal.ok_soft.to_premul_argb32(),
        }
    }
}

/// Converts device-independent pixels (`96 DPI` logical points) to physical pixels, clamping
/// accessibility `text_scale` gently (`[1.0, 1.75]`) so high-DPI + large-text scaling never clips (`break-ui` #9).
pub fn dip_to_px(dip: u16, dpi: u32, text_scale: f32) -> i32 {
    let safe_dpi = dpi.clamp(72, 480) as f32;
    let safe_scale = if text_scale.is_finite() {
        text_scale.clamp(1.0, 1.75)
    } else {
        1.0
    };
    ((dip as f32) * (safe_dpi / 96.0) * safe_scale).round().max(1.0) as i32
}
