import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const sourcePath = path.join(__dirname, "voxflow-tokens.json");
const spec = JSON.parse(fs.readFileSync(sourcePath, "utf8"));

function parseHslString(input) {
  const m = input.match(/^hsla?\(\s*([\d.]+)\s*,\s*([\d.]+)%\s*,\s*([\d.]+)%\s*(?:,\s*([\d.]+)\s*)?\)$/i);
  if (!m) {
    throw new Error(`Invalid HSL/HSLA token: ${input}`);
  }
  const h = Number(m[1]);
  const s = Number(m[2]) / 100;
  const l = Number(m[3]) / 100;
  const a = m[4] === undefined ? 1 : Number(m[4]);

  if (h >= 245 && h <= 325 && s > 0.25) {
    throw new Error(`Forbidden purple/violet hue (${h}deg) in token: ${input}`);
  }

  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m0 = l - c / 2;
  let r1 = 0;
  let g1 = 0;
  let b1 = 0;
  if (h < 60) {
    r1 = c; g1 = x; b1 = 0;
  } else if (h < 120) {
    r1 = x; g1 = c; b1 = 0;
  } else if (h < 180) {
    r1 = 0; g1 = c; b1 = x;
  } else if (h < 240) {
    r1 = 0; g1 = x; b1 = c;
  } else if (h < 300) {
    r1 = x; g1 = 0; b1 = c;
  } else {
    r1 = c; g1 = 0; b1 = x;
  }

  const r = Number((r1 + m0).toFixed(4));
  const g = Number((g1 + m0).toFixed(4));
  const b = Number((b1 + m0).toFixed(4));
  const r255 = Math.round((r1 + m0) * 255);
  const g255 = Math.round((g1 + m0) * 255);
  const b255 = Math.round((b1 + m0) * 255);
  const aFixed = Number(a.toFixed(4));
  const hex = `#${[r255, g255, b255].map((v) => v.toString(16).padStart(2, "0")).join("")}`;
  const rgbaCss = aFixed === 1
    ? `rgb(${r255}, ${g255}, ${b255})`
    : `rgba(${r255}, ${g255}, ${b255}, ${aFixed})`;

  return { h, s: Number(s.toFixed(4)), l: Number(l.toFixed(4)), r, g, b, a: aFixed, r255, g255, b255, hex, rgbaCss, raw: input };
}

function writeAtomic(targetPath, content) {
  const tmpPath = `${targetPath}.tmp-${process.pid}`;
  fs.writeFileSync(tmpPath, content, "utf8");
  fs.renameSync(tmpPath, targetPath);
}

function buildCss(t) {
  const L = t.themes.light;
  const D = t.themes.dark;
  const RT = t.themes.reducedTransparency;
  const HC = t.themes.highContrast;
  const G = t.geometry;
  const TY = t.typography;
  const M = t.motion;
  const RM = t.motion.reducedMotion;

  return `:root,
[data-vf-theme="light"] {
  --vf-surface-hud: ${L.surface.hud};
  --vf-surface-hud-elevated: ${L.surface.hudElevated};
  --vf-surface-companion: ${L.surface.companion};
  --vf-surface-card: ${L.surface.card};
  --vf-border-hairline: ${L.border.hairline};
  --vf-border-specular: ${L.border.specular};

  --vf-ink-primary: ${L.ink.primary};
  --vf-ink-secondary: ${L.ink.secondary};
  --vf-ink-ghost: ${L.ink.ghost};

  --vf-signal-rec: ${L.signal.rec};
  --vf-signal-rec-soft: ${L.signal.recSoft};
  --vf-signal-locked: ${L.signal.locked};
  --vf-signal-locked-soft: ${L.signal.lockedSoft};
  --vf-signal-polish: ${L.signal.polish};
  --vf-signal-polish-soft: ${L.signal.polishSoft};
  --vf-signal-ok: ${L.signal.ok};
  --vf-signal-ok-soft: ${L.signal.okSoft};

  --vf-backdrop-blur: ${L.material.backdropBlur};
  --vf-shadow-hud: ${L.material.shadowHud};

  --vf-hud-height-compact: ${G.hudHeightCompactPx}px;
  --vf-hud-width-compact: ${G.hudWidthCompactPx}px;
  --vf-hud-width-latched: ${G.hudWidthLatchedPx}px;
  --vf-hud-width-stream: ${G.hudWidthStreamPx}px;
  --vf-hud-height-stream: ${G.hudHeightStreamPx}px;
  --vf-hud-stream-text-max-h: ${G.hudStreamTextMaxHeightPx}px;
  --vf-hud-radius-pill: ${G.hudRadiusPillPx}px;
  --vf-hud-bottom-offset: ${G.hudBottomOffsetMacPt}px;
  --vf-hud-bottom-offset-shell: ${G.hudBottomOffsetWinLinuxPx}px;
  --vf-ios-voicebar-height: ${G.iosVoiceBarHeightPt}px;

  --vf-font-sans: ${TY.fontSans};
  --vf-font-mono: ${TY.fontMono};

  --vf-text-micro: ${TY.sizeMicroPx}px;
  --vf-text-hud: ${TY.sizeHudPx}px;
  --vf-text-body: ${TY.sizeBodyPx}px;
  --vf-text-mobile-input: ${TY.sizeMobileInputMinPx}px;
  --vf-text-title: ${TY.sizeTitlePx}px;

  --vf-tracking-micro: ${TY.trackingMicroEm}em;
  --vf-tracking-hud: ${TY.trackingHudEm}em;
  --vf-tracking-body: ${TY.trackingBodyEm}em;
  --vf-tracking-title: ${TY.trackingTitleEm}em;

  --vf-leading-hud: ${TY.leadingHud};
  --vf-leading-body: ${TY.leadingBody};
  --vf-leading-title: ${TY.leadingTitle};

  --vf-ease-out: ${M.easeOut};
  --vf-ease-in-out: ${M.easeInOut};
  --vf-ease-sheet: ${M.easeSheet};
  --vf-dur-press: ${M.durPressMs}ms;
  --vf-dur-exit: ${M.durExitMs}ms;
  --vf-dur-enter: ${M.durEnterMs}ms;
  --vf-dur-morph: ${M.durMorphMs}ms;
  --vf-dur-polish-swap: ${M.durPolishSwapMs}ms;
  --vf-polish-blur: ${M.polishBlurPx}px;
  --vf-scale-enter: ${M.scaleEnterFrom};
  --vf-scale-press: ${M.scalePressActive};
  --vf-scale-exit: ${M.scaleExitTo};
}

@media (prefers-color-scheme: dark) {
  :root:not([data-vf-theme="light"]) {
    --vf-surface-hud: ${D.surface.hud};
    --vf-surface-hud-elevated: ${D.surface.hudElevated};
    --vf-surface-companion: ${D.surface.companion};
    --vf-surface-card: ${D.surface.card};
    --vf-border-hairline: ${D.border.hairline};
    --vf-border-specular: ${D.border.specular};

    --vf-ink-primary: ${D.ink.primary};
    --vf-ink-secondary: ${D.ink.secondary};
    --vf-ink-ghost: ${D.ink.ghost};

    --vf-signal-rec: ${D.signal.rec};
    --vf-signal-rec-soft: ${D.signal.recSoft};
    --vf-signal-locked: ${D.signal.locked};
    --vf-signal-locked-soft: ${D.signal.lockedSoft};
    --vf-signal-polish: ${D.signal.polish};
    --vf-signal-polish-soft: ${D.signal.polishSoft};
    --vf-signal-ok: ${D.signal.ok};
    --vf-signal-ok-soft: ${D.signal.okSoft};

    --vf-shadow-hud: ${D.material.shadowHud};
  }
}

[data-vf-theme="dark"] {
  --vf-surface-hud: ${D.surface.hud};
  --vf-surface-hud-elevated: ${D.surface.hudElevated};
  --vf-surface-companion: ${D.surface.companion};
  --vf-surface-card: ${D.surface.card};
  --vf-border-hairline: ${D.border.hairline};
  --vf-border-specular: ${D.border.specular};

  --vf-ink-primary: ${D.ink.primary};
  --vf-ink-secondary: ${D.ink.secondary};
  --vf-ink-ghost: ${D.ink.ghost};

  --vf-signal-rec: ${D.signal.rec};
  --vf-signal-rec-soft: ${D.signal.recSoft};
  --vf-signal-locked: ${D.signal.locked};
  --vf-signal-locked-soft: ${D.signal.lockedSoft};
  --vf-signal-polish: ${D.signal.polish};
  --vf-signal-polish-soft: ${D.signal.polishSoft};
  --vf-signal-ok: ${D.signal.ok};
  --vf-signal-ok-soft: ${D.signal.okSoft};

  --vf-shadow-hud: ${D.material.shadowHud};
}

@media (prefers-reduced-transparency: reduce) {
  :root:not([data-vf-theme="dark"]) {
    --vf-surface-hud: ${RT.light.surfaceHud};
    --vf-surface-hud-elevated: ${RT.light.surfaceHudElevated};
    --vf-backdrop-blur: ${RT.light.backdropBlur};
  }
}

@media (prefers-color-scheme: dark) and (prefers-reduced-transparency: reduce) {
  :root:not([data-vf-theme="light"]) {
    --vf-surface-hud: ${RT.dark.surfaceHud};
    --vf-surface-hud-elevated: ${RT.dark.surfaceHudElevated};
    --vf-backdrop-blur: ${RT.dark.backdropBlur};
  }
}

[data-vf-reduced-transparency="true"] {
  --vf-surface-hud: ${RT.light.surfaceHud};
  --vf-surface-hud-elevated: ${RT.light.surfaceHudElevated};
  --vf-backdrop-blur: ${RT.light.backdropBlur};
}

[data-vf-theme="dark"][data-vf-reduced-transparency="true"] {
  --vf-surface-hud: ${RT.dark.surfaceHud};
  --vf-surface-hud-elevated: ${RT.dark.surfaceHudElevated};
  --vf-backdrop-blur: ${RT.dark.backdropBlur};
}

@media (prefers-contrast: more) {
  :root {
    --vf-border-hairline: ${HC.borderHairline};
    --vf-ink-secondary: ${HC.inkSecondary};
    --vf-ink-ghost: ${HC.inkGhost};
  }
}

[data-vf-contrast="more"] {
  --vf-border-hairline: ${HC.borderHairline};
  --vf-ink-secondary: ${HC.inkSecondary};
  --vf-ink-ghost: ${HC.inkGhost};
}

@media (prefers-reduced-motion: reduce) {
  :root {
    --vf-dur-press: ${RM.durPressMs}ms;
    --vf-dur-enter: ${RM.durEnterMs}ms;
    --vf-dur-exit: ${RM.durExitMs}ms;
    --vf-dur-morph: ${RM.durMorphMs}ms;
    --vf-dur-polish-swap: ${RM.durPolishSwapMs}ms;
    --vf-polish-blur: ${RM.polishBlurPx}px;
  }
}

[data-vf-reduced-motion="true"] {
  --vf-dur-press: ${RM.durPressMs}ms;
  --vf-dur-enter: ${RM.durEnterMs}ms;
  --vf-dur-exit: ${RM.durExitMs}ms;
  --vf-dur-morph: ${RM.durMorphMs}ms;
  --vf-dur-polish-swap: ${RM.durPolishSwapMs}ms;
  --vf-polish-blur: ${RM.polishBlurPx}px;
}

.vf-tabular {
  font-variant-numeric: tabular-nums;
  font-feature-settings: "tnum" 1;
}
`;
}

function buildGtk4Css(t) {
  const mapTheme = (theme) => ({
    surfaceHud: parseHslString(theme.surface.hud).rgbaCss,
    surfaceHudElevated: parseHslString(theme.surface.hudElevated).rgbaCss,
    surfaceCompanion: parseHslString(theme.surface.companion).rgbaCss,
    surfaceCard: parseHslString(theme.surface.card).rgbaCss,
    borderHairline: parseHslString(theme.border.hairline).rgbaCss,
    borderSpecular: parseHslString(theme.border.specular).rgbaCss,
    inkPrimary: parseHslString(theme.ink.primary).rgbaCss,
    inkSecondary: parseHslString(theme.ink.secondary).rgbaCss,
    inkGhost: parseHslString(theme.ink.ghost).rgbaCss,
    signalRec: parseHslString(theme.signal.rec).rgbaCss,
    signalRecSoft: parseHslString(theme.signal.recSoft).rgbaCss,
    signalLocked: parseHslString(theme.signal.locked).rgbaCss,
    signalPolish: parseHslString(theme.signal.polish).rgbaCss,
    signalOk: parseHslString(theme.signal.ok).rgbaCss
  });

  const L = mapTheme(t.themes.light);
  const D = mapTheme(t.themes.dark);
  const G = t.geometry;
  const TY = t.typography;
  const M = t.motion;

  return `@define-color vf_surface_hud_light ${L.surfaceHud};
@define-color vf_surface_hud_elevated_light ${L.surfaceHudElevated};
@define-color vf_border_hairline_light ${L.borderHairline};
@define-color vf_border_specular_light ${L.borderSpecular};
@define-color vf_ink_primary_light ${L.inkPrimary};
@define-color vf_ink_secondary_light ${L.inkSecondary};
@define-color vf_ink_ghost_light ${L.inkGhost};
@define-color vf_signal_rec_light ${L.signalRec};
@define-color vf_signal_rec_soft_light ${L.signalRecSoft};
@define-color vf_signal_locked_light ${L.signalLocked};
@define-color vf_signal_polish_light ${L.signalPolish};
@define-color vf_signal_ok_light ${L.signalOk};

@define-color vf_surface_hud_dark ${D.surfaceHud};
@define-color vf_surface_hud_elevated_dark ${D.surfaceHudElevated};
@define-color vf_border_hairline_dark ${D.borderHairline};
@define-color vf_border_specular_dark ${D.borderSpecular};
@define-color vf_ink_primary_dark ${D.inkPrimary};
@define-color vf_ink_secondary_dark ${D.inkSecondary};
@define-color vf_ink_ghost_dark ${D.inkGhost};
@define-color vf_signal_rec_dark ${D.signalRec};
@define-color vf_signal_rec_soft_dark ${D.signalRecSoft};
@define-color vf_signal_locked_dark ${D.signalLocked};
@define-color vf_signal_polish_dark ${D.signalPolish};
@define-color vf_signal_ok_dark ${D.signalOk};

window.vf-layer-shell {
  background-color: transparent;
}

.vf-capsule {
  min-width: ${G.hudWidthCompactPx}px;
  min-height: ${G.hudHeightCompactPx}px;
  border-radius: ${G.hudRadiusPillPx}px;
  padding: 0 12px;
  background-color: @vf_surface_hud_dark;
  color: @vf_ink_primary_dark;
  border: 1px solid @vf_border_hairline_dark;
  box-shadow: inset 0 1px 0 0 @vf_border_specular_dark, 0 10px 28px rgba(0, 0, 0, 0.42);
  font-family: "Inter", "Cantarell", "Noto Sans CJK SC", sans-serif;
  font-size: ${TY.sizeHudPx}px;
  transition: opacity ${M.durEnterMs}ms ${M.easeOut}, transform ${M.durEnterMs}ms ${M.easeOut};
}

.vf-capsule.theme-light {
  background-color: @vf_surface_hud_light;
  color: @vf_ink_primary_light;
  border-color: @vf_border_hairline_light;
  box-shadow: inset 0 1px 0 0 @vf_border_specular_light, 0 8px 24px rgba(18, 22, 31, 0.14);
}

.vf-capsule.reduced-transparency {
  background-color: ${parseHslString(t.themes.reducedTransparency.dark.surfaceHud).rgbaCss};
}

.vf-capsule.theme-light.reduced-transparency {
  background-color: ${parseHslString(t.themes.reducedTransparency.light.surfaceHud).rgbaCss};
}

.vf-capsule.high-contrast {
  border-color: currentColor;
}

.vf-capsule.latched {
  min-width: ${G.hudWidthLatchedPx}px;
}

.vf-capsule.stream-expanded {
  min-width: ${G.hudWidthStreamPx}px;
  min-height: ${G.hudHeightStreamPx}px;
  padding: 10px 14px;
}

.vf-context-badge {
  font-size: ${TY.sizeMicroPx}px;
  letter-spacing: 0.16px;
  color: @vf_ink_secondary_dark;
}

.vf-timer,
.vf-latency-badge {
  font-size: ${TY.sizeMicroPx}px;
  font-feature-settings: "tnum" 1;
}

.vf-dot-rec {
  min-width: 8px;
  min-height: 8px;
  border-radius: 4px;
  background-color: @vf_signal_rec_dark;
}

.vf-dot-locked {
  min-width: 8px;
  min-height: 8px;
  border-radius: 2px;
  background-color: @vf_signal_locked_dark;
}

.vf-dot-polish {
  min-width: 8px;
  min-height: 8px;
  border-radius: 4px;
  background-color: @vf_signal_polish_dark;
}
`;
}

function mapColorDict(obj) {
  const out = {};
  for (const [k, v] of Object.entries(obj)) {
    const c = parseHslString(v);
    out[k] = {
      hsl: c.raw,
      srgbFloat: { r: c.r, g: c.g, b: c.b, a: c.a },
      rgba8: { r: c.r255, g: c.g255, b: c.b255, a: c.a },
      hexRgb: c.hex
    };
  }
  return out;
}

function buildAppleTokens(t) {
  return {
    platform: "apple-macos-ios",
    minTargets: { macOS: "15.0", iOS: "18.0", swift: "6.3" },
    windowContract: {
      macOSPanelStyleMask: ["borderless", "nonactivatingPanel"],
      canBecomeKey: false,
      canBecomeMain: false,
      level: "statusBar",
      collectionBehavior: ["canJoinAllSpaces", "fullScreenAuxiliary", "stationary", "ignoresCycle"],
      visualEffectMaterial: "hudWindow",
      blendingMode: "behindWindow",
      cornerStyle: "continuous",
      cornerRadiusPt: t.geometry.hudRadiusPillPx,
      bottomOffsetPt: t.geometry.hudBottomOffsetMacPt
    },
    iosKeyboardContract: {
      voiceBarHeightPt: t.geometry.iosVoiceBarHeightPt,
      swipeLockThresholdPt: t.geometry.iosSwipeLockThresholdPt,
      compactWidthThresholdPt: t.geometry.iosCompactBreakpointPt,
      maxDirtyMemoryMb: 35,
      keyGridVerticalShiftPt: 0
    },
    colors: {
      light: {
        surface: mapColorDict(t.themes.light.surface),
        border: mapColorDict(t.themes.light.border),
        ink: mapColorDict(t.themes.light.ink),
        signal: mapColorDict(t.themes.light.signal)
      },
      dark: {
        surface: mapColorDict(t.themes.dark.surface),
        border: mapColorDict(t.themes.dark.border),
        ink: mapColorDict(t.themes.dark.ink),
        signal: mapColorDict(t.themes.dark.signal)
      },
      reducedTransparency: {
        lightSurfaceHud: parseHslString(t.themes.reducedTransparency.light.surfaceHud),
        darkSurfaceHud: parseHslString(t.themes.reducedTransparency.dark.surfaceHud)
      }
    },
    typography: {
      primaryFamilies: ["SF Pro Text", "PingFang SC"],
      monoFamily: "SF Mono",
      monospacedDigitsRequired: true,
      sizesPt: {
        micro: t.typography.sizeMicroPx,
        hud: t.typography.sizeHudPx,
        body: t.typography.sizeBodyPx,
        mobileInputMin: t.typography.sizeMobileInputMinPx,
        title: t.typography.sizeTitlePx
      },
      trackingEm: {
        micro: t.typography.trackingMicroEm,
        hud: t.typography.trackingHudEm,
        body: t.typography.trackingBodyEm,
        title: t.typography.trackingTitleEm
      },
      lineHeightMultiplier: {
        hud: t.typography.leadingHud,
        body: t.typography.leadingBody,
        title: t.typography.leadingTitle
      }
    },
    motion: {
      fluidSpringDefault: t.motion.appleFluidSpringDefault,
      fluidSpringGesture: t.motion.appleFluidSpringGesture,
      dynamicIslandSpring: t.motion.appleDynamicIslandSpring,
      waveformBarSpring: t.motion.waveformSpring,
      bezierEaseOut: [0.23, 1, 0.32, 1],
      bezierEaseInOut: [0.77, 0, 0.175, 1],
      bezierEaseSheet: [0.32, 0.72, 0, 1],
      scaleEnterFrom: t.motion.scaleEnterFrom,
      scalePressActive: t.motion.scalePressActive,
      polishCrossfadeMs: t.motion.durPolishSwapMs,
      polishBlurRadiusPt: t.motion.polishBlurPx,
      reducedMotion: t.motion.reducedMotion
    },
    accessibilityEnvironmentMappings: {
      reduceTransparency: "accessibilityReduceTransparency",
      increaseContrast: "colorSchemeContrast == .increased",
      reduceMotion: "accessibilityReduceMotion",
      differentiateWithoutColor: "accessibilityDifferentiateWithoutColor"
    }
  };
}

function buildWin32Tokens(t) {
  const toD2D = (obj) => {
    const out = {};
    for (const [k, v] of Object.entries(obj)) {
      const c = parseHslString(v);
      out[k] = { r: c.r, g: c.g, b: c.b, a: c.a, hex: c.hex };
    }
    return out;
  };

  return {
    platform: "windows-win32-direct2d-tsf",
    windowContract: {
      windowStyles: ["WS_POPUP"],
      extendedStyles: ["WS_EX_LAYERED", "WS_EX_TOPMOST", "WS_EX_TOOLWINDOW", "WS_EX_NOACTIVATE"],
      mouseActivateResponse: "MA_NOACTIVATE",
      dwmSystemBackdropType: "DWMSBT_TRANSIENTWINDOW",
      dwmSystemBackdropValue: 3,
      dwmCornerPreference: "DWMWCP_ROUND",
      dwmCornerPreferenceValue: 2,
      dpiAwareness: "DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2",
      bottomOffsetDip: t.geometry.hudBottomOffsetWinLinuxPx
    },
    geometryDip: {
      compactWidth: t.geometry.hudWidthCompactPx,
      compactHeight: t.geometry.hudHeightCompactPx,
      latchedWidth: t.geometry.hudWidthLatchedPx,
      streamWidth: t.geometry.hudWidthStreamPx,
      streamHeight: t.geometry.hudHeightStreamPx,
      streamTextMaxHeight: t.geometry.hudStreamTextMaxHeightPx,
      cornerRadius: t.geometry.hudRadiusPillPx,
      waveformBarCount: t.geometry.waveformBarCount
    },
    d2dColors: {
      light: {
        surface: toD2D(t.themes.light.surface),
        border: toD2D(t.themes.light.border),
        ink: toD2D(t.themes.light.ink),
        signal: toD2D(t.themes.light.signal)
      },
      dark: {
        surface: toD2D(t.themes.dark.surface),
        border: toD2D(t.themes.dark.border),
        ink: toD2D(t.themes.dark.ink),
        signal: toD2D(t.themes.dark.signal)
      },
      reducedTransparency: {
        lightSurfaceHud: parseHslString(t.themes.reducedTransparency.light.surfaceHud),
        darkSurfaceHud: parseHslString(t.themes.reducedTransparency.dark.surfaceHud)
      }
    },
    directWriteTypography: {
      primaryFontFamilies: ["Segoe UI Variable Text", "Microsoft YaHei UI"],
      monoFontFamily: "Cascadia Mono",
      openTypeTabularFiguresTag: "tnum",
      sizesDip: {
        micro: t.typography.sizeMicroPx,
        hud: t.typography.sizeHudPx,
        body: t.typography.sizeBodyPx,
        title: t.typography.sizeTitlePx
      },
      lineHeightMultiplier: t.typography.leadingHud,
      scaleByUiSettingsTextScaleFactor: true
    },
    motion: {
      triggerCaptureStartMs: t.motion.triggerCaptureStartMs,
      pttToggleHysteresisMs: t.motion.pttToggleHysteresisMs,
      enterMs: t.motion.durEnterMs,
      exitMs: t.motion.durExitMs,
      morphMs: t.motion.durMorphMs,
      pressMs: t.motion.durPressMs,
      polishSwapMs: t.motion.durPolishSwapMs,
      polishGaussianBlurDip: t.motion.polishBlurPx,
      cubicBezierOut: [0.23, 1, 0.32, 1],
      scaleEnterFrom: t.motion.scaleEnterFrom,
      waveformSpring: t.motion.waveformSpring,
      reducedMotionSpiFlag: "SPI_GETCLIENTAREAANIMATION",
      reducedMotion: t.motion.reducedMotion
    }
  };
}

const cssOut = buildCss(spec);
const gtkOut = buildGtk4Css(spec);
const appleOut = `${JSON.stringify(buildAppleTokens(spec), null, 2)}\n`;
const winOut = `${JSON.stringify(buildWin32Tokens(spec), null, 2)}\n`;

if (cssOut.includes("ease-in;") || cssOut.includes("scale(0)")) {
  throw new Error("Motion invariant violated: ease-in or scale(0) detected");
}

writeAtomic(path.join(__dirname, "voxflow-tokens.css"), cssOut);
writeAtomic(path.join(__dirname, "gtk4-capsule.css"), gtkOut);
writeAtomic(path.join(__dirname, "apple-tokens.json"), appleOut);
writeAtomic(path.join(__dirname, "win32-tokens.json"), winOut);

console.log("Generated and verified: voxflow-tokens.css, gtk4-capsule.css, apple-tokens.json, win32-tokens.json");
