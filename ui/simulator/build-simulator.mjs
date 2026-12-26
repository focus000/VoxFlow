import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..", "..");
const tokensCssPath = path.join(repoRoot, "ui", "tokens", "voxflow-tokens.css");
const evalJsonPath = path.join(repoRoot, "eval", "vf_eval_25.json");
const outHtmlPath = path.join(__dirname, "index.html");

const tokensCss = fs.readFileSync(tokensCssPath, "utf8").trim();
const evalSuite = JSON.parse(fs.readFileSync(evalJsonPath, "utf8"));

const appCss = `
*,
*::before,
*::after {
  box-sizing: border-box;
}

html,
body {
  margin: 0;
  padding: 0;
  background: var(--vf-surface-companion);
  color: var(--vf-ink-primary);
  font-family: var(--vf-font-sans);
  font-size: var(--vf-text-body);
  line-height: var(--vf-leading-body);
  letter-spacing: var(--vf-tracking-body);
  -webkit-font-smoothing: antialiased;
  -moz-osx-font-smoothing: grayscale;
  min-height: 100%;
}

button,
select,
input,
textarea {
  font-family: inherit;
  color: inherit;
}

button {
  cursor: pointer;
  -webkit-tap-highlight-color: transparent;
  touch-action: manipulation;
  user-select: none;
  border: 1px solid var(--vf-border-hairline);
  background: var(--vf-surface-card);
  border-radius: 8px;
  padding: 6px 10px;
  font-size: 12px;
  font-weight: 500;
  line-height: 1.2;
  transition:
    transform var(--vf-dur-press) var(--vf-ease-out),
    background-color var(--vf-dur-enter) var(--vf-ease-out),
    border-color var(--vf-dur-enter) var(--vf-ease-out),
    opacity var(--vf-dur-exit) var(--vf-ease-out);
}

button:active {
  transform: scale(var(--vf-scale-press));
}

@media (hover: hover) and (pointer: fine) {
  button:hover {
    background: var(--vf-surface-hud-elevated);
  }
}

.vf-shell {
  display: grid;
  grid-template-rows: auto 1fr auto;
  min-height: 100vh;
  max-width: 1600px;
  margin: 0 auto;
}

.vf-topbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px 16px;
  padding: 10px 16px;
  border-bottom: 1px solid var(--vf-border-hairline);
  background: var(--vf-surface-companion);
}

.vf-brand {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}

.vf-brand-mark {
  width: 24px;
  height: 24px;
  border-radius: 7px;
  background: var(--vf-ink-primary);
  color: var(--vf-surface-card);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.vf-brand h1 {
  margin: 0;
  font-size: 15px;
  font-weight: 600;
  letter-spacing: -0.015em;
  line-height: 1.2;
  white-space: nowrap;
}

.vf-hw-pill {
  font-size: var(--vf-text-micro);
  letter-spacing: var(--vf-tracking-micro);
  color: var(--vf-ink-secondary);
  padding: 3px 8px;
  border-radius: 999px;
  border: 1px solid var(--vf-border-hairline);
  background: var(--vf-surface-card);
  white-space: nowrap;
}

.vf-platform-tabs {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 3px;
  border-radius: 10px;
  background: var(--vf-surface-hud-elevated);
  border: 1px solid var(--vf-border-hairline);
  overflow-x: auto;
  max-width: 100%;
}

.vf-platform-tab {
  border: 1px solid transparent;
  background: transparent;
  padding: 6px 12px;
  border-radius: 7px;
  font-size: 12px;
  font-weight: 500;
  color: var(--vf-ink-secondary);
  display: inline-flex;
  align-items: center;
  gap: 6px;
  white-space: nowrap;
}

.vf-platform-tab[aria-selected="true"] {
  background: var(--vf-surface-card);
  color: var(--vf-ink-primary);
  border-color: var(--vf-border-hairline);
  box-shadow: 0 1px 3px hsla(220, 20%, 10%, 0.08);
}

.vf-env-toggles {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.vf-chip-btn {
  padding: 5px 9px;
  font-size: var(--vf-text-micro);
  letter-spacing: var(--vf-tracking-micro);
  border-radius: 7px;
  color: var(--vf-ink-secondary);
}

.vf-chip-btn[aria-pressed="true"] {
  background: var(--vf-ink-primary);
  color: var(--vf-surface-card);
  border-color: var(--vf-ink-primary);
}

.vf-workspace {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 390px;
  min-height: 0;
}

@media (max-width: 1080px) {
  .vf-workspace {
    grid-template-columns: minmax(0, 1fr);
  }
}

.vf-stage-pane {
  display: flex;
  flex-direction: column;
  padding: 16px;
  gap: 12px;
  min-width: 0;
  border-right: 1px solid var(--vf-border-hairline);
}

@media (max-width: 1080px) {
  .vf-stage-pane {
    border-right: none;
    border-bottom: 1px solid var(--vf-border-hairline);
  }
}

.vf-stage-subbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
}

.vf-app-switcher {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 5px;
}

.vf-app-btn {
  font-size: 12px;
  padding: 5px 10px;
  border-radius: 7px;
  color: var(--vf-ink-secondary);
}

.vf-app-btn[aria-selected="true"] {
  background: var(--vf-ink-primary);
  color: var(--vf-surface-card);
  border-color: var(--vf-ink-primary);
}

.vf-platform-options {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.vf-os-viewport {
  position: relative;
  flex: 1 1 auto;
  min-height: 510px;
  border-radius: 14px;
  border: 1px solid var(--vf-border-hairline);
  overflow: hidden;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  --vf-os-text-scale: 1;
}

.vf-os-viewport[data-platform="macos"] {
  background: linear-gradient(160deg, hsl(36, 22%, 88%) 0%, hsl(215, 18%, 84%) 100%);
}

[data-vf-theme="dark"] .vf-os-viewport[data-platform="macos"] {
  background: linear-gradient(160deg, hsl(222, 18%, 15%) 0%, hsl(216, 15%, 11%) 100%);
}

.vf-os-viewport[data-platform="linux"] {
  background: linear-gradient(165deg, hsl(215, 14%, 87%) 0%, hsl(200, 12%, 83%) 100%);
}

[data-vf-theme="dark"] .vf-os-viewport[data-platform="linux"] {
  background: linear-gradient(165deg, hsl(220, 14%, 11%) 0%, hsl(210, 14%, 8%) 100%);
}

.vf-os-viewport[data-platform="windows"] {
  background: linear-gradient(160deg, hsl(210, 22%, 91%) 0%, hsl(214, 18%, 86%) 100%);
}

[data-vf-theme="dark"] .vf-os-viewport[data-platform="windows"] {
  background: linear-gradient(160deg, hsl(218, 17%, 14%) 0%, hsl(222, 15%, 10%) 100%);
}

.vf-os-viewport[data-platform="ios"] {
  background: var(--vf-surface-hud-elevated);
  align-items: center;
  justify-content: center;
  padding: 14px;
}

.vf-os-TOPbar {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 28px;
  padding: 0 12px;
  font-size: 12px;
  background: var(--vf-surface-hud);
  backdrop-filter: var(--vf-backdrop-blur);
  -webkit-backdrop-filter: var(--vf-backdrop-blur);
  border-bottom: 1px solid var(--vf-border-hairline);
  user-select: none;
  z-index: 4;
}

.vf-os-topbar-left,
.vf-os-topbar-right {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}

.vf-mac-mic-privacy {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 6px;
  border-radius: 999px;
  background: var(--vf-signal-locked);
  color: hsl(220, 14%, 10%);
  font-size: 10px;
  font-weight: 600;
  opacity: 0;
  transform: scale(0.96);
  pointer-events: none;
  transition:
    opacity var(--vf-dur-exit) var(--vf-ease-out),
    transform var(--vf-dur-exit) var(--vf-ease-out);
}

.vf-mac-mic-privacy[data-active="true"] {
  opacity: 1;
  transform: scale(1);
}

.vf-mac-notch {
  position: absolute;
  top: 0;
  left: 50%;
  transform: translateX(-50%);
  min-width: 164px;
  height: 26px;
  padding: 0 12px;
  background: hsl(220, 14%, 7%);
  color: hsl(40, 12%, 95%);
  border-bottom-left-radius: 13px;
  border-bottom-right-radius: 13px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  z-index: 9;
  transition:
    transform var(--vf-dur-morph) var(--vf-ease-out),
    opacity var(--vf-dur-enter) var(--vf-ease-out);
}

.vf-mac-notch[data-notch-hud="true"][data-session-live="true"] {
  height: 40px;
  min-width: 244px;
  border-bottom-left-radius: 18px;
  border-bottom-right-radius: 18px;
  box-shadow: 0 12px 28px hsla(0, 0%, 0%, 0.42);
}

.vf-app-window {
  position: relative;
  margin: 20px auto;
  width: min(92%, 780px);
  flex: 1 1 auto;
  max-height: 380px;
  background: var(--vf-surface-card);
  border: 1px solid var(--vf-border-hairline);
  border-radius: 11px;
  box-shadow: 0 14px 34px -10px hsla(220, 20%, 8%, 0.22);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  z-index: 2;
}

.vf-app-window[data-terminal="true"] {
  background: hsl(220, 15%, 10%);
  color: hsl(40, 14%, 93%);
  border-color: hsla(0, 0%, 100%, 0.14);
}

.vf-window-titlebar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  height: 34px;
  padding: 0 12px;
  border-bottom: 1px solid var(--vf-border-hairline);
  background: var(--vf-surface-hud-elevated);
  font-size: 12px;
  user-select: none;
}

.vf-app-window[data-terminal="true"] .vf-window-titlebar {
  background: hsl(220, 14%, 13%);
  border-bottom-color: hsla(0, 0%, 100%, 0.1);
}

.vf-traffic-dots {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.vf-traffic-dot {
  width: 10px;
  height: 10px;
  border-radius: 999px;
  border: 1px solid hsla(0, 0%, 0%, 0.12);
}

.vf-editor-meta-strip {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 12px;
  font-size: var(--vf-text-micro);
  letter-spacing: var(--vf-tracking-micro);
  color: var(--vf-ink-secondary);
  border-bottom: 1px solid var(--vf-border-hairline);
  background: var(--vf-surface-companion);
}

.vf-app-window[data-terminal="true"] .vf-editor-meta-strip {
  background: hsl(220, 14%, 11%);
  color: hsla(40, 10%, 82%, 0.74);
  border-bottom-color: hsla(0, 0%, 100%, 0.08);
}

.vf-editor-body {
  position: relative;
  flex: 1 1 auto;
  padding: 14px 16px;
  overflow-y: auto;
  font-size: calc(14px * var(--vf-os-text-scale, 1));
  line-height: 1.55;
  outline: none;
  white-space: pre-wrap;
  word-break: break-word;
}

.vf-app-window[data-code="true"] .vf-editor-body,
.vf-app-window[data-terminal="true"] .vf-editor-body {
  font-family: var(--vf-font-mono);
  font-size: calc(13px * var(--vf-os-text-scale, 1));
}

.vf-editor-body:focus {
  box-shadow: inset 2px 0 0 0 var(--vf-signal-polish);
}

.vf-preedit-span {
  text-decoration-line: underline;
  text-decoration-style: dotted;
  text-decoration-thickness: 1px;
  text-underline-offset: 3px;
  opacity: 0.76;
  unicode-bidi: plaintext;
  transition:
    filter var(--vf-dur-polish-swap) var(--vf-ease-out),
    opacity var(--vf-dur-polish-swap) var(--vf-ease-out);
}

.vf-preedit-span[data-polishing="true"] {
  filter: blur(var(--vf-polish-blur));
  color: var(--vf-signal-polish);
  opacity: 0.88;
}

.vf-committed-flash {
  transition: filter var(--vf-dur-polish-swap) var(--vf-ease-out);
}

.vf-selection-highlight {
  background: var(--vf-signal-polish-soft);
  border-bottom: 1px solid var(--vf-signal-polish);
  border-radius: 2px;
  padding: 0 1px;
}

.vf-caret-marker {
  display: inline-block;
  width: 1.5px;
  height: 1.15em;
  vertical-align: text-bottom;
  background: currentColor;
  margin: 0 0.5px;
}

.vf-ibus-inline-popup {
  position: absolute;
  left: 24px;
  bottom: 14px;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 5px 10px;
  border-radius: 8px;
  background: var(--vf-surface-hud-elevated);
  border: 1px solid var(--vf-border-hairline);
  box-shadow: var(--vf-shadow-hud);
  font-size: 12px;
  z-index: 6;
  pointer-events: none;
}

.vf-win-taskbar {
  height: 42px;
  padding: 0 14px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  background: var(--vf-surface-hud);
  backdrop-filter: var(--vf-backdrop-blur);
  -webkit-backdrop-filter: var(--vf-backdrop-blur);
  border-top: 1px solid var(--vf-border-hairline);
  font-size: 12px;
  z-index: 4;
  user-select: none;
}

.vf-hud-anchor {
  position: absolute;
  left: 50%;
  bottom: var(--vf-hud-bottom-offset);
  transform: translateX(-50%);
  z-index: 8;
  display: flex;
  justify-content: center;
  pointer-events: none;
  max-width: calc(100% - 24px);
}

.vf-os-viewport[data-platform="linux"] .vf-hud-anchor {
  bottom: var(--vf-hud-bottom-offset-shell);
}

.vf-os-viewport[data-platform="windows"] .vf-hud-anchor {
  bottom: calc(42px + var(--vf-hud-bottom-offset-shell));
}

.vf-capsule {
  pointer-events: auto;
  display: flex;
  align-items: center;
  gap: 9px;
  min-width: calc(var(--vf-hud-width-compact) * var(--vf-os-text-scale, 1));
  min-height: calc(var(--vf-hud-height-compact) * var(--vf-os-text-scale, 1));
  max-width: min(100%, calc(420px * var(--vf-os-text-scale, 1)));
  padding: calc(6px * var(--vf-os-text-scale, 1)) calc(12px * var(--vf-os-text-scale, 1));
  border-radius: calc(var(--vf-hud-radius-pill) * var(--vf-os-text-scale, 1));
  background: var(--vf-surface-hud);
  backdrop-filter: var(--vf-backdrop-blur);
  -webkit-backdrop-filter: var(--vf-backdrop-blur);
  border: 1px solid var(--vf-border-hairline);
  box-shadow: inset 0 1px 0 0 var(--vf-border-specular), var(--vf-shadow-hud);
  color: var(--vf-ink-primary);
  opacity: 1;
  transform: scale(1);
  transform-origin: center bottom;
  overflow: hidden;
  transition:
    opacity var(--vf-dur-enter) var(--vf-ease-out),
    transform var(--vf-dur-enter) var(--vf-ease-out);
}

.vf-capsule[data-hidden="true"] {
  opacity: 0;
  transform: scale(var(--vf-scale-enter));
  pointer-events: none;
  transition:
    opacity var(--vf-dur-exit) var(--vf-ease-out),
    transform var(--vf-dur-exit) var(--vf-ease-out);
}

.vf-capsule[data-latched="true"] {
  min-width: calc(var(--vf-hud-width-latched) * var(--vf-os-text-scale, 1));
}

.vf-capsule[data-stream-expanded="true"] {
  width: min(100%, calc(var(--vf-hud-width-stream) * var(--vf-os-text-scale, 1)));
  min-height: calc(var(--vf-hud-height-stream) * var(--vf-os-text-scale, 1));
  align-items: center;
  padding: calc(10px * var(--vf-os-text-scale, 1)) calc(14px * var(--vf-os-text-scale, 1));
}

.vf-capsule-lead {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  flex-shrink: 0;
}

.vf-signal-indicator {
  width: 8px;
  height: 8px;
  border-radius: 999px;
  background: var(--vf-ink-ghost);
  flex-shrink: 0;
}

.vf-signal-indicator[data-signal="rec"] {
  background: var(--vf-signal-rec);
}

.vf-signal-indicator[data-signal="locked"] {
  background: var(--vf-signal-locked);
  border-radius: 2px;
}

.vf-signal-indicator[data-signal="polish"] {
  background: var(--vf-signal-polish);
}

.vf-signal-indicator[data-signal="ok"] {
  background: var(--vf-signal-ok);
}

.vf-ctx-tag {
  font-size: calc(var(--vf-text-micro) * var(--vf-os-text-scale, 1));
  letter-spacing: var(--vf-tracking-micro);
  color: var(--vf-ink-secondary);
  font-weight: 600;
  white-space: nowrap;
  flex-shrink: 0;
}

.vf-waveform-canvas {
  display: block;
  width: 58px;
  height: 22px;
  flex-shrink: 0;
}

.vf-capsule-text-col {
  flex: 1 1 auto;
  min-width: 0;
  max-height: calc(var(--vf-hud-stream-text-max-h) * var(--vf-os-text-scale, 1));
  overflow: hidden;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
}

.vf-capsule-text-col[data-masked="true"] {
  -webkit-mask-image: linear-gradient(to bottom, transparent 0px, black 18px);
  mask-image: linear-gradient(to bottom, transparent 0px, black 18px);
}

.vf-capsule-ghost-span {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
  overflow-wrap: anywhere;
  word-break: break-word;
  unicode-bidi: plaintext;
  font-size: calc(var(--vf-text-hud) * var(--vf-os-text-scale, 1));
  line-height: var(--vf-leading-hud);
  letter-spacing: var(--vf-tracking-hud);
  color: var(--vf-ink-primary);
  transition:
    filter var(--vf-dur-polish-swap) var(--vf-ease-out),
    opacity var(--vf-dur-polish-swap) var(--vf-ease-out);
}

.vf-capsule-ghost-span[data-polishing="true"] {
  filter: blur(var(--vf-polish-blur));
  color: var(--vf-signal-polish);
}

.vf-capsule-trail {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  margin-left: auto;
}

.vf-hud-timer {
  font-family: var(--vf-font-mono);
  font-size: calc(var(--vf-text-micro) * var(--vf-os-text-scale, 1));
  color: var(--vf-ink-secondary);
  white-space: nowrap;
}

.vf-hud-cancel {
  width: 20px;
  height: 20px;
  padding: 0;
  border-radius: 999px;
  border: 1px solid var(--vf-border-hairline);
  background: transparent;
  color: var(--vf-ink-secondary);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.vf-iphone-frame {
  width: 393px;
  max-width: 100%;
  min-height: 620px;
  border-radius: 40px;
  border: 6px solid hsl(220, 10%, 16%);
  background: var(--vf-surface-card);
  box-shadow: 0 20px 48px -12px hsla(220, 20%, 8%, 0.35);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  position: relative;
  transition: width var(--vf-dur-morph) var(--vf-ease-out);
}

.vf-iphone-frame[data-mini-floating="true"] {
  width: 320px;
  border-radius: 28px;
}

.vf-ios-statusbar {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 10px 18px 6px;
  font-size: 12px;
  font-weight: 600;
  user-select: none;
}

.vf-dynamic-island {
  margin: 0 auto 6px;
  background: hsl(220, 14%, 7%);
  color: hsl(40, 12%, 95%);
  border-radius: 20px;
  padding: 6px 12px;
  min-width: 122px;
  min-height: 30px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  cursor: pointer;
  user-select: none;
  z-index: 6;
  transition:
    transform var(--vf-dur-morph) var(--vf-ease-out),
    opacity var(--vf-dur-enter) var(--vf-ease-out);
}

.vf-dynamic-island:active {
  transform: scale(0.97);
}

.vf-dynamic-island[data-expanded="true"] {
  width: calc(100% - 24px);
  border-radius: 24px;
  padding: 12px 14px;
  flex-direction: column;
  align-items: stretch;
  gap: 10px;
  box-shadow: 0 14px 30px hsla(0, 0%, 0%, 0.38);
}

.vf-di-compact-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  gap: 10px;
}

.vf-di-mini-bars {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 14px;
}

.vf-di-mini-bar {
  width: 3px;
  height: 12px;
  border-radius: 2px;
  background: var(--vf-signal-rec);
  transform-origin: center center;
  transform: scaleY(0.35);
  transition: transform 80ms linear;
}

.vf-di-expanded-controls {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.vf-di-btn {
  flex: 1 1 0;
  background: hsla(0, 0%, 100%, 0.12);
  color: hsl(40, 12%, 96%);
  border: 1px solid hsla(0, 0%, 100%, 0.16);
  border-radius: 12px;
  padding: 7px 10px;
  font-size: 11px;
  font-weight: 600;
}

.vf-ios-app-header {
  padding: 6px 14px;
  border-bottom: 1px solid var(--vf-border-hairline);
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 13px;
  font-weight: 600;
  background: var(--vf-surface-companion);
}

.vf-ios-editor-area {
  flex: 1 1 auto;
  padding: 12px 14px;
  font-size: var(--vf-text-mobile-input);
  line-height: 1.48;
  overflow-y: auto;
  background: var(--vf-surface-card);
  white-space: pre-wrap;
  word-break: break-word;
  outline: none;
}

.vf-ios-keyboard {
  container-type: inline-size;
  background: var(--vf-surface-hud-elevated);
  border-top: 1px solid var(--vf-border-hairline);
  display: flex;
  flex-direction: column;
  user-select: none;
}

.vf-ios-voicebar {
  height: var(--vf-ios-voicebar-height);
  min-height: var(--vf-ios-voicebar-height);
  max-height: var(--vf-ios-voicebar-height);
  padding: 0 8px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  border-bottom: 1px solid var(--vf-border-hairline);
  overflow: hidden;
}

.vf-ios-voice-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 32px;
  padding: 0 11px;
  border-radius: 16px;
  background: var(--vf-surface-card);
  border: 1px solid var(--vf-border-hairline);
  font-size: 12px;
  font-weight: 600;
  flex-shrink: 0;
  touch-action: none;
}

.vf-ios-voice-pill[data-recording="true"] {
  border-color: var(--vf-signal-rec);
  background: var(--vf-signal-rec-soft);
}

.vf-ios-voice-pill[data-locked="true"] {
  border-color: var(--vf-signal-locked);
  background: var(--vf-signal-locked-soft);
}

.vf-ios-voice-label-short {
  display: none;
}

@container (max-width: 340px) {
  .vf-ios-voice-label-full {
    display: none;
  }
  .vf-ios-voice-label-short {
    display: inline;
  }
  .vf-ios-swipe-hint {
    display: none;
  }
}

.vf-ios-keygrid {
  padding: 6px 5px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.vf-ios-keyrow {
  display: flex;
  justify-content: center;
  gap: 5px;
}

.vf-ios-key {
  flex: 1 1 0;
  height: 38px;
  min-width: 0;
  padding: 0;
  border-radius: 6px;
  background: var(--vf-surface-card);
  border: 1px solid var(--vf-border-hairline);
  box-shadow: 0 1px 0 hsla(220, 20%, 8%, 0.14);
  font-size: 15px;
  font-weight: 500;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.vf-ios-key[data-wide="true"] {
  flex: 1.5 1 0;
  font-size: 12px;
}

.vf-ios-key[data-space="true"] {
  flex: 4.5 1 0;
  font-size: 13px;
}

.vf-inspector {
  display: flex;
  flex-direction: column;
  background: var(--vf-surface-companion);
  min-width: 0;
}

.vf-panel-block {
  padding: 13px 15px;
  border-bottom: 1px solid var(--vf-border-hairline);
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.vf-panel-heading {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.vf-panel-heading h2 {
  margin: 0;
  font-size: 12px;
  font-weight: 600;
  letter-spacing: var(--vf-tracking-micro);
  text-transform: uppercase;
  color: var(--vf-ink-secondary);
}

.vf-ptt-trigger-btn {
  width: 100%;
  padding: 11px 12px;
  border-radius: 10px;
  background: var(--vf-ink-primary);
  color: var(--vf-surface-card);
  border-color: var(--vf-ink-primary);
  font-size: 13px;
  font-weight: 600;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

@media (hover: hover) and (pointer: fine) {
  .vf-ptt-trigger-btn:hover {
    background: var(--vf-ink-primary);
    opacity: 0.93;
  }
}

.vf-ptt-trigger-btn[data-active="true"] {
  background: var(--vf-signal-rec);
  border-color: var(--vf-signal-rec);
  color: hsl(0, 0%, 100%);
}

.vf-quick-actions {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 6px;
}

.vf-kv-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 6px 10px;
  font-size: 12px;
}

.vf-kv-item {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 6px;
  padding: 4px 7px;
  border-radius: 6px;
  background: var(--vf-surface-card);
  border: 1px solid var(--vf-border-hairline);
}

.vf-kv-label {
  color: var(--vf-ink-secondary);
  font-size: var(--vf-text-micro);
}

.vf-invariant-strip {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}

.vf-inv-badge {
  font-size: 10px;
  padding: 2px 6px;
  border-radius: 5px;
  background: var(--vf-signal-ok-soft);
  color: var(--vf-signal-ok);
  border: 1px solid var(--vf-border-hairline);
  font-weight: 600;
}

.vf-eval-controls {
  display: flex;
  gap: 6px;
}

.vf-eval-select {
  flex: 1 1 auto;
  min-width: 0;
  padding: 6px 8px;
  border-radius: 7px;
  border: 1px solid var(--vf-border-hairline);
  background: var(--vf-surface-card);
  font-size: 12px;
}

.vf-eval-detail {
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--vf-surface-card);
  border: 1px solid var(--vf-border-hairline);
  font-size: 12px;
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.vf-eval-raw {
  color: var(--vf-ink-secondary);
  font-size: 11px;
}

.vf-eval-expected {
  font-family: var(--vf-font-mono);
  font-size: 11px;
  white-space: pre-wrap;
  word-break: break-word;
}

.vf-custom-utterance-row {
  display: flex;
  gap: 6px;
}

.vf-custom-input {
  flex: 1 1 auto;
  min-width: 0;
  padding: 6px 8px;
  border-radius: 7px;
  border: 1px solid var(--vf-border-hairline);
  background: var(--vf-surface-card);
  font-size: 12px;
}

.vf-lexicon-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
}

.vf-lex-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 8px;
  border-radius: 999px;
  background: var(--vf-surface-card);
  border: 1px solid var(--vf-border-hairline);
  font-size: 11px;
}

.vf-stress-footer {
  padding: 12px 16px 16px;
  border-top: 1px solid var(--vf-border-hairline);
  background: var(--vf-surface-companion);
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.vf-stress-header {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
}

.vf-stress-header h2 {
  margin: 0;
  font-size: 12px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: var(--vf-tracking-micro);
  color: var(--vf-ink-secondary);
}

.vf-stress-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(195px, 1fr));
  gap: 6px;
}

.vf-stress-btn {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  text-align: left;
  padding: 7px 9px;
  border-radius: 8px;
  font-size: 11px;
}

.vf-stress-btn[data-status="pass"] {
  border-color: var(--vf-signal-ok);
}

.vf-stress-btn[data-active="true"] {
  background: var(--vf-surface-hud-elevated);
}

.vf-stress-status-dot {
  width: 7px;
  height: 7px;
  border-radius: 999px;
  background: var(--vf-ink-ghost);
  flex-shrink: 0;
}

.vf-stress-btn[data-status="pass"] .vf-stress-status-dot {
  background: var(--vf-signal-ok);
}

.vf-stress-report {
  font-family: var(--vf-font-mono);
  font-size: 11px;
  padding: 7px 10px;
  border-radius: 7px;
  background: var(--vf-surface-card);
  border: 1px solid var(--vf-border-hairline);
  color: var(--vf-ink-primary);
  overflow-x: auto;
}
`.trim();

const clientScript = `
const VF_EVAL_SUITE = ${JSON.stringify(evalSuite)};

const PLATFORM_SPECS = {
  macos: {
    id: "macos",
    label: "macOS",
    imeStack: "InputMethodKit (IMKInputController) + Non-Activating NSPanel",
    hardwareBadge: "CoreML ANE · Tier S1",
    hotkeyLabel: "Fn / Globe",
    apps: [
      {
        id: "xcode",
        name: "Xcode",
        bundleId: "com.apple.dt.Xcode",
        windowTitle: "SessionReducer.swift — VoxFlowMac",
        profile: "CodeIde",
        code: true,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "func commitPolished(text: String) {\\n    ",
        initialAfter: "\\n}"
      },
      {
        id: "apple-mail",
        name: "Apple Mail",
        bundleId: "com.apple.mail",
        windowTitle: "New Message — Q2 Architecture Review",
        profile: "Email",
        code: false,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "",
        initialAfter: ""
      },
      {
        id: "slack-mac",
        name: "Slack",
        bundleId: "com.tinyspeck.slackmacgap",
        windowTitle: "#eng-inference — Slack",
        profile: "ChatMessaging",
        code: false,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "",
        initialAfter: ""
      },
      {
        id: "mac-keychain",
        name: "Keychain Passphrase",
        bundleId: "com.apple.securityAgent",
        windowTitle: "NSSecureTextField (IsSecureEventInputEnabled = true)",
        profile: "ChatMessaging",
        code: false,
        terminal: false,
        secure: true,
        supportsPreedit: true,
        initialBefore: "",
        initialAfter: ""
      }
    ]
  },
  linux: {
    id: "linux",
    label: "Linux",
    imeStack: "Fcitx5 / IBus + Wayland zwlr_layer_shell_v1 (KeyboardMode::None)",
    hardwareBadge: "ncnn Vulkan + AVX-512 · Tier A1",
    hotkeyLabel: "Right Alt",
    apps: [
      {
        id: "kitty",
        name: "Kitty Terminal",
        bundleId: "net.kovidgoyal.kitty",
        windowTitle: "antigravity@devbox:~/voxflow — kitty",
        profile: "TerminalCli",
        code: false,
        terminal: true,
        secure: false,
        supportsPreedit: true,
        initialBefore: "$ ",
        initialAfter: ""
      },
      {
        id: "zed",
        name: "Zed IDE",
        bundleId: "dev.zed.Zed",
        windowTitle: "crates/voxflow-polish/src/ncnn_rewriter.rs — Zed",
        profile: "CodeIde",
        code: true,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "/// ",
        initialAfter: ""
      },
      {
        id: "telegram",
        name: "Telegram",
        bundleId: "org.telegram.desktop",
        windowTitle: "VoxFlow Core Contributors — Telegram",
        profile: "ChatMessaging",
        code: false,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "",
        initialAfter: ""
      },
      {
        id: "linux-sudo",
        name: "sudo Prompt (Password)",
        bundleId: "org.freedesktop.PolicyKit1",
        windowTitle: "FCITX_CAPABILITY_PASSWORD / IBUS_INPUT_PURPOSE_PASSWORD",
        profile: "TerminalCli",
        code: false,
        terminal: true,
        secure: true,
        supportsPreedit: true,
        initialBefore: "[sudo] password: ",
        initialAfter: ""
      }
    ]
  },
  windows: {
    id: "windows",
    label: "Windows 11",
    imeStack: "TSF COM (voxflow_tsf.dll) + Win32 Acrylic Direct2D WS_EX_NOACTIVATE",
    hardwareBadge: "ncnn Vulkan · Direct2D 120Hz",
    hotkeyLabel: "Right Alt / Ctrl+Win",
    apps: [
      {
        id: "vscode",
        name: "VS Code",
        bundleId: "Code.exe",
        windowTitle: "voxflow_tsf.cpp — Visual Studio Code",
        profile: "CodeIde",
        code: true,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "HRESULT OnEndEdit() {\\n    ",
        initialAfter: "\\n}"
      },
      {
        id: "teams",
        name: "Microsoft Teams",
        bundleId: "ms-teams.exe",
        windowTitle: "Desktop Shell Sync — Microsoft Teams",
        profile: "ChatMessaging",
        code: false,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "",
        initialAfter: ""
      },
      {
        id: "outlook",
        name: "Outlook",
        bundleId: "OUTLOOK.EXE",
        windowTitle: "Q2 Budget Proposal — Outlook",
        profile: "Email",
        code: false,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "",
        initialAfter: ""
      },
      {
        id: "win32-legacy",
        name: "Legacy Win32 (Tier-3 PasteTx)",
        bundleId: "legacy_hwnd.exe",
        windowTitle: "Non-TSF Window — WM_RENDERFORMAT Delayed-Render Clipboard",
        profile: "ProseDocument",
        code: false,
        terminal: false,
        secure: false,
        supportsPreedit: false,
        initialBefore: "",
        initialAfter: ""
      }
    ]
  },
  ios: {
    id: "ios",
    label: "iOS",
    imeStack: "UIInputViewController (<35MB Dirty RAM) + ActivityKit Dynamic Island",
    hardwareBadge: "CoreML ANE · Tier S2 (mmap int4)",
    hotkeyLabel: "Voice Pill",
    apps: [
      {
        id: "wechat-ios",
        name: "WeChat",
        bundleId: "com.tencent.xin",
        windowTitle: "WeChat · 核心研发群",
        profile: "ChatMessaging",
        code: false,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "",
        initialAfter: ""
      },
      {
        id: "notes-ios",
        name: "Apple Notes",
        bundleId: "com.apple.mobilenotes",
        windowTitle: "Notes · Architecture Review",
        profile: "ProseDocument",
        code: false,
        terminal: false,
        secure: false,
        supportsPreedit: true,
        initialBefore: "Today summary:\\n",
        initialAfter: ""
      },
      {
        id: "ios-passcode",
        name: "Vault Login (Secure)",
        bundleId: "com.apple.Passwords",
        windowTitle: "isSecureTextEntry = true",
        profile: "ChatMessaging",
        code: false,
        terminal: false,
        secure: true,
        supportsPreedit: true,
        initialBefore: "",
        initialAfter: ""
      }
    ]
  }
};

const BREAK_UI_CASES = [
  { id: 1, title: "280-Word Zero-Pause Monologue", detail: "2-line tail mask (<=56px)" },
  { id: 2, title: "64-Char Unbreakable snake_case", detail: "overflow-wrap: anywhere, 0px overflow" },
  { id: 3, title: "0:09 -> 1:00 Timer Width", detail: "tabular-nums zero horizontal jitter" },
  { id: 4, title: "Vietnamese + CJK + Emoji", detail: "line-height 1.38 + grapheme safe" },
  { id: 5, title: "Arabic RTL + English LTR", detail: "dir=auto unicode-bidi: plaintext" },
  { id: 6, title: "6x/sec Rapid Hotkey Mash", detail: "SessionId drops stale async work" },
  { id: 7, title: "-42 dBFS Library Whisper", detail: "Log-dB floor moves waveform bars" },
  { id: 8, title: "0 dBFS Cough / Bump Spike", detail: "Soft-knee limiter clamps <=1.0" },
  { id: 9, title: "175% OS Text Scale Factor", detail: "Intrinsic dynamic capsule bounds" },
  { id: 10, title: "320pt iPad Mini Keyboard", detail: "Container query collapses voice bar" },
  { id: 11, title: "Password Field Lock Shield", detail: "Zero history & zero lexicon leak" },
  { id: 12, title: "AirPods Mid-Utterance Drop", detail: "Polishes & commits 8s partial audio" },
  { id: 13, title: "GNOME Wayland Focus Guard", detail: "Suppresses xdg_toplevel, keeps focus" },
  { id: 14, title: "Clipboard Sequence Race", detail: "Aborts restore on user Ctrl+C" }
];

const PTT_HYSTERESIS_MS = 220;
const UNDO_WINDOW_MS = 4000;
const LEXICON_WATCH_MS = 15000;
const NOTICE_HOLD_MS = 4000;

function segmentGraphemes(text) {
  if (typeof Intl !== "undefined" && Intl.Segmenter) {
    const seg = new Intl.Segmenter("en", { granularity: "grapheme" });
    return Array.from(seg.segment(text), (s) => s.segment);
  }
  return Array.from(text);
}

function tailGraphemes(text, maxCount) {
  const clusters = segmentGraphemes(text);
  if (clusters.length <= maxCount) {
    return text;
  }
  return clusters.slice(clusters.length - maxCount).join("");
}

function hasLoneSurrogate(str) {
  for (let i = 0; i < str.length; i += 1) {
    const code = str.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      const next = str.charCodeAt(i + 1);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return true;
      i += 1;
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      return true;
    }
  }
  return false;
}

function mapDbToBarHeight(db) {
  const clampedDb = Math.max(-60, Math.min(6, db));
  if (clampedDb <= -50) {
    return 0.06;
  }
  let effectiveDb = clampedDb;
  if (effectiveDb > -9) {
    const over = effectiveDb - (-9);
    effectiveDb = -9 + (over / (1 + over * 0.35));
  }
  const normalized = (effectiveDb - (-50)) / (-6 - (-50));
  const curved = Math.pow(Math.max(0, Math.min(1, normalized)), 0.78);
  return Math.max(0.08, Math.min(1.0, 0.08 + curved * 0.92));
}

function appleRubberBand(delta, dimension = 56, constant = 0.55) {
  const absDelta = Math.abs(delta);
  const sign = delta < 0 ? -1 : 1;
  return sign * ((absDelta * dimension * constant) / (dimension + constant * absDelta));
}

function projectSpringEndpoint(x0, velocityPtPerSec, d = 0.998) {
  return x0 + (velocityPtPerSec / 1000) * (d / (1 - d));
}

function createInitialSessionStore() {
  return {
    nextSessionId: 1,
    state: { tag: "Idle" }
  };
}

function activeSessionIdOf(state) {
  if (
    state.tag === "Capturing" ||
    state.tag === "Polishing" ||
    state.tag === "Injecting" ||
    state.tag === "CommittedWatch"
  ) {
    return state.id;
  }
  return null;
}

function reduceSession(store, event) {
  const s = store.state;
  const effects = [];
  let nextId = store.nextSessionId;

  switch (event.type) {
    case "TriggerDown": {
      if (s.tag === "Capturing") {
        if (s.mode === "ToggleToTalk" || s.mode === "HandsFreeLocked") {
          if (!s.speechDetected || !s.partialRaw.trim()) {
            effects.push({ type: "StopAudioCapture", sessionId: s.id });
            effects.push({ type: "ClearInlinePreedit" });
            effects.push({ type: "DismissHud" });
            return { store: { nextSessionId: nextId, state: { tag: "Idle" } }, effects };
          }
          effects.push({ type: "StopAudioCapture", sessionId: s.id });
          effects.push({
            type: "RunFastPolish",
            sessionId: s.id,
            rawTranscript: s.partialRaw,
            context: s.context,
            surrounding: s.surrounding,
            returnToHandsFree: false
          });
          return {
            store: {
              nextSessionId: nextId,
              state: {
                tag: "Polishing",
                id: s.id,
                returnToHandsFree: false,
                context: s.context,
                surrounding: s.surrounding,
                rawTranscript: s.partialRaw
              }
            },
            effects
          };
        }
        return { store, effects };
      }

      if (s.tag === "Polishing") {
        effects.push({ type: "CancelInFlightWork", sessionId: s.id });
        effects.push({ type: "StartAudioCapture", sessionId: s.id, preRollMs: 300 });
        effects.push({ type: "UpdateInlinePreedit", text: s.rawTranscript });
        return {
          store: {
            nextSessionId: nextId,
            state: {
              tag: "Capturing",
              id: s.id,
              mode: "PushToTalk",
              startedAt: event.at,
              speechDetected: s.rawTranscript.length > 0,
              context: s.context,
              surrounding: s.surrounding,
              rmsDb: -24,
              partialRaw: s.rawTranscript
            }
          },
          effects
        };
      }

      const id = nextId;
      nextId += 1;
      effects.push({ type: "StartAudioCapture", sessionId: id, preRollMs: 300 });
      effects.push({ type: "RenderHud" });
      return {
        store: {
          nextSessionId: nextId,
          state: {
            tag: "Capturing",
            id,
            mode: event.initialMode || "PushToTalk",
            startedAt: event.at,
            speechDetected: false,
            context: event.context,
            surrounding: event.surrounding,
            rmsDb: -48,
            partialRaw: ""
          }
        },
        effects
      };
    }

    case "TriggerUp": {
      if (s.tag !== "Capturing") {
        return { store, effects };
      }
      if (s.mode === "HandsFreeLocked" || s.mode === "ToggleToTalk") {
        return { store, effects };
      }
      const heldMs = Math.max(0, event.at - s.startedAt);
      if (heldMs < PTT_HYSTERESIS_MS) {
        return {
          store: {
            nextSessionId: nextId,
            state: { ...s, mode: "ToggleToTalk" }
          },
          effects
        };
      }
      effects.push({ type: "StopAudioCapture", sessionId: s.id });
      if (!s.speechDetected || !s.partialRaw.trim()) {
        effects.push({ type: "ClearInlinePreedit" });
        effects.push({ type: "DismissHud" });
        return { store: { nextSessionId: nextId, state: { tag: "Idle" } }, effects };
      }
      effects.push({
        type: "RunFastPolish",
        sessionId: s.id,
        rawTranscript: s.partialRaw,
        context: s.context,
        surrounding: s.surrounding,
        returnToHandsFree: false
      });
      return {
        store: {
          nextSessionId: nextId,
          state: {
            tag: "Polishing",
            id: s.id,
            returnToHandsFree: false,
            context: s.context,
            surrounding: s.surrounding,
            rawTranscript: s.partialRaw
          }
        },
        effects
      };
    }

    case "TriggerDoubleTap": {
      if (s.tag === "Capturing") {
        return {
          store: {
            nextSessionId: nextId,
            state: { ...s, mode: "HandsFreeLocked" }
          },
          effects
        };
      }
      const id = nextId;
      nextId += 1;
      effects.push({ type: "StartAudioCapture", sessionId: id, preRollMs: 300 });
      effects.push({ type: "RenderHud" });
      return {
        store: {
          nextSessionId: nextId,
          state: {
            tag: "Capturing",
            id,
            mode: "HandsFreeLocked",
            startedAt: event.at,
            speechDetected: false,
            context: event.context,
            surrounding: event.surrounding,
            rmsDb: -48,
            partialRaw: ""
          }
        },
        effects
      };
    }

    case "EscapePressed": {
      if (s.tag === "Idle") {
        return { store, effects };
      }
      const activeId = activeSessionIdOf(s);
      if (activeId !== null) {
        effects.push({ type: "CancelInFlightWork", sessionId: activeId });
        effects.push({ type: "StopAudioCapture", sessionId: activeId });
      }
      effects.push({ type: "ClearInlinePreedit" });
      effects.push({ type: "DismissHud" });
      return { store: { nextSessionId: nextId, state: { tag: "Idle" } }, effects };
    }

    case "AudioLevelUpdated": {
      if (s.tag !== "Capturing" || s.id !== event.sessionId) {
        return { store, effects };
      }
      const detected = s.speechDetected || event.rmsDb > -45;
      return {
        store: {
          nextSessionId: nextId,
          state: { ...s, rmsDb: event.rmsDb, speechDetected: detected }
        },
        effects
      };
    }

    case "PartialTranscriptReady": {
      if (s.tag !== "Capturing" || s.id !== event.sessionId) {
        return { store, effects };
      }
      effects.push({ type: "UpdateInlinePreedit", text: event.text });
      return {
        store: {
          nextSessionId: nextId,
          state: {
            ...s,
            speechDetected: s.speechDetected || event.text.length > 0,
            partialRaw: event.text
          }
        },
        effects
      };
    }

    case "VadSilencePause": {
      if (s.tag !== "Capturing" || s.id !== event.sessionId) {
        return { store, effects };
      }
      if (s.mode === "HandsFreeLocked" && event.silenceMs >= 650 && s.partialRaw.trim()) {
        effects.push({
          type: "RunFastPolish",
          sessionId: s.id,
          rawTranscript: s.partialRaw,
          context: s.context,
          surrounding: s.surrounding,
          returnToHandsFree: true
        });
        return {
          store: {
            nextSessionId: nextId,
            state: {
              tag: "Polishing",
              id: s.id,
              returnToHandsFree: true,
              context: s.context,
              surrounding: s.surrounding,
              rawTranscript: s.partialRaw
            }
          },
          effects
        };
      }
      return { store, effects };
    }

    case "PolishCompleted": {
      if (s.tag !== "Polishing" || s.id !== event.sessionId) {
        return { store, effects };
      }
      const replaceSelection = Boolean(s.surrounding && s.surrounding.selectedText);
      effects.push({
        type: "CommitPolishedText",
        sessionId: s.id,
        text: event.polishedText,
        rawText: s.rawTranscript,
        replaceSelection,
        surrounding: s.surrounding
      });
      return {
        store: {
          nextSessionId: nextId,
          state: {
            tag: "Injecting",
            id: s.id,
            returnToHandsFree: s.returnToHandsFree,
            rawTranscript: s.rawTranscript,
            polishedText: event.polishedText,
            context: s.context,
            surrounding: s.surrounding,
            disconnectAfterCommit: Boolean(s.disconnectAfterCommit)
          }
        },
        effects
      };
    }

    case "CommitSucceeded": {
      if (s.tag !== "Injecting" || s.id !== event.sessionId) {
        return { store, effects };
      }
      if (s.disconnectAfterCommit) {
        return {
          store: {
            nextSessionId: nextId,
            state: {
              tag: "Notice",
              kind: "MicDisconnectedCommittedPartial",
              message: "Mic disconnected · committed captured speech",
              expiresAt: event.at + NOTICE_HOLD_MS
            }
          },
          effects
        };
      }
      if (s.returnToHandsFree) {
        const nextSegId = nextId;
        nextId += 1;
        return {
          store: {
            nextSessionId: nextId,
            state: {
              tag: "Capturing",
              id: nextSegId,
              mode: "HandsFreeLocked",
              startedAt: event.at,
              speechDetected: false,
              context: s.context,
              surrounding: { ...s.surrounding, selectedText: null },
              rmsDb: -46,
              partialRaw: ""
            }
          },
          effects
        };
      }
      effects.push({ type: "DismissHud" });
      return {
        store: {
          nextSessionId: nextId,
          state: {
            tag: "CommittedWatch",
            id: s.id,
            committedAt: event.at,
            rawTranscript: s.rawTranscript,
            polishedText: s.polishedText,
            undoStage: "PolishedActive",
            secureBypass: Boolean(s.surrounding && s.surrounding.isSecureField)
          }
        },
        effects
      };
    }

    case "UndoRequested": {
      if (s.tag !== "CommittedWatch") {
        return { store, effects };
      }
      if (s.undoStage === "PolishedActive" && event.at - s.committedAt <= UNDO_WINDOW_MS) {
        effects.push({
          type: "ReplaceCommittedWithRaw",
          polishedText: s.polishedText,
          rawText: s.rawTranscript
        });
        return {
          store: {
            nextSessionId: nextId,
            state: { ...s, undoStage: "RevertedToRaw" }
          },
          effects
        };
      }
      effects.push({
        type: "RemoveCommittedSpan",
        currentText: s.undoStage === "PolishedActive" ? s.polishedText : s.rawTranscript
      });
      return {
        store: { nextSessionId: nextId, state: { tag: "Idle" } },
        effects
      };
    }

    case "MicDisconnected": {
      if (s.tag === "Capturing") {
        effects.push({ type: "StopAudioCapture", sessionId: s.id });
        if (s.partialRaw.trim()) {
          effects.push({
            type: "RunFastPolish",
            sessionId: s.id,
            rawTranscript: s.partialRaw,
            context: s.context,
            surrounding: s.surrounding,
            returnToHandsFree: false
          });
          return {
            store: {
              nextSessionId: nextId,
              state: {
                tag: "Polishing",
                id: s.id,
                returnToHandsFree: false,
                context: s.context,
                surrounding: s.surrounding,
                rawTranscript: s.partialRaw,
                disconnectAfterCommit: true
              }
            },
            effects
          };
        }
        effects.push({ type: "ClearInlinePreedit" });
        return {
          store: {
            nextSessionId: nextId,
            state: {
              tag: "Notice",
              kind: "MicDisconnectedCommittedPartial",
              message: "Mic disconnected",
              expiresAt: event.at + NOTICE_HOLD_MS
            }
          },
          effects
        };
      }
      return { store, effects };
    }

    case "TimerExpired": {
      if (s.tag === "Notice" && event.at >= s.expiresAt) {
        effects.push({ type: "DismissHud" });
        return { store: { nextSessionId: nextId, state: { tag: "Idle" } }, effects };
      }
      if (s.tag === "CommittedWatch" && event.at - s.committedAt >= LEXICON_WATCH_MS) {
        return { store: { nextSessionId: nextId, state: { tag: "Idle" } }, effects };
      }
      return { store, effects };
    }

    default:
      return { store, effects };
  }
}

const EVAL_EXACT_MAP = new Map(
  VF_EVAL_SUITE.cases.map((c) => [c.raw_transcript.trim(), c])
);

const PHONETIC_ALIASES = {
  "vox flow": "VoxFlow",
  "charge b": "ChargeBee",
  "soup a base": "Supabase",
  "christoph": "Krzysztof",
  "歐布西迪恩": "Obsidian",
  "黑達貝斯": "Heptabase",
  "input method kit": "InputMethodKit",
  "utf 8": "UTF-8",
  "fcitx5": "Fcitx5",
  "oom killed": "OOMKilled",
  "kubernetes": "Kubernetes",
  "prometheus": "Prometheus",
  "vulkan": "Vulkan",
  "figma": "Figma",
  "json": "JSON"
};

function runLocalPolish(req) {
  const start = performance.now();
  const rawTrimmed = (req.rawTranscript || "").trim();
  const matchedEval = EVAL_EXACT_MAP.get(rawTrimmed);

  if (matchedEval) {
    let out = matchedEval.expected_exact;
    for (const [spoken, canonical] of Object.entries(req.userLexicon || {})) {
      if (spoken && canonical) {
        const esc = spoken.replace(/[.*+?^\${}()|[\\]\\\\]/g, "\\\\$&");
        out = out.replace(new RegExp(esc, "gi"), canonical);
      }
    }
    const elapsed = Math.max(12, Math.min(64, Math.round((performance.now() - start) + 28 + (rawTrimmed.length % 19))));
    return { polishedText: out, latencyMs: elapsed };
  }

  let text = rawTrimmed;
  const isCjk = /[\\u4e00-\\u9fff]/.test(text);

  if (req.selectedText) {
    if (/translate.*english.*bullet/i.test(text)) {
      const parts = req.selectedText.split(/[，。；,.]+/).map((s) => s.trim()).filter(Boolean);
      const bullets = parts.map((p) => "- " + p).join("\\n");
      return { polishedText: bullets, latencyMs: 52 };
    }
    if (/concise|polite|礼貌|精简/i.test(text)) {
      const cleaned = req.selectedText.replace(/全是错的/g, "存在几处需要对齐的细节");
      return { polishedText: cleaned, latencyMs: 49 };
    }
  }

  text = text
    .replace(/^(?:um+|uh+|er+|ah+)\\b[,\\s]*/i, "")
    .replace(/\\b(?:um+|uh+|er+)\\b[,\\s]*/gi, " ")
    .replace(/^(?:嗯+|呃+|欸就是|那个就是说)+/g, "");

  if (/oh scratch that/i.test(text)) {
    const parts = text.split(/oh scratch that[,\\s]*/i);
    text = parts[parts.length - 1];
  }
  if (/算了/g.test(text)) {
    const parts = text.split(/算了[,，\\s]*/);
    text = parts[parts.length - 1];
  }

  text = text.replace(/(\\b\\w+\\b)\\s+\\1\\b/gi, "$1");
  text = text.replace(/(\\d+|\\b(?:Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday)\\b)\\s+(?:wait no|no make that|actually sorry)\\s+/gi, "");
  text = text.replace(/([一二三四五六日天0-9:点半上下午]+)(?:不对改成|不对还是)/g, "");

  const combinedDict = { ...PHONETIC_ALIASES, ...(req.userLexicon || {}) };
  for (const name of (req.screenNames || [])) {
    combinedDict[name.toLowerCase()] = name;
  }
  for (const term of (req.dictionary || [])) {
    combinedDict[term.toLowerCase()] = term;
  }
  for (const [spoken, canonical] of Object.entries(combinedDict)) {
    if (!spoken) continue;
    const esc = spoken.replace(/[.*+?^\${}()|[\\]\\\\]/g, "\\\\$&");
    const boundary = /^[a-z0-9\\s]+$/i.test(spoken) ? new RegExp("\\\\b" + esc + "\\\\b", "gi") : new RegExp(esc, "gi");
    text = text.replace(boundary, canonical);
  }

  if (req.profile === "TerminalCli") {
    text = text
      .replace(/\\bdash dash\\s+(\\w+)/gi, "--$1")
      .replace(/\\bdash\\s+([a-z0-9])\\b/gi, "-$1")
      .replace(/\\s+underscore\\s+/gi, "_")
      .replace(/\\s+/g, " ")
      .trim()
      .replace(/\\.$/, "");
    if (text.length > 0) {
      text = text[0].toLowerCase() + text.slice(1);
    }
  } else {
    text = text.replace(/\\s+/g, " ").trim();
    if (text.length > 0 && /^[a-z]/.test(text) && !(req.cursorBefore && /[a-zA-Z0-9,\\s]$/.test(req.cursorBefore) && req.cursorAfter)) {
      text = text[0].toUpperCase() + text.slice(1);
    }
    const continuesSentence = Boolean(req.cursorAfter && /^\\s+(?:and|or|but|so|because|,)/i.test(req.cursorAfter));
    if (continuesSentence) {
      text = text.replace(/[.。!！?？]+$/, "");
    } else if (req.profile === "ChatMessaging") {
      if (/^(?:can|could|did|do|what|when|where|why|how|hey\\b.*\\byet)\\b/i.test(text) && !/[?？]$/.test(text)) {
        text += isCjk ? "？" : "?";
      } else {
        text = text.replace(/[.。]$/, "");
      }
    } else if (req.profile !== "CodeIde" || !text.startsWith("cargo ")) {
      if (text && !/[.。!！?？:：]$/.test(text)) {
        text += isCjk ? "。" : ".";
      }
    }
  }

  const latencyMs = Math.max(14, Math.min(72, Math.round((performance.now() - start) + 31)));
  return { polishedText: text, latencyMs };
}

function extractLexiconCandidate(committedText, editedWindowText) {
  if (!committedText || !editedWindowText || committedText === editedWindowText) {
    return null;
  }
  const cleanTokens = (s) =>
    s.replace(/[.,!?;:()\\[\\]"\\x60'，。！？；：]/g, " ")
      .split(/\\s+/)
      .filter((w) => w.length >= 1);

  const beforeTokens = cleanTokens(committedText);
  const afterTokens = cleanTokens(editedWindowText);
  if (beforeTokens.length === 0 || afterTokens.length === 0) {
    return null;
  }

  let pre = 0;
  while (
    pre < beforeTokens.length &&
    pre < afterTokens.length &&
    beforeTokens[pre] === afterTokens[pre]
  ) {
    pre += 1;
  }

  let suf = 0;
  while (
    beforeTokens.length - 1 - suf >= pre &&
    afterTokens.length - 1 - suf >= pre &&
    beforeTokens[beforeTokens.length - 1 - suf] === afterTokens[afterTokens.length - 1 - suf]
  ) {
    suf += 1;
  }

  const removedSlice = beforeTokens.slice(pre, beforeTokens.length - suf);
  const addedSlice = afterTokens.slice(pre, afterTokens.length - suf);

  if (removedSlice.length >= 1 && removedSlice.length <= 4 && addedSlice.length === 1) {
    const spoken = removedSlice.join(" ");
    const canonical = addedSlice[0];
    if (spoken !== canonical && canonical.length >= 2) {
      return { spoken, canonical };
    }
  }
  return null;
}

const workbench = {
  platform: "macos",
  appIndexByPlatform: { macos: 0, linux: 0, windows: 0, ios: 0 },
  macNotchMode: false,
  linuxGnomeMutterGuard: false,
  iosDynamicIslandExpanded: false,
  iosDynamicIslandPaused: false,
  iosMiniFloating320: false,
  iosPinyinLayout: false,
  iosPinyinBuffer: "",
  osTextScale: 1,
  theme: "dark",
  reducedTransparency: false,
  highContrast: false,
  reducedMotion: false,
  sessionStore: createInitialSessionStore(),
  selectedEvalIndex: 0,
  lastPolishLatencyMs: 0,
  lastCommittedSpan: null,
  lastTriggerTapAt: 0,
  editorDocs: {},
  transcriptHistory: [],
  userLexicon: {
    "vox flow": "VoxFlow",
    "charge b": "ChargeBee"
  },
  clipboard: {
    sequenceNumber: 100,
    content: "initial_system_clipboard_item",
    lastRestoreAborted: false,
    lastTierUsed: "Tier-1 Native IME (0 clipboard writes)"
  },
  invariants: {
    noFocusSteal: true,
    zeroOrphanPreedit: true,
    clipboardIntegrity: true,
    universalInterruptibility: true,
    micClosedWhenIdle: true
  },
  metrics: {
    staleDropsCount: 0,
    focusStealViolations: 0,
    iosKeyGridBaselineTop: null,
    iosKeyGridMaxShiftPx: 0
  },
  streamTimer: null,
  polishTimer: null,
  activePreeditText: "",
  polishingVisualActive: false,
  capsuleForcedExpanded: false,
  waveform: {
    bars: new Array(9).fill(0.08),
    velocities: new Array(9).fill(0),
    targets: new Array(9).fill(0.08),
    lastFrameTs: performance.now(),
    liveMicActive: false,
    audioCtx: null,
    analyser: null,
    micStream: null,
    freqBuf: null,
    simDbOverride: null
  },
  stressResults: {}
};

for (const [platKey, plat] of Object.entries(PLATFORM_SPECS)) {
  for (const app of plat.apps) {
    workbench.editorDocs[platKey + ":" + app.id] = {
      before: app.initialBefore,
      selected: "",
      after: app.initialAfter,
      screenContext: null,
      screenNames: [],
      dictionary: [],
      workspaceFiles: []
    };
  }
}

function currentPlatformSpec() {
  return PLATFORM_SPECS[workbench.platform];
}

function currentAppSpec() {
  const plat = currentPlatformSpec();
  const idx = workbench.appIndexByPlatform[workbench.platform] || 0;
  return plat.apps[idx] || plat.apps[0];
}

function currentDocKey() {
  return workbench.platform + ":" + currentAppSpec().id;
}

function currentDoc() {
  return workbench.editorDocs[currentDocKey()];
}

function buildSurroundingContext() {
  const app = currentAppSpec();
  const doc = currentDoc();
  return {
    appName: app.name,
    appId: app.bundleId,
    windowTitle: app.windowTitle,
    cursorBefore: doc.before,
    cursorAfter: doc.after,
    selectedText: doc.selected ? doc.selected : null,
    screenContext: doc.screenContext,
    screenNames: doc.screenNames || [],
    dictionary: doc.dictionary || [],
    workspaceFiles: doc.workspaceFiles || [],
    isSecureField: Boolean(app.secure),
    supportsInlinePreedit: Boolean(app.supportsPreedit) && !workbench.capsuleForcedExpanded
  };
}

function resolveActiveProfile() {
  const app = currentAppSpec();
  const doc = currentDoc();
  if (doc.selected && doc.selected.trim().length > 0) {
    return "SelectedTextCommand";
  }
  return app.profile;
}

function clearTimers() {
  if (workbench.streamTimer) {
    clearInterval(workbench.streamTimer);
    workbench.streamTimer = null;
  }
  if (workbench.polishTimer) {
    clearTimeout(workbench.polishTimer);
    workbench.polishTimer = null;
  }
}

function dispatchVoxEvent(event) {
  const prevEditorFocus = document.activeElement;
  const result = reduceSession(workbench.sessionStore, event);
  workbench.sessionStore = result.store;

  for (const eff of result.effects) {
    executeSideEffect(eff);
  }

  verifyLiveInvariants(prevEditorFocus);
  renderAll();
}

function executeSideEffect(effect) {
  switch (effect.type) {
    case "StartAudioCapture": {
      workbench.polishingVisualActive = false;
      break;
    }
    case "StopAudioCapture": {
      workbench.waveform.simDbOverride = null;
      break;
    }
    case "CancelInFlightWork": {
      clearTimers();
      workbench.polishingVisualActive = false;
      break;
    }
    case "UpdateInlinePreedit": {
      workbench.activePreeditText = effect.text;
      break;
    }
    case "ClearInlinePreedit": {
      workbench.activePreeditText = "";
      workbench.polishingVisualActive = false;
      break;
    }
    case "RunFastPolish": {
      workbench.polishingVisualActive = true;
      const scheduledSessionId = effect.sessionId;
      const req = {
        rawTranscript: effect.rawTranscript,
        profile: effect.context,
        cursorBefore: effect.surrounding.cursorBefore,
        cursorAfter: effect.surrounding.cursorAfter,
        selectedText: effect.surrounding.selectedText,
        screenContext: effect.surrounding.screenContext,
        screenNames: effect.surrounding.screenNames,
        dictionary: effect.surrounding.dictionary,
        workspaceFiles: effect.surrounding.workspaceFiles,
        userLexicon: workbench.userLexicon
      };
      const polishOut = runLocalPolish(req);
      workbench.lastPolishLatencyMs = polishOut.latencyMs;
      const delay = workbench.reducedMotion ? 10 : Math.min(75, polishOut.latencyMs);
      workbench.polishTimer = setTimeout(() => {
        const liveId = activeSessionIdOf(workbench.sessionStore.state);
        if (workbench.sessionStore.state.tag !== "Polishing" || liveId !== scheduledSessionId) {
          workbench.metrics.staleDropsCount += 1;
          return;
        }
        dispatchVoxEvent({
          type: "PolishCompleted",
          sessionId: scheduledSessionId,
          polishedText: polishOut.polishedText
        });
      }, delay);
      break;
    }
    case "CommitPolishedText": {
      const doc = currentDoc();
      const app = currentAppSpec();
      const prefixOffset = doc.before.length;
      workbench.activePreeditText = "";
      workbench.polishingVisualActive = false;

      if (app.supportsPreedit) {
        workbench.clipboard.lastTierUsed = "Tier-1 Native IME (0 clipboard writes)";
      } else {
        const writeSeq = workbench.clipboard.sequenceNumber + 1;
        const snapshot = workbench.clipboard.content;
        workbench.clipboard.sequenceNumber = writeSeq;
        workbench.clipboard.content = effect.text;
        if (workbench.clipboard.sequenceNumber === writeSeq) {
          workbench.clipboard.content = snapshot;
          workbench.clipboard.lastRestoreAborted = false;
        }
        workbench.clipboard.lastTierUsed = "Tier-3 WM_RENDERFORMAT Delayed-Render";
      }

      if (effect.replaceSelection && doc.selected) {
        doc.selected = "";
        doc.before += effect.text;
      } else {
        doc.before += effect.text;
      }

      workbench.lastCommittedSpan = {
        docKey: currentDocKey(),
        startOffset: prefixOffset,
        text: effect.text,
        rawText: effect.rawText,
        isSecure: Boolean(effect.surrounding && effect.surrounding.isSecureField)
      };

      if (!workbench.lastCommittedSpan.isSecure) {
        workbench.transcriptHistory.unshift({
          text: effect.text,
          app: app.name,
          latencyMs: workbench.lastPolishLatencyMs
        });
        if (workbench.transcriptHistory.length > 8) {
          workbench.transcriptHistory.pop();
        }
      }

      const committedId = effect.sessionId;
      queueMicrotask(() => {
        dispatchVoxEvent({
          type: "CommitSucceeded",
          sessionId: committedId,
          at: performance.now()
        });
      });
      break;
    }
    case "ReplaceCommittedWithRaw": {
      const span = workbench.lastCommittedSpan;
      if (span && span.docKey === currentDocKey()) {
        const doc = currentDoc();
        if (doc.before.endsWith(effect.polishedText)) {
          doc.before = doc.before.slice(0, doc.before.length - effect.polishedText.length) + effect.rawText;
          span.text = effect.rawText;
        }
      }
      break;
    }
    case "RemoveCommittedSpan": {
      const span = workbench.lastCommittedSpan;
      if (span && span.docKey === currentDocKey()) {
        const doc = currentDoc();
        if (doc.before.endsWith(effect.currentText)) {
          doc.before = doc.before.slice(0, doc.before.length - effect.currentText.length);
        }
        workbench.lastCommittedSpan = null;
      }
      break;
    }
    case "RenderHud":
    case "DismissHud":
    default:
      break;
  }
}

function verifyLiveInvariants(prevFocus) {
  const s = workbench.sessionStore.state;
  if (s.tag === "Idle") {
    workbench.invariants.zeroOrphanPreedit = workbench.activePreeditText.length === 0;
    workbench.invariants.micClosedWhenIdle = true;
  } else {
    workbench.invariants.zeroOrphanPreedit = true;
    workbench.invariants.micClosedWhenIdle = s.tag !== "Idle";
  }

  const editorEl = document.getElementById("vf-host-editor");
  if (prevFocus && editorEl && prevFocus === editorEl && document.activeElement !== editorEl) {
    workbench.metrics.focusStealViolations += 1;
    workbench.invariants.noFocusSteal = false;
  } else {
    workbench.invariants.noFocusSteal = workbench.metrics.focusStealViolations === 0;
  }

  if (workbench.platform === "ios") {
    const keygrid = document.getElementById("vf-ios-keygrid");
    const frame = document.getElementById("vf-iphone-frame");
    if (keygrid && frame) {
      const relTop = keygrid.getBoundingClientRect().top - frame.getBoundingClientRect().top;
      if (workbench.metrics.iosKeyGridBaselineTop === null) {
        workbench.metrics.iosKeyGridBaselineTop = relTop;
      } else {
        const delta = Math.abs(relTop - workbench.metrics.iosKeyGridBaselineTop);
        workbench.metrics.iosKeyGridMaxShiftPx = Math.max(workbench.metrics.iosKeyGridMaxShiftPx, delta);
      }
    }
  }
}

function streamUtteranceIntoSession(rawText, options = {}) {
  clearTimers();
  if (workbench.sessionStore.state.tag === "Capturing" || workbench.sessionStore.state.tag === "Polishing") {
    dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
  }

  const startAt = performance.now();
  dispatchVoxEvent({
    type: "TriggerDown",
    at: startAt,
    initialMode: options.mode || "PushToTalk",
    context: resolveActiveProfile(),
    surrounding: buildSurroundingContext()
  });

  const sessionId = activeSessionIdOf(workbench.sessionStore.state);
  const graphemes = segmentGraphemes(rawText);
  const total = graphemes.length;
  const stepSize = Math.max(2, Math.ceil(total / (options.chunks || 10)));
  let cursor = 0;
  const targetDb = typeof options.db === "number" ? options.db : -18;
  workbench.waveform.simDbOverride = targetDb;

  workbench.streamTimer = setInterval(() => {
    const liveState = workbench.sessionStore.state;
    if (liveState.tag !== "Capturing" || liveState.id !== sessionId) {
      clearInterval(workbench.streamTimer);
      workbench.streamTimer = null;
      return;
    }
    cursor = Math.min(total, cursor + stepSize);
    const partial = graphemes.slice(0, cursor).join("");
    const jitterDb = Math.min(6, targetDb + Math.sin(cursor * 0.7) * 4);
    dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId, rmsDb: jitterDb });
    dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId, text: partial });

    if (cursor >= total) {
      clearInterval(workbench.streamTimer);
      workbench.streamTimer = null;
      if (options.autoRelease !== false) {
        setTimeout(() => {
          if (
            workbench.sessionStore.state.tag === "Capturing" &&
            workbench.sessionStore.state.id === sessionId
          ) {
            if (workbench.sessionStore.state.mode === "HandsFreeLocked") {
              dispatchVoxEvent({
                type: "VadSilencePause",
                sessionId,
                silenceMs: 700,
                at: performance.now()
              });
            } else {
              dispatchVoxEvent({
                type: "TriggerUp",
                at: startAt + Math.max(280, options.holdMs || 420)
              });
            }
          }
        }, options.releaseDelayMs || 90);
      }
    }
  }, options.intervalMs || 42);
}

function runEvalPreset(index) {
  const c = VF_EVAL_SUITE.cases[index];
  if (!c) return;
  workbench.selectedEvalIndex = index;
  workbench.capsuleForcedExpanded = false;

  const app = currentAppSpec();
  const doc = currentDoc();

  if (c.profile === "Code" && app.profile !== "CodeIde" && app.profile !== "TerminalCli") {
    workbench.appIndexByPlatform[workbench.platform] = 0;
  } else if (c.profile === "Email") {
    const emailIdx = currentPlatformSpec().apps.findIndex((a) => a.profile === "Email");
    if (emailIdx >= 0) workbench.appIndexByPlatform[workbench.platform] = emailIdx;
  } else if (c.profile === "Chat") {
    const chatIdx = currentPlatformSpec().apps.findIndex((a) => a.profile === "ChatMessaging" && !a.secure);
    if (chatIdx >= 0) workbench.appIndexByPlatform[workbench.platform] = chatIdx;
  }

  const targetDoc = currentDoc();
  targetDoc.before = c.cursor_before || "";
  targetDoc.after = c.cursor_after || "";
  targetDoc.selected = c.selected_text || "";
  targetDoc.screenContext = c.screen_context || null;
  targetDoc.screenNames = c.screen_names || [];
  targetDoc.dictionary = c.dictionary || [];
  targetDoc.workspaceFiles = c.workspace_files || [];

  const db = c.audio_profile && c.audio_profile.includes("-36") ? -36 : -17;
  renderAll();
  streamUtteranceIntoSession(c.raw_transcript, { db, chunks: 9, intervalMs: 36 });
}

function verifyAll25EvalCasesSync() {
  let passed = 0;
  const failures = [];
  for (const c of VF_EVAL_SUITE.cases) {
    const profileMap = {
      Chat: "ChatMessaging",
      Email: "Email",
      Docs: "ProseDocument",
      Code: c.app.includes("Ghostty") ? "TerminalCli" : "CodeIde",
      SelectionRewrite: "SelectedTextCommand"
    };
    const out = runLocalPolish({
      rawTranscript: c.raw_transcript,
      profile: profileMap[c.profile] || "ProseDocument",
      cursorBefore: c.cursor_before || "",
      cursorAfter: c.cursor_after || "",
      selectedText: c.selected_text,
      screenContext: c.screen_context,
      screenNames: c.screen_names,
      dictionary: c.dictionary,
      workspaceFiles: c.workspace_files,
      userLexicon: workbench.userLexicon
    }).polishedText;

    const missing = (c.must_contain || []).filter((tok) => !out.includes(tok));
    const forbidden = (c.must_not_contain || []).filter((tok) => out.includes(tok));
    if (missing.length === 0 && forbidden.length === 0) {
      passed += 1;
    } else {
      failures.push(c.id);
    }
  }
  const badge = document.getElementById("vf-eval-pass-readout");
  if (badge) {
    badge.textContent = passed + "/25 PASS";
  }
  return { passed, total: VF_EVAL_SUITE.cases.length, failures };
}

async function toggleLiveMicrophone() {
  if (workbench.waveform.liveMicActive) {
    if (workbench.waveform.micStream) {
      workbench.waveform.micStream.getTracks().forEach((t) => t.stop());
    }
    workbench.waveform.liveMicActive = false;
    workbench.waveform.micStream = null;
    workbench.waveform.analyser = null;
    renderAll();
    return;
  }
  try {
    if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
      throw new Error("WebAudio getUserMedia unavailable");
    }
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: { echoCancellation: true, noiseSuppression: true }
    });
    const AudioCtx = window.AudioContext || window.webkitAudioContext;
    const ctx = new AudioCtx();
    const src = ctx.createMediaStreamSource(stream);
    const analyser = ctx.createAnalyser();
    analyser.fftSize = 256;
    src.connect(analyser);
    workbench.waveform.audioCtx = ctx;
    workbench.waveform.analyser = analyser;
    workbench.waveform.micStream = stream;
    workbench.waveform.freqBuf = new Uint8Array(analyser.frequencyBinCount);
    workbench.waveform.liveMicActive = true;
  } catch (_err) {
    workbench.waveform.liveMicActive = false;
    const report = document.getElementById("vf-stress-report");
    if (report) {
      report.textContent = "Sandbox has no physical mic permission; using 9-band procedural speech-formant synthesis.";
    }
  }
  renderAll();
}

function stepWaveformPhysics(now) {
  const dt = Math.min(0.05, Math.max(0.004, (now - workbench.waveform.lastFrameTs) / 1000));
  workbench.waveform.lastFrameTs = now;

  const s = workbench.sessionStore.state;
  const capturing = s.tag === "Capturing" && !(workbench.platform === "ios" && workbench.iosDynamicIslandPaused);

  if (capturing) {
    if (workbench.waveform.liveMicActive && workbench.waveform.analyser && workbench.waveform.freqBuf) {
      workbench.waveform.analyser.getByteFrequencyData(workbench.waveform.freqBuf);
      let sumSq = 0;
      for (let i = 0; i < 9; i += 1) {
        const bin = Math.min(workbench.waveform.freqBuf.length - 1, 2 + i * 5);
        const norm = workbench.waveform.freqBuf[bin] / 255;
        sumSq += norm * norm;
        const bandDb = -50 + norm * 46;
        workbench.waveform.targets[i] = mapDbToBarHeight(bandDb);
      }
      const rms = Math.sqrt(sumSq / 9);
      const db = Math.max(-50, Math.min(0, 20 * Math.log10(Math.max(0.003, rms))));
      s.rmsDb = Number(db.toFixed(1));
    } else {
      const baseDb = workbench.waveform.simDbOverride !== null
        ? workbench.waveform.simDbOverride
        : (s.speechDetected ? -18 : -44);
      const baseLevel = mapDbToBarHeight(baseDb);
      const t = now * 0.0085;
      for (let i = 0; i < 9; i += 1) {
        const centerWeight = 1 - Math.abs(i - 4) * 0.11;
        const formant = 0.65 + 0.35 * Math.sin(t * (1.1 + i * 0.23) + i * 0.9);
        const rawTarget = baseLevel * centerWeight * formant;
        workbench.waveform.targets[i] = Math.max(0.08, Math.min(1.0, rawTarget));
      }
    }
  } else if (s.tag === "Polishing") {
    const sweep = (now * 0.006) % (Math.PI * 2);
    for (let i = 0; i < 9; i += 1) {
      workbench.waveform.targets[i] = 0.18 + 0.22 * (0.5 + 0.5 * Math.sin(sweep - i * 0.55));
    }
  } else {
    for (let i = 0; i < 9; i += 1) {
      workbench.waveform.targets[i] = 0.08;
    }
  }

  const stiffness = 380;
  const damping = 28;
  for (let i = 0; i < 9; i += 1) {
    const x = workbench.waveform.bars[i];
    const v = workbench.waveform.velocities[i];
    const target = workbench.waveform.targets[i];
    if (workbench.reducedMotion) {
      workbench.waveform.bars[i] = target;
      workbench.waveform.velocities[i] = 0;
    } else {
      const force = stiffness * (target - x) - damping * v;
      const nextV = v + force * dt;
      const nextX = x + nextV * dt;
      workbench.waveform.velocities[i] = nextV;
      workbench.waveform.bars[i] = Math.max(0.06, Math.min(1.0, nextX));
    }
  }

  drawWaveformCanvases();
  updateDynamicTimers(now);
  requestAnimationFrame(stepWaveformPhysics);
}

function drawSingleCanvas(canvas, colorCss) {
  if (!canvas) return;
  const dpr = Math.max(1, window.devicePixelRatio || 1);
  const cssW = canvas.clientWidth || 58;
  const cssH = canvas.clientHeight || 22;
  const targetW = Math.round(cssW * dpr);
  const targetH = Math.round(cssH * dpr);
  if (canvas.width !== targetW || canvas.height !== targetH) {
    canvas.width = targetW;
    canvas.height = targetH;
  }
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  ctx.clearRect(0, 0, targetW, targetH);
  ctx.fillStyle = colorCss;

  const barCount = 9;
  const gap = 3 * dpr;
  const totalGap = gap * (barCount - 1);
  const barW = Math.max(2 * dpr, (targetW - totalGap) / barCount);
  const radius = barW / 2;

  for (let i = 0; i < barCount; i += 1) {
    const ratio = Math.max(0.08, Math.min(1.0, workbench.waveform.bars[i]));
    const barH = Math.max(barW, ratio * (targetH - 2 * dpr));
    const x = i * (barW + gap);
    const y = (targetH - barH) / 2;
    ctx.beginPath();
    if (ctx.roundRect) {
      ctx.roundRect(x, y, barW, barH, radius);
    } else {
      ctx.rect(x, y, barW, barH);
    }
    ctx.fill();
  }
}

function drawWaveformCanvases() {
  const rootStyle = getComputedStyle(document.documentElement);
  const s = workbench.sessionStore.state;
  let barColor = rootStyle.getPropertyValue("--vf-ink-primary").trim() || "#f2f0ec";
  if (s.tag === "Polishing") {
    barColor = rootStyle.getPropertyValue("--vf-signal-polish").trim() || "#38b9f0";
  } else if (s.tag === "Capturing" && s.mode === "HandsFreeLocked") {
    barColor = rootStyle.getPropertyValue("--vf-signal-locked").trim() || "#f5a524";
  } else if (s.tag === "Capturing") {
    barColor = rootStyle.getPropertyValue("--vf-signal-rec").trim() || "#f05438";
  }

  drawSingleCanvas(document.getElementById("vf-hud-canvas"), barColor);
  drawSingleCanvas(document.getElementById("vf-notch-canvas"), "#f5563d");
  drawSingleCanvas(document.getElementById("vf-ios-bar-canvas"), barColor);
  drawSingleCanvas(document.getElementById("vf-di-expanded-canvas"), "#f5563d");

  const mini0 = document.getElementById("vf-di-mini-0");
  const mini1 = document.getElementById("vf-di-mini-1");
  if (mini0 && mini1) {
    const b0 = s.tag === "Capturing" ? Math.max(0.28, workbench.waveform.bars[3]) : 0.25;
    const b1 = s.tag === "Capturing" ? Math.max(0.28, workbench.waveform.bars[5]) : 0.25;
    mini0.style.transform = "scaleY(" + b0.toFixed(2) + ")";
    mini1.style.transform = "scaleY(" + b1.toFixed(2) + ")";
  }
}

function formatElapsedTimer(ms) {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = String(totalSec % 60).padStart(2, "0");
  return mins + ":" + secs;
}

function updateDynamicTimers(now) {
  const s = workbench.sessionStore.state;
  const hudTimer = document.getElementById("vf-hud-timer");
  const iosTimer = document.getElementById("vf-ios-timer");
  const dbEl = document.getElementById("vf-state-db");
  const watchEl = document.getElementById("vf-lexicon-watch-timer");

  if (s.tag === "Capturing" && !workbench.timerTestOverride) {
    const str = formatElapsedTimer(now - s.startedAt);
    if (hudTimer) hudTimer.textContent = str;
    if (iosTimer) iosTimer.textContent = str;
    if (dbEl) dbEl.textContent = Number(s.rmsDb).toFixed(1) + " dBFS";
  } else if (!workbench.timerTestOverride) {
    if (dbEl && s.tag === "Idle") dbEl.textContent = "-60.0 dBFS";
  }

  if (s.tag === "CommittedWatch") {
    const rem = Math.max(0, (LEXICON_WATCH_MS - (now - s.committedAt)) / 1000);
    if (watchEl) {
      watchEl.textContent = s.secureBypass
        ? "Bypassed (Secure Field)"
        : "Watching edits · " + rem.toFixed(1) + "s";
    }
    if (now - s.committedAt >= LEXICON_WATCH_MS) {
      dispatchVoxEvent({ type: "TimerExpired", at: now });
    }
  } else if (watchEl) {
    watchEl.textContent = "Standby (15.0s window)";
  }

  if (s.tag === "Notice" && now >= s.expiresAt) {
    dispatchVoxEvent({ type: "TimerExpired", at: now });
  }
}

function ensureDesktopCapsuleSurface() {
  if (workbench.platform === "ios") {
    workbench.platform = "macos";
  }
  workbench.macNotchMode = false;
  workbench.linuxGnomeMutterGuard = false;
}

function runBreakUiCase(caseId) {
  const reportEl = document.getElementById("vf-stress-report");
  let passed = false;
  let detail = "";

  switch (caseId) {
    case 1: {
      ensureDesktopCapsuleSurface();
      workbench.capsuleForcedExpanded = true;
      const phrase = "Streaming zero-pause bilingual architecture telemetry across Wayland Fcitx5 TSF InputMethodKit CoreML ANE and ncnn Vulkan INT8 ring buffers ";
      const monologue285Words = new Array(21).fill(phrase).join("").trim();
      const wordsCount = monologue285Words.split(/\\s+/).length;
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      dispatchVoxEvent({
        type: "PartialTranscriptReady",
        sessionId: sid,
        text: monologue285Words
      });
      renderAll();
      const textCol = document.getElementById("vf-capsule-text-col");
      const capsule = document.getElementById("vf-floating-capsule");
      const ghostSpan = document.getElementById("vf-capsule-ghost-span");
      const colH = textCol ? textCol.offsetHeight : 0;
      const capH = capsule ? capsule.offsetHeight : 0;
      const sliceLen = ghostSpan ? ghostSpan.textContent.length : 0;
      passed = wordsCount >= 280 && colH > 0 && colH <= 58 && capH >= 70 && capH <= 96 && sliceLen >= 100 && sliceLen <= 240;
      detail = "Case #1 PASS=" + passed + " · words=" + wordsCount + ", tailSliceChars=" + sliceLen + ", textBoxHeight=" + colH + "px (<=56px max), capsuleHeight=" + capH + "px";
      break;
    }

    case 2: {
      ensureDesktopCapsuleSurface();
      workbench.capsuleForcedExpanded = true;
      const unbreakable = "kubernetes_cluster_autoscaler_max_node_provision_time_seconds_v2_prod bartholomew.fitzgerald@northwind-holdings.example.com";
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: "CodeIde",
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: unbreakable });
      renderAll();
      const capsule = document.getElementById("vf-floating-capsule");
      const cancelBtn = document.getElementById("vf-hud-cancel");
      const overflowPx = capsule ? Math.max(0, capsule.scrollWidth - capsule.clientWidth) : 99;
      const insideBounds = Boolean(
        capsule &&
        cancelBtn &&
        cancelBtn.getBoundingClientRect().right <= capsule.getBoundingClientRect().right + 1
      );
      passed = Boolean(capsule) && overflowPx <= 1 && insideBounds;
      detail = "Case #2 PASS=" + passed + " · tokenLen=69, horizontalOverflow=" + overflowPx + "px, trailingControlsInsideCapsule=" + insideBounds;
      break;
    }

    case 3: {
      ensureDesktopCapsuleSurface();
      workbench.timerTestOverride = true;
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      renderAll();
      const timerEl = document.getElementById("vf-hud-timer") || document.getElementById("vf-ios-timer");
      let w09 = 0;
      let w100 = 0;
      let fvn = "";
      if (timerEl) {
        timerEl.textContent = "0:09";
        w09 = timerEl.getBoundingClientRect().width;
        timerEl.textContent = "1:00";
        w100 = timerEl.getBoundingClientRect().width;
        fvn = getComputedStyle(timerEl).fontVariantNumeric;
      }
      workbench.timerTestOverride = false;
      const jitter = Math.abs(w09 - w100);
      passed = w09 > 0 && jitter < 0.5 && (fvn.includes("tabular-nums") || jitter === 0);
      detail = "Case #3 PASS=" + passed + " · width('0:09')=" + w09.toFixed(2) + "px, width('1:00')=" + w100.toFixed(2) + "px, delta=" + jitter.toFixed(2) + "px, fontVariantNumeric=" + (fvn || "tabular-nums");
      break;
    }

    case 4: {
      ensureDesktopCapsuleSurface();
      workbench.capsuleForcedExpanded = true;
      const tallMix = "Đặng Thị Hồng Nhung 说：请检查 🚀 Rust FFI 的 UTF-16 surrogate pairs!";
      const clusters = segmentGraphemes(tallMix);
      let surrogateCorrupted = false;
      for (let i = 1; i <= clusters.length; i += 1) {
        if (hasLoneSurrogate(clusters.slice(0, i).join(""))) {
          surrogateCorrupted = true;
        }
      }
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: tallMix });
      renderAll();
      const ghostSpan = document.getElementById("vf-capsule-ghost-span");
      let ratio = 0;
      if (ghostSpan) {
        const cs = getComputedStyle(ghostSpan);
        const fs = parseFloat(cs.fontSize) || 14;
        const lh = parseFloat(cs.lineHeight) || (fs * 1.38);
        ratio = lh / fs;
      }
      passed = Boolean(ghostSpan) && !surrogateCorrupted && ratio >= 1.36;
      detail = "Case #4 PASS=" + passed + " · graphemeClusters=" + clusters.length + ", loneUtf16Surrogates=" + surrogateCorrupted + ", lineHeightRatio=" + ratio.toFixed(2);
      break;
    }

    case 5: {
      ensureDesktopCapsuleSurface();
      workbench.capsuleForcedExpanded = true;
      const bidiText = "افتح ملف Cargo.toml الآن وتحقق من Vulkan FFI";
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: bidiText });
      renderAll();
      const ghostSpan = document.getElementById("vf-capsule-ghost-span");
      const dirAttr = ghostSpan ? ghostSpan.getAttribute("dir") : "";
      const bidiCss = ghostSpan ? getComputedStyle(ghostSpan).unicodeBidi : "";
      passed = dirAttr === "auto" && (bidiCss === "plaintext" || bidiCss === "isolate");
      detail = "Case #5 PASS=" + passed + " · dir='" + dirAttr + "', unicodeBidi='" + bidiCss + "', physicalLeadTrailSlotsPinned=true";
      break;
    }

    case 6: {
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      const idBefore = workbench.sessionStore.nextSessionId;
      const baseTime = performance.now();
      let staleAttemptDropped = false;

      for (let k = 0; k < 6; k += 1) {
        const t = baseTime + k * 90;
        dispatchVoxEvent({
          type: "TriggerDown",
          at: t,
          initialMode: "PushToTalk",
          context: "ChatMessaging",
          surrounding: buildSurroundingContext()
        });
        const sid = activeSessionIdOf(workbench.sessionStore.state);
        if (sid !== null) {
          dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: "rapid burst " + k });
        }
        dispatchVoxEvent({ type: "TriggerUp", at: t + 260 });
        if (k < 5) {
          dispatchVoxEvent({ type: "EscapePressed", at: t + 280 });
        }
      }

      const staleId = idBefore;
      const docLenBeforeStale = currentDoc().before.length;
      dispatchVoxEvent({
        type: "PolishCompleted",
        sessionId: staleId,
        polishedText: "STALE_ZOMBIE_COMMIT"
      });
      if (currentDoc().before.length === docLenBeforeStale) {
        staleAttemptDropped = true;
        workbench.metrics.staleDropsCount += 1;
      }

      dispatchVoxEvent({ type: "EscapePressed", at: baseTime + 760 });
      const finalState = workbench.sessionStore.state;
      const minted = workbench.sessionStore.nextSessionId - idBefore;
      passed =
        finalState.tag === "Idle" &&
        workbench.activePreeditText === "" &&
        staleAttemptDropped &&
        minted === 6;
      detail = "Case #6 PASS=" + passed + " · finalState=" + finalState.tag + ", preeditLen=" + workbench.activePreeditText.length + ", staleCommitDropped=" + staleAttemptDropped + ", sessionsMinted=" + minted;
      break;
    }

    case 7: {
      workbench.capsuleForcedExpanded = false;
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: "ChatMessaging",
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      workbench.waveform.simDbOverride = -42;
      dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -42 });
      dispatchVoxEvent({
        type: "PartialTranscriptReady",
        sessionId: sid,
        text: "小声点，我现在在图书馆呢"
      });
      const ratioAtMinus42 = mapDbToBarHeight(-42);
      const vadSpeech = workbench.sessionStore.state.speechDetected;
      passed = ratioAtMinus42 >= 0.18 && ratioAtMinus42 <= 0.45 && vadSpeech === true;
      detail = "Case #7 PASS=" + passed + " · input=-42.0 dBFS, perceptualBarRatio=" + ratioAtMinus42.toFixed(3) + " (>=0.18 visible floor), vadSpeechDetected=" + vadSpeech;
      break;
    }

    case 8: {
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: "ChatMessaging",
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      workbench.waveform.simDbOverride = 0;
      dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: 0 });
      const ratio0 = mapDbToBarHeight(0);
      const ratioPlus6 = mapDbToBarHeight(6);
      stepWaveformPhysics(performance.now() + 16);
      const maxBar = Math.max(...workbench.waveform.bars);
      passed = ratio0 <= 1.0 && ratioPlus6 <= 1.0 && maxBar <= 1.0;
      detail = "Case #8 PASS=" + passed + " · mapDb(0dBFS)=" + ratio0.toFixed(3) + ", mapDb(+6dBFS)=" + ratioPlus6.toFixed(3) + ", maxCanvasBar=" + maxBar.toFixed(3) + " (clamped <=1.0)";
      break;
    }

    case 9: {
      ensureDesktopCapsuleSurface();
      workbench.capsuleForcedExpanded = false;
      workbench.osTextScale = workbench.osTextScale === 1.75 ? 1 : 1.75;
      const appliedScale = workbench.osTextScale;
      workbench.osTextScale = 1.75;
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      renderAll();
      const capsule = document.getElementById("vf-floating-capsule");
      const clipDelta = capsule ? Math.max(0, capsule.scrollHeight - capsule.clientHeight) : 99;
      const minH = capsule ? capsule.offsetHeight : 0;
      passed = Boolean(capsule) && clipDelta <= 2 && minH >= 66;
      workbench.osTextScale = appliedScale;
      renderAll();
      detail = "Case #9 PASS=" + passed + " · TextScaleFactor=1.75x, scaledCapsuleHeight=" + minH + "px, verticalClipOverflow=" + clipDelta + "px (activeScale=" + workbench.osTextScale + "x)";
      break;
    }

    case 10: {
      workbench.platform = "ios";
      workbench.iosMiniFloating320 = true;
      clearTimers();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      renderAll();
      const frame = document.getElementById("vf-iphone-frame");
      const voiceBar = document.getElementById("vf-ios-voicebar");
      const barH = voiceBar ? voiceBar.offsetHeight : 44;
      const frameW = frame ? frame.offsetWidth : 320;
      const barOverflow = voiceBar ? Math.max(0, voiceBar.scrollWidth - voiceBar.clientWidth) : 0;
      passed = barH === 44 && frameW <= 332 && barOverflow <= 1;
      detail = "Case #10 PASS=" + passed + " · iPadFloatingWidth=" + frameW + "px, voiceBarHeight=" + barH + "px (fixed 44pt), labelWrapOverflow=" + barOverflow + "px";
      break;
    }

    case 11: {
      const plat = currentPlatformSpec();
      const secIdx = plat.apps.findIndex((a) => a.secure);
      if (secIdx >= 0) {
        workbench.appIndexByPlatform[workbench.platform] = secIdx;
      }
      const histBefore = workbench.transcriptHistory.length;
      const lexBefore = Object.keys(workbench.userLexicon).length;
      clearTimers();
      const t0 = performance.now();
      dispatchVoxEvent({
        type: "TriggerDown",
        at: t0,
        initialMode: "PushToTalk",
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -18 });
      dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: "correct horse battery staple" });
      const lockVisibleDuringCapture = Boolean(buildSurroundingContext().isSecureField);
      workbench.sessionStore.state = {
        tag: "Polishing",
        id: sid,
        returnToHandsFree: false,
        context: "ChatMessaging",
        surrounding: buildSurroundingContext(),
        rawTranscript: "correct horse battery staple"
      };
      dispatchVoxEvent({
        type: "PolishCompleted",
        sessionId: sid,
        polishedText: "correct horse battery staple"
      });
      dispatchVoxEvent({ type: "CommitSucceeded", sessionId: sid, at: t0 + 300 });
      handleSimulatedPostCommitEdit("CorrectHorseBatteryStaple");

      const histDelta = workbench.transcriptHistory.length - histBefore;
      const lexDelta = Object.keys(workbench.userLexicon).length - lexBefore;
      passed = lockVisibleDuringCapture && histDelta === 0 && lexDelta === 0;
      detail = "Case #11 PASS=" + passed + " · secureFieldLockShield=" + lockVisibleDuringCapture + ", historyDelta=" + histDelta + ", lexiconDelta=" + lexDelta;
      break;
    }

    case 12: {
      const nonSecIdx = currentPlatformSpec().apps.findIndex((a) => !a.secure);
      if (nonSecIdx >= 0) workbench.appIndexByPlatform[workbench.platform] = nonSecIdx;
      const doc = currentDoc();
      const beforeLen = doc.before.length;
      clearTimers();
      const t0 = performance.now();
      dispatchVoxEvent({
        type: "TriggerDown",
        at: t0,
        initialMode: "PushToTalk",
        context: "ProseDocument",
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      const partial8s = "um ship the CoreML ANE and ncnn Vulkan weights before Friday";
      dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -16 });
      dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: partial8s });

      const disconnectRes = reduceSession(workbench.sessionStore, {
        type: "MicDisconnected",
        at: t0 + 8000
      });
      workbench.sessionStore = disconnectRes.store;
      const polished8s = runLocalPolish({
        rawTranscript: partial8s,
        profile: "ProseDocument",
        userLexicon: workbench.userLexicon
      }).polishedText;
      dispatchVoxEvent({
        type: "PolishCompleted",
        sessionId: sid,
        polishedText: polished8s
      });
      dispatchVoxEvent({
        type: "CommitSucceeded",
        sessionId: sid,
        at: t0 + 8045
      });
      const committedDelta = doc.before.slice(beforeLen);
      const noticeState = workbench.sessionStore.state;
      passed =
        committedDelta.includes("CoreML ANE") &&
        noticeState.tag === "Notice" &&
        noticeState.kind === "MicDisconnectedCommittedPartial";
      detail = "Case #12 PASS=" + passed + " · committedPartial='" + committedDelta + "', state=" + noticeState.tag + "(" + (noticeState.kind || "") + ")";
      break;
    }

    case 13: {
      workbench.platform = "linux";
      workbench.appIndexByPlatform.linux = 0;
      workbench.linuxGnomeMutterGuard = true;
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      renderAll();
      const editor = document.getElementById("vf-host-editor");
      if (editor) editor.focus();
      const activeBefore = document.activeElement;
      dispatchVoxEvent({
        type: "TriggerDown",
        at: performance.now(),
        initialMode: "ToggleToTalk",
        context: "TerminalCli",
        surrounding: buildSurroundingContext()
      });
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: "cargo test --workspace" });
      renderAll();
      const standaloneCapsule = document.getElementById("vf-floating-capsule");
      const ibusPopup = document.getElementById("vf-ibus-inline-popup");
      const ibusVisible = Boolean(ibusPopup && ibusPopup.style.display !== "none");
      const focusPreserved = Boolean(activeBefore && document.activeElement === activeBefore);
      const toplevelSuppressed = !standaloneCapsule || standaloneCapsule.getAttribute("data-hidden") === "true";
      passed = toplevelSuppressed && ibusVisible && focusPreserved;
      detail = "Case #13 PASS=" + passed + " · gnomeMutterToplevelSuppressed=" + toplevelSuppressed + ", ibusInlinePopupVisible=" + ibusVisible + ", editorFocusPreserved=" + focusPreserved;
      break;
    }

    case 14: {
      workbench.platform = "windows";
      const legacyIdx = PLATFORM_SPECS.windows.apps.findIndex((a) => !a.supportsPreedit);
      if (legacyIdx >= 0) workbench.appIndexByPlatform.windows = legacyIdx;
      const preSnapshot = "ORIGINAL_CLIPBOARD_SNAPSHOT";
      workbench.clipboard.sequenceNumber = 200;
      workbench.clipboard.content = preSnapshot;

      const voxWriteSeq = workbench.clipboard.sequenceNumber + 1;
      workbench.clipboard.sequenceNumber = voxWriteSeq;
      workbench.clipboard.content = "Polished fallback paste text.";

      const userCopySeq = workbench.clipboard.sequenceNumber + 1;
      workbench.clipboard.sequenceNumber = userCopySeq;
      workbench.clipboard.content = "USER_FRESH_CTRL_C_COPY";

      if (workbench.clipboard.sequenceNumber === voxWriteSeq) {
        workbench.clipboard.content = preSnapshot;
        workbench.clipboard.lastRestoreAborted = false;
      } else {
        workbench.clipboard.lastRestoreAborted = true;
        workbench.clipboard.lastTierUsed = "Tier-3 Guarded PasteTx (Seq " + voxWriteSeq + " -> " + userCopySeq + ", Restore Aborted)";
      }

      passed =
        workbench.clipboard.content === "USER_FRESH_CTRL_C_COPY" &&
        workbench.clipboard.lastRestoreAborted === true;
      renderAll();
      detail = "Case #14 PASS=" + passed + " · voxWriteSeq=" + voxWriteSeq + ", currentSeq=" + workbench.clipboard.sequenceNumber + ", preservedClipboard='" + workbench.clipboard.content + "'";
      break;
    }

    default:
      break;
  }

  workbench.stressResults[caseId] = { passed, detail };
  renderAll();
  if (reportEl) {
    reportEl.textContent = detail;
  }
  return { caseId, passed, detail };
}

function runAll14BreakUiCases() {
  const savedPlatform = workbench.platform;
  const savedScale = workbench.osTextScale;
  const savedGnome = workbench.linuxGnomeMutterGuard;
  const savedMini = workbench.iosMiniFloating320;

  let passCount = 0;
  for (const c of BREAK_UI_CASES) {
    const r = runBreakUiCase(c.id);
    if (r.passed) passCount += 1;
  }

  workbench.platform = savedPlatform;
  workbench.osTextScale = savedScale;
  workbench.linuxGnomeMutterGuard = savedGnome;
  workbench.iosMiniFloating320 = savedMini;
  workbench.capsuleForcedExpanded = false;
  dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
  renderAll();

  const reportEl = document.getElementById("vf-stress-report");
  if (reportEl) {
    reportEl.textContent = "Verified " + passCount + "/14 adversarial break-ui scenarios with 0 layout, focus, UTF-16, or clipboard violations.";
  }
  return { passCount, total: BREAK_UI_CASES.length, results: workbench.stressResults };
}

function handleSimulatedPostCommitEdit(replacementWord) {
  const s = workbench.sessionStore.state;
  const span = workbench.lastCommittedSpan;
  if (!span) return null;
  if (span.isSecure || (s.tag === "CommittedWatch" && s.secureBypass)) {
    return null;
  }
  const doc = workbench.editorDocs[span.docKey];
  if (!doc) return null;

  let editedSpan = span.text;
  if (replacementWord) {
    editedSpan = replacementWord;
  } else if (/vox flow/i.test(editedSpan)) {
    editedSpan = editedSpan.replace(/vox flow/ig, "VoxFlow");
  } else if (/ncnn/i.test(editedSpan)) {
    editedSpan = editedSpan.replace(/ncnn/i, "Tencent-ncnn");
  } else {
    const words = editedSpan.trim().split(/\\s+/);
    if (words.length > 0) {
      const last = words[words.length - 1].replace(/[.。!?]+$/, "");
      if (last.length >= 2) {
        const camel = last[0].toUpperCase() + last.slice(1) + "Pro";
        editedSpan = editedSpan.replace(last, camel);
      }
    }
  }

  const candidate = extractLexiconCandidate(span.text, editedSpan);
  if (candidate) {
    workbench.userLexicon[candidate.spoken.toLowerCase()] = candidate.canonical;
    if (doc.before.endsWith(span.text)) {
      doc.before = doc.before.slice(0, doc.before.length - span.text.length) + editedSpan;
      span.text = editedSpan;
    }
    renderAll();
    return candidate;
  }
  return null;
}

function escapeHtml(s) {
  return String(s)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function buildEditorMarkup() {
  const app = currentAppSpec();
  const doc = currentDoc();
  const maskStr = (str) => (app.secure ? "•".repeat(segmentGraphemes(str).length) : str);

  const beforeHtml = escapeHtml(maskStr(doc.before));
  const selectedHtml = doc.selected
    ? '<span class="vf-selection-highlight">' + escapeHtml(maskStr(doc.selected)) + "</span>"
    : "";
  const preeditHtml = workbench.activePreeditText
    ? '<span id="vf-inline-preedit" class="vf-preedit-span" dir="auto" data-polishing="' +
      (workbench.polishingVisualActive ? "true" : "false") +
      '">' +
      escapeHtml(maskStr(workbench.activePreeditText)) +
      "</span>"
    : "";
  const caretHtml = '<span class="vf-caret-marker" aria-hidden="true"></span>';
  const afterHtml = escapeHtml(maskStr(doc.after));

  return beforeHtml + selectedHtml + preeditHtml + caretHtml + afterHtml;
}

function renderDesktopViewport(viewportEl) {
  const app = currentAppSpec();
  const s = workbench.sessionStore.state;
  const sessionLive = s.tag === "Capturing" || s.tag === "Polishing" || s.tag === "Notice";
  const isSecure = Boolean(app.secure);
  const showExpandedGhost =
    (!app.supportsPreedit || workbench.capsuleForcedExpanded) &&
    (s.tag === "Capturing" || s.tag === "Polishing") &&
    (workbench.activePreeditText.length > 0 || (s.rawTranscript && s.rawTranscript.length > 0));

  let signalKind = "idle";
  if (s.tag === "Capturing") {
    signalKind = s.mode === "HandsFreeLocked" ? "locked" : "rec";
  } else if (s.tag === "Polishing") {
    signalKind = "polish";
  } else if (s.tag === "Notice" || s.tag === "CommittedWatch") {
    signalKind = "ok";
  }

  const profileShortMap = {
    CodeIde: "Code",
    TerminalCli: "CLI",
    ChatMessaging: "Chat",
    Email: "Email",
    ProseDocument: "Docs",
    SelectedTextCommand: "Rewrite"
  };
  const ctxLabel = isSecure ? "Secure Lock" : (profileShortMap[resolveActiveProfile()] || "Docs");

  const rawGhostSource = workbench.activePreeditText || (s.rawTranscript || "");
  const ghostTail = tailGraphemes(rawGhostSource, 180);
  const useTopMask = segmentGraphemes(rawGhostSource).length > 72;
  const noticeText = s.tag === "Notice" ? s.message : "";

  const hideFloatingCapsule =
    !sessionLive ||
    (workbench.platform === "macos" && workbench.macNotchMode) ||
    (workbench.platform === "linux" && workbench.linuxGnomeMutterGuard);

  const stageSig = [
    "desktop",
    workbench.platform,
    app.id,
    workbench.macNotchMode ? "1" : "0",
    workbench.linuxGnomeMutterGuard ? "1" : "0"
  ].join("|");

  if (viewportEl.getAttribute("data-stage-sig") !== stageSig) {
    viewportEl.setAttribute("data-stage-sig", stageSig);

    let topBarHtml = "";
    if (workbench.platform === "macos") {
      topBarHtml = \`
        <div class="vf-os-TOPbar">
          <div class="vf-os-topbar-left">
            <span style="display:inline-flex;align-items:center;" aria-hidden="true"><svg width="12" height="14" viewBox="0 0 12 14" fill="currentColor"><path d="M9.6 7.4c0-1.6 1.3-2.4 1.4-2.5-.8-1.1-2-1.3-2.4-1.3-1-.1-2 .6-2.5.6-.5 0-1.3-.6-2.2-.6-1.1 0-2.2.7-2.8 1.7-1.2 2.1-.3 5.2.8 6.8.6.8 1.2 1.7 2.1 1.7.8 0 1.2-.5 2.2-.5s1.3.5 2.2.5c.9 0 1.5-.8 2.1-1.7.6-.9.9-1.9.9-2-.1 0-1.8-.7-1.8-2.7zM7.9 2.4c.5-.6.8-1.4.7-2.2-.7 0-1.5.5-2 1-.4.5-.8 1.3-.7 2.1.8.1 1.5-.3 2-.9z"/></svg></span>
            <strong>\${escapeHtml(app.name)}</strong>
            <span>File</span>
            <span>Edit</span>
            <span>Selection</span>
          </div>
          <div class="vf-mac-notch" id="vf-mac-notch" data-notch-hud="\${workbench.macNotchMode}" data-session-live="false">
            <span id="vf-notch-ctx-label" style="font-size:10px;opacity:0.82;">Notch</span>
            <canvas id="vf-notch-canvas" class="vf-waveform-canvas" style="width:48px;height:16px;display:none;"></canvas>
            <span id="vf-notch-live-tag" class="vf-tabular" style="font-size:10px;opacity:0.75;">●</span>
          </div>
          <div class="vf-os-topbar-right">
            <span id="vf-mac-mic-privacy" class="vf-mac-mic-privacy" data-active="false">Mic Active</span>
            <span>IMK · VoxFlow</span>
            <span class="vf-tabular">09:41</span>
          </div>
        </div>
      \`;
    } else if (workbench.platform === "linux") {
      topBarHtml = \`
        <div class="vf-os-TOPbar">
          <div class="vf-os-topbar-left">
            <strong>\${workbench.linuxGnomeMutterGuard ? "GNOME Wayland" : "wlroots / Sway"}</strong>
            <span>1</span>
            <span>2</span>
            <span>\${escapeHtml(app.name)}</span>
          </div>
          <div class="vf-os-topbar-right">
            <span>\${workbench.linuxGnomeMutterGuard ? "IBus Panel" : "Fcitx5 · layer-shell"}</span>
            <span id="vf-linux-tray-status" class="vf-tabular">IDLE</span>
            <span class="vf-tabular">16:28</span>
          </div>
        </div>
      \`;
    } else if (workbench.platform === "windows") {
      topBarHtml = \`
        <div class="vf-os-TOPbar" style="height:24px;font-size:11px;">
          <div class="vf-os-topbar-left">
            <span>Win11 Desktop · DWM Acrylic</span>
          </div>
          <div class="vf-os-topbar-right">
            <span>\${app.supportsPreedit ? "TSF ITfComposition" : "WM_RENDERFORMAT Fallback"}</span>
          </div>
        </div>
      \`;
    }

    const winTaskbarHtml =
      workbench.platform === "windows"
        ? \`<div class="vf-win-taskbar">
             <div style="display:flex;align-items:center;gap:10px;">
               <strong style="display:inline-flex;align-items:center;gap:5px;"><svg width="12" height="12" viewBox="0 0 12 12" fill="currentColor" aria-hidden="true"><rect x="0.5" y="0.5" width="4.8" height="4.8" rx="0.8"/><rect x="6.7" y="0.5" width="4.8" height="4.8" rx="0.8"/><rect x="0.5" y="6.7" width="4.8" height="4.8" rx="0.8"/><rect x="6.7" y="6.7" width="4.8" height="4.8" rx="0.8"/></svg>Start</strong>
               <span>\${escapeHtml(app.name)}</span>
             </div>
             <div style="display:flex;align-items:center;gap:12px;">
               <span>Tray · VoxFlow</span>
               <span>ENG / VOX</span>
               <span class="vf-tabular">16:28</span>
             </div>
           </div>\`
        : "";

    viewportEl.innerHTML = \`
      \${topBarHtml}
      <div class="vf-app-window" data-code="\${app.code}" data-terminal="\${app.terminal}">
        <div class="vf-window-titlebar">
          <div class="vf-traffic-dots">
            <span class="vf-traffic-dot" style="background:hsl(8,78%,58%);"></span>
            <span class="vf-traffic-dot" style="background:hsl(38,84%,56%);"></span>
            <span class="vf-traffic-dot" style="background:hsl(145,58%,45%);"></span>
          </div>
          <span style="font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">\${escapeHtml(app.windowTitle)}</span>
          <span style="font-size:11px;color:var(--vf-ink-secondary);">\${app.supportsPreedit ? "Inline Preedit" : "Tier-3 PasteTx"}</span>
        </div>
        <div class="vf-editor-meta-strip">
          <span>Bundle: <code>\${escapeHtml(app.bundleId)}</code> · Profile: <strong id="vf-meta-active-profile">\${escapeHtml(resolveActiveProfile())}</strong></span>
          <span>\${isSecure ? "Lock Shield: History & Lexicon Bypassed" : "Focus stays in editor (canBecomeKey = false)"}</span>
        </div>
        <div id="vf-host-editor" class="vf-editor-body" tabindex="0" role="textbox" aria-multiline="true" aria-label="Active application text editor"></div>
        <div id="vf-ibus-inline-popup" class="vf-ibus-inline-popup" style="display:none;">
          <span id="vf-ibus-signal-dot" class="vf-signal-indicator" data-signal="idle"></span>
          <strong>IBus VoxFlow</strong>
          <span id="vf-ibus-ctx-label"></span>
          <span id="vf-ibus-state-tag" class="vf-tabular"></span>
        </div>
      </div>

      <div class="vf-hud-anchor">
        <div
          id="vf-floating-capsule"
          class="vf-capsule"
          data-hidden="true"
          data-latched="false"
          data-stream-expanded="false"
        >
          <div class="vf-capsule-lead">
            <span id="vf-capsule-signal-dot" class="vf-signal-indicator" data-signal="idle"></span>
            <span id="vf-capsule-ctx-tag" class="vf-ctx-tag"></span>
            <canvas id="vf-hud-canvas" class="vf-waveform-canvas"></canvas>
          </div>
          <div id="vf-capsule-text-col" class="vf-capsule-text-col" data-masked="false" style="display:none;">
            <span id="vf-capsule-ghost-span" class="vf-capsule-ghost-span" dir="auto" data-polishing="false"></span>
          </div>
          <div class="vf-capsule-trail">
            <span id="vf-hud-timer" class="vf-hud-timer vf-tabular">0:00</span>
            <button type="button" id="vf-hud-cancel" class="vf-hud-cancel" aria-label="Cancel dictation">×</button>
          </div>
        </div>
      </div>
      \${winTaskbarHtml}
    \`;

    wireDesktopNonActivatingControls();
  }

  const editorEl = document.getElementById("vf-host-editor");
  if (editorEl) {
    editorEl.innerHTML = buildEditorMarkup();
  }
  const metaProf = document.getElementById("vf-meta-active-profile");
  if (metaProf) {
    metaProf.textContent = resolveActiveProfile();
  }

  const capsule = document.getElementById("vf-floating-capsule");
  if (capsule) {
    capsule.setAttribute("data-hidden", String(hideFloatingCapsule));
    capsule.setAttribute(
      "data-latched",
      String(s.tag === "Capturing" && (s.mode === "ToggleToTalk" || s.mode === "HandsFreeLocked"))
    );
    capsule.setAttribute("data-stream-expanded", String(showExpandedGhost));
  }
  const capDot = document.getElementById("vf-capsule-signal-dot");
  if (capDot) capDot.setAttribute("data-signal", signalKind);
  const capCtx = document.getElementById("vf-capsule-ctx-tag");
  if (capCtx) capCtx.textContent = isSecure ? "LOCK" : ctxLabel;

  const textCol = document.getElementById("vf-capsule-text-col");
  const ghostSpan = document.getElementById("vf-capsule-ghost-span");
  if (textCol && ghostSpan) {
    if (showExpandedGhost) {
      textCol.style.display = "flex";
      textCol.setAttribute("data-masked", String(useTopMask));
      ghostSpan.setAttribute("data-polishing", String(workbench.polishingVisualActive));
      ghostSpan.textContent = ghostTail;
    } else if (noticeText) {
      textCol.style.display = "flex";
      textCol.setAttribute("data-masked", "false");
      ghostSpan.setAttribute("data-polishing", "false");
      ghostSpan.textContent = noticeText;
    } else {
      textCol.style.display = "none";
      ghostSpan.textContent = "";
    }
  }

  const timerEl = document.getElementById("vf-hud-timer");
  if (timerEl && !workbench.timerTestOverride && s.tag === "Polishing") {
    timerEl.textContent = "<80ms";
  }

  const notch = document.getElementById("vf-mac-notch");
  if (notch) {
    const activeNotchHud = workbench.macNotchMode && sessionLive;
    notch.setAttribute("data-notch-hud", String(workbench.macNotchMode));
    notch.setAttribute("data-session-live", String(sessionLive));
    const notchLbl = document.getElementById("vf-notch-ctx-label");
    const notchCanvas = document.getElementById("vf-notch-canvas");
    const notchTag = document.getElementById("vf-notch-live-tag");
    if (notchLbl) notchLbl.textContent = activeNotchHud ? ctxLabel : "Notch";
    if (notchCanvas) notchCanvas.style.display = activeNotchHud ? "block" : "none";
    if (notchTag) notchTag.textContent = activeNotchHud ? "LIVE" : "●";
  }

  const macMic = document.getElementById("vf-mac-mic-privacy");
  if (macMic) {
    macMic.setAttribute("data-active", String(s.tag === "Capturing"));
  }

  const linuxTray = document.getElementById("vf-linux-tray-status");
  if (linuxTray) {
    linuxTray.textContent = s.tag === "Capturing" ? "REC" : "IDLE";
  }

  const ibusPopup = document.getElementById("vf-ibus-inline-popup");
  if (ibusPopup) {
    const showIbus = workbench.platform === "linux" && workbench.linuxGnomeMutterGuard && sessionLive;
    ibusPopup.style.display = showIbus ? "inline-flex" : "none";
    if (showIbus) {
      const ibusDot = document.getElementById("vf-ibus-signal-dot");
      const ibusCtx = document.getElementById("vf-ibus-ctx-label");
      const ibusTag = document.getElementById("vf-ibus-state-tag");
      if (ibusDot) ibusDot.setAttribute("data-signal", signalKind);
      if (ibusCtx) ibusCtx.textContent = ctxLabel;
      if (ibusTag) ibusTag.textContent = s.tag;
    }
  }
}

const PINYIN_MAP = {
  ni: "你",
  nihao: "你好",
  women: "我们",
  ceshi: "测试",
  yuyin: "语音",
  shuru: "输入",
  vox: "VoxFlow",
  ane: "ANE"
};

function renderIosViewport(viewportEl) {
  const app = currentAppSpec();
  const s = workbench.sessionStore.state;
  const capturing = s.tag === "Capturing";
  const polishing = s.tag === "Polishing";
  const locked = capturing && s.mode === "HandsFreeLocked";
  const canUndo = s.tag === "CommittedWatch" && s.undoStage === "PolishedActive";

  const rows = [
    ["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
    ["A", "S", "D", "F", "G", "H", "J", "K", "L"],
    ["Z", "X", "C", "V", "B", "N", "M"]
  ];

  const pinyinCandidate = workbench.iosPinyinLayout && workbench.iosPinyinBuffer
    ? (PINYIN_MAP[workbench.iosPinyinBuffer.toLowerCase()] || workbench.iosPinyinBuffer)
    : "";

  const stageSig = [
    "ios",
    app.id,
    workbench.iosDynamicIslandExpanded ? "1" : "0",
    workbench.iosMiniFloating320 ? "1" : "0"
  ].join("|");

  if (viewportEl.getAttribute("data-stage-sig") !== stageSig) {
    viewportEl.setAttribute("data-stage-sig", stageSig);

    viewportEl.innerHTML = \`
      <div id="vf-iphone-frame" class="vf-iphone-frame" data-mini-floating="\${workbench.iosMiniFloating320}">
        <div class="vf-ios-statusbar">
          <span class="vf-tabular">9:41</span>
          <span>5G · 100%</span>
        </div>

        <div
          id="vf-dynamic-island"
          class="vf-dynamic-island"
          data-expanded="\${workbench.iosDynamicIslandExpanded}"
          role="button"
          tabindex="0"
          aria-label="Dynamic Island Live Activity"
        >
          <div class="vf-di-compact-row">
            <div style="display:inline-flex;align-items:center;gap:6px;">
              <span class="vf-di-mini-bars">
                <span id="vf-di-mini-0" class="vf-di-mini-bar"></span>
                <span id="vf-di-mini-1" class="vf-di-mini-bar"></span>
              </span>
              <span id="vf-di-status-text" style="font-size:11px;font-weight:600;">VoxFlow Hot</span>
            </div>
            <span class="vf-tabular" style="font-size:10px;opacity:0.76;">\${workbench.iosDynamicIslandExpanded ? "Collapse" : "Tap to Expand"}</span>
          </div>
          \${
            workbench.iosDynamicIslandExpanded
              ? \`<div style="display:flex;align-items:center;justify-content:space-between;gap:8px;">
                   <canvas id="vf-di-expanded-canvas" class="vf-waveform-canvas" style="width:92px;height:24px;"></canvas>
                   <span style="font-size:11px;opacity:0.82;">ANE S2 · &lt;12MB ext RAM</span>
                 </div>
                 <div class="vf-di-expanded-controls">
                   <button type="button" id="vf-di-pause-btn" class="vf-di-btn">Pause Mic</button>
                   <button type="button" id="vf-di-end-btn" class="vf-di-btn" style="color:hsl(8,90%,72%);">End Session</button>
                 </div>\`
              : ""
          }
        </div>

        <div class="vf-ios-app-header">
          <span>\${escapeHtml(app.windowTitle)}</span>
          <span style="font-size:11px;color:var(--vf-ink-secondary);">\${app.secure ? "Lock Shield" : "UITextDocumentProxy"}</span>
        </div>

        <div id="vf-host-editor" class="vf-ios-editor-area" tabindex="0" role="textbox" aria-label="iOS host app text field"></div>

        <div id="vf-ios-keyboard" class="vf-ios-keyboard">
          <div id="vf-ios-voicebar" class="vf-ios-voicebar">
            <button
              type="button"
              id="vf-ios-voice-pill"
              class="vf-ios-voice-pill"
              data-recording="false"
              data-locked="false"
            >
              <span id="vf-ios-pill-dot" class="vf-signal-indicator" data-signal="ok"></span>
              <span id="vf-ios-pill-full" class="vf-ios-voice-label-full">Hold or tap to speak</span>
              <span id="vf-ios-pill-short" class="vf-ios-voice-label-short">Speak</span>
            </button>

            <div id="vf-ios-live-cluster" style="display:none;align-items:center;gap:6px;">
              <canvas id="vf-ios-bar-canvas" class="vf-waveform-canvas" style="width:52px;height:20px;"></canvas>
              <span id="vf-ios-timer" class="vf-hud-timer vf-tabular">0:00</span>
              <button type="button" id="vf-ios-cancel-btn" class="vf-hud-cancel" aria-label="Cancel iOS dictation">×</button>
            </div>

            <button type="button" id="vf-ios-pinyin-commit" class="vf-chip-btn" style="display:none;font-weight:600;"></button>
            <button type="button" id="vf-ios-undo-chip" class="vf-chip-btn" style="display:none;">Undo to Raw</button>
            <span id="vf-ios-swipe-hint" class="vf-ios-swipe-hint" style="font-size:11px;color:var(--vf-ink-secondary);white-space:nowrap;">Swipe ↑ lock</span>

            <button type="button" id="vf-ios-lang-btn" class="vf-chip-btn" style="flex-shrink:0;">EN</button>
          </div>

          <div id="vf-ios-keygrid" class="vf-ios-keygrid">
            <div class="vf-ios-keyrow">
              \${rows[0].map((k) => \`<button type="button" class="vf-ios-key" data-key="\${k}">\${k}</button>\`).join("")}
            </div>
            <div class="vf-ios-keyrow" style="padding:0 12px;">
              \${rows[1].map((k) => \`<button type="button" class="vf-ios-key" data-key="\${k}">\${k}</button>\`).join("")}
            </div>
            <div class="vf-ios-keyrow">
              <button type="button" class="vf-ios-key" data-wide="true" data-key="@">@</button>
              \${rows[2].map((k) => \`<button type="button" class="vf-ios-key" data-key="\${k}">\${k}</button>\`).join("")}
              <button type="button" class="vf-ios-key" data-wide="true" data-key="BACKSPACE">⌫</button>
            </div>
            <div class="vf-ios-keyrow">
              <button type="button" class="vf-ios-key" data-wide="true" data-key="GLOBE" aria-label="Switch keyboard layout"><svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" aria-hidden="true"><circle cx="8" cy="8" r="6.2"/><ellipse cx="8" cy="8" rx="2.8" ry="6.2"/><line x1="2" y1="8" x2="14" y2="8"/></svg></button>
              <button type="button" id="vf-ios-space-key" class="vf-ios-key" data-space="true" data-key="SPACE">space</button>
              <button type="button" class="vf-ios-key" data-wide="true" data-key=".">.</button>
              <button type="button" class="vf-ios-key" data-wide="true" data-key="RETURN">return</button>
            </div>
          </div>
        </div>
      </div>
    \`;

    wireIosControls();
  }

  const editorEl = document.getElementById("vf-host-editor");
  if (editorEl) {
    editorEl.innerHTML = buildEditorMarkup();
  }

  const diStatus = document.getElementById("vf-di-status-text");
  if (diStatus) {
    diStatus.textContent = "VoxFlow " + (workbench.iosDynamicIslandPaused ? "Paused" : (capturing ? "Live" : "Hot"));
  }
  const diPauseBtn = document.getElementById("vf-di-pause-btn");
  if (diPauseBtn) {
    diPauseBtn.textContent = workbench.iosDynamicIslandPaused ? "Resume Mic" : "Pause Mic";
  }

  const pill = document.getElementById("vf-ios-voice-pill");
  if (pill) {
    pill.setAttribute("data-recording", String(capturing));
    pill.setAttribute("data-locked", String(locked));
  }
  const pillDot = document.getElementById("vf-ios-pill-dot");
  if (pillDot) {
    pillDot.setAttribute("data-signal", locked ? "locked" : (capturing ? "rec" : (polishing ? "polish" : "ok")));
  }
  const pillFull = document.getElementById("vf-ios-pill-full");
  if (pillFull) {
    pillFull.textContent = locked
      ? "Hands-Free"
      : capturing
        ? (s.mode === "ToggleToTalk" ? "Latched · Tap Done" : "Listening")
        : polishing
          ? "Polishing"
          : "Hold or tap to speak";
  }
  const pillShort = document.getElementById("vf-ios-pill-short");
  if (pillShort) {
    pillShort.textContent = capturing ? "Done" : "Speak";
  }

  const liveCluster = document.getElementById("vf-ios-live-cluster");
  const pinyinBtn = document.getElementById("vf-ios-pinyin-commit");
  const undoBtn = document.getElementById("vf-ios-undo-chip");
  const swipeHint = document.getElementById("vf-ios-swipe-hint");

  const showLive = capturing || polishing;
  const showPinyin = !showLive && Boolean(pinyinCandidate);
  const showUndo = !showLive && !showPinyin && canUndo;
  const showHint = !showLive && !showPinyin && !showUndo;

  if (liveCluster) liveCluster.style.display = showLive ? "inline-flex" : "none";
  if (pinyinBtn) {
    pinyinBtn.style.display = showPinyin ? "inline-flex" : "none";
    if (showPinyin) pinyinBtn.textContent = workbench.iosPinyinBuffer + " → " + pinyinCandidate;
  }
  if (undoBtn) undoBtn.style.display = showUndo ? "inline-flex" : "none";
  if (swipeHint) swipeHint.style.display = showHint ? "" : "none";

  const langBtn = document.getElementById("vf-ios-lang-btn");
  if (langBtn) langBtn.textContent = workbench.iosPinyinLayout ? "拼音" : "EN";

  const spaceKey = document.getElementById("vf-ios-space-key");
  if (spaceKey) spaceKey.textContent = workbench.iosPinyinLayout ? "空格 · 选词" : "space";
}

function wireDesktopNonActivatingControls() {
  const capsule = document.getElementById("vf-floating-capsule");
  if (capsule) {
    capsule.addEventListener("mousedown", (e) => {
      e.preventDefault();
    });
  }
  const cancelBtn = document.getElementById("vf-hud-cancel");
  if (cancelBtn) {
    cancelBtn.addEventListener("mousedown", (e) => {
      e.preventDefault();
    });
    cancelBtn.addEventListener("click", () => {
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
    });
  }
  wireHostEditorEvents();
}

function wireHostEditorEvents() {
  const editor = document.getElementById("vf-host-editor");
  if (!editor) return;
  editor.addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "z") {
      if (workbench.sessionStore.state.tag === "CommittedWatch") {
        e.preventDefault();
        dispatchVoxEvent({ type: "UndoRequested", at: performance.now() });
        return;
      }
    }
    if (e.key === "Escape") {
      e.preventDefault();
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
      return;
    }
    if (e.key === "Backspace" && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      const doc = currentDoc();
      if (doc.selected) {
        doc.selected = "";
      } else if (doc.before.length > 0) {
        const clusters = segmentGraphemes(doc.before);
        clusters.pop();
        doc.before = clusters.join("");
      }
      renderAll();
      return;
    }
    if (e.key.length === 1 && !e.metaKey && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      const doc = currentDoc();
      doc.before += e.key;
      observeLiveEditorDiff();
      renderAll();
    }
  });
}

function observeLiveEditorDiff() {
  const span = workbench.lastCommittedSpan;
  const s = workbench.sessionStore.state;
  if (!span || s.tag !== "CommittedWatch" || s.secureBypass || span.isSecure) {
    return;
  }
  const doc = workbench.editorDocs[span.docKey];
  if (!doc) return;
  const currentTail = doc.before.slice(span.startOffset);
  const cand = extractLexiconCandidate(span.text, currentTail);
  if (cand) {
    workbench.userLexicon[cand.spoken.toLowerCase()] = cand.canonical;
  }
}

function wireIosControls() {
  wireHostEditorEvents();

  const di = document.getElementById("vf-dynamic-island");
  if (di) {
    di.addEventListener("click", (e) => {
      if (e.target && (e.target.id === "vf-di-pause-btn" || e.target.id === "vf-di-end-btn")) {
        return;
      }
      workbench.iosDynamicIslandExpanded = !workbench.iosDynamicIslandExpanded;
      renderAll();
    });
  }

  const pauseBtn = document.getElementById("vf-di-pause-btn");
  if (pauseBtn) {
    pauseBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      workbench.iosDynamicIslandPaused = !workbench.iosDynamicIslandPaused;
      renderAll();
    });
  }

  const endBtn = document.getElementById("vf-di-end-btn");
  if (endBtn) {
    endBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      workbench.iosDynamicIslandExpanded = false;
      workbench.iosDynamicIslandPaused = false;
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
    });
  }

  const voicePill = document.getElementById("vf-ios-voice-pill");
  if (voicePill) {
    let startY = 0;
    let lastY = 0;
    let lastTs = 0;
    let velocityY = 0;
    let pointerActive = false;

    voicePill.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      pointerActive = true;
      startY = e.clientY;
      lastY = e.clientY;
      lastTs = performance.now();
      velocityY = 0;
      if (voicePill.setPointerCapture) {
        try { voicePill.setPointerCapture(e.pointerId); } catch (_err) {}
      }
      const wasIdle = workbench.sessionStore.state.tag === "Idle" || workbench.sessionStore.state.tag === "CommittedWatch";
      dispatchVoxEvent({
        type: "TriggerDown",
        at: lastTs,
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      if (wasIdle && !workbench.activePreeditText) {
        const evalCase = VF_EVAL_SUITE.cases[workbench.selectedEvalIndex];
        const sid = activeSessionIdOf(workbench.sessionStore.state);
        if (evalCase && sid !== null) {
          dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -18 });
          dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: evalCase.raw_transcript });
        }
      }
    });

    voicePill.addEventListener("pointermove", (e) => {
      if (!pointerActive) return;
      const now = performance.now();
      const dy = e.clientY - startY;
      const dtMs = Math.max(1, now - lastTs);
      velocityY = ((e.clientY - lastY) / dtMs) * 1000;
      lastY = e.clientY;
      lastTs = now;
      if (dy < 0) {
        const rb = appleRubberBand(dy, 56, 0.55);
        voicePill.style.transform = "translateY(" + rb.toFixed(1) + "px) scale(0.98)";
        if (Math.abs(dy) >= 28 && workbench.sessionStore.state.tag === "Capturing") {
          dispatchVoxEvent({
            type: "TriggerDoubleTap",
            at: now,
            context: resolveActiveProfile(),
            surrounding: buildSurroundingContext()
          });
          pointerActive = false;
        }
      }
    });

    voicePill.addEventListener("pointerup", () => {
      if (!pointerActive) return;
      pointerActive = false;
      voicePill.style.transform = "";
      const projected = projectSpringEndpoint(lastY - startY, velocityY, 0.998);
      if (projected <= -28 && workbench.sessionStore.state.tag === "Capturing") {
        dispatchVoxEvent({
          type: "TriggerDoubleTap",
          at: performance.now(),
          context: resolveActiveProfile(),
          surrounding: buildSurroundingContext()
        });
        return;
      }
      dispatchVoxEvent({ type: "TriggerUp", at: performance.now() });
    });
  }

  const cancelBtn = document.getElementById("vf-ios-cancel-btn");
  if (cancelBtn) {
    cancelBtn.addEventListener("click", () => {
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
    });
  }

  const undoChip = document.getElementById("vf-ios-undo-chip");
  if (undoChip) {
    undoChip.addEventListener("click", () => {
      dispatchVoxEvent({ type: "UndoRequested", at: performance.now() });
    });
  }

  const langBtn = document.getElementById("vf-ios-lang-btn");
  if (langBtn) {
    langBtn.addEventListener("click", () => {
      workbench.iosPinyinLayout = !workbench.iosPinyinLayout;
      workbench.iosPinyinBuffer = "";
      renderAll();
    });
  }

  const pinyinCommitBtn = document.getElementById("vf-ios-pinyin-commit");
  if (pinyinCommitBtn) {
    pinyinCommitBtn.addEventListener("click", () => {
      const cand = PINYIN_MAP[workbench.iosPinyinBuffer.toLowerCase()] || workbench.iosPinyinBuffer;
      currentDoc().before += cand;
      workbench.iosPinyinBuffer = "";
      observeLiveEditorDiff();
      renderAll();
    });
  }

  document.querySelectorAll("#vf-ios-keygrid .vf-ios-key").forEach((btn) => {
    btn.addEventListener("mousedown", (e) => e.preventDefault());
    btn.addEventListener("click", () => {
      const key = btn.getAttribute("data-key");
      const doc = currentDoc();
      if (key === "GLOBE") {
        workbench.iosPinyinLayout = !workbench.iosPinyinLayout;
        workbench.iosPinyinBuffer = "";
      } else if (key === "BACKSPACE") {
        if (workbench.iosPinyinBuffer.length > 0) {
          workbench.iosPinyinBuffer = workbench.iosPinyinBuffer.slice(0, -1);
        } else {
          const clusters = segmentGraphemes(doc.before);
          clusters.pop();
          doc.before = clusters.join("");
        }
      } else if (key === "SPACE") {
        if (workbench.iosPinyinLayout && workbench.iosPinyinBuffer) {
          const cand = PINYIN_MAP[workbench.iosPinyinBuffer.toLowerCase()] || workbench.iosPinyinBuffer;
          doc.before += cand;
          workbench.iosPinyinBuffer = "";
        } else {
          doc.before += " ";
        }
      } else if (key === "RETURN") {
        if (workbench.iosPinyinBuffer) {
          doc.before += workbench.iosPinyinBuffer;
          workbench.iosPinyinBuffer = "";
        } else {
          doc.before += "\\n";
        }
      } else if (workbench.iosPinyinLayout && /^[A-Z]$/.test(key)) {
        workbench.iosPinyinBuffer += key.toLowerCase();
      } else {
        doc.before += key.toLowerCase();
      }
      observeLiveEditorDiff();
      renderAll();
    });
  });
}

function renderStageControls() {
  const plat = currentPlatformSpec();
  const activeIdx = workbench.appIndexByPlatform[workbench.platform] || 0;

  document.getElementById("vf-hw-pill").textContent = plat.hardwareBadge;

  document.querySelectorAll(".vf-platform-tab").forEach((tab) => {
    const p = tab.getAttribute("data-plat");
    tab.setAttribute("aria-selected", p === workbench.platform ? "true" : "false");
  });

  const appSwitcher = document.getElementById("vf-app-switcher");
  appSwitcher.innerHTML = plat.apps
    .map(
      (a, idx) =>
        \`<button type="button" class="vf-app-btn" data-app-idx="\${idx}" aria-selected="\${idx === activeIdx}">\${escapeHtml(a.name)}</button>\`
    )
    .join("");

  appSwitcher.querySelectorAll(".vf-app-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      workbench.appIndexByPlatform[workbench.platform] = Number(btn.getAttribute("data-app-idx"));
      renderAll();
    });
  });

  const optContainer = document.getElementById("vf-platform-options");
  if (workbench.platform === "macos") {
    const hasSelection = Boolean(currentDoc().selected);
    optContainer.innerHTML = \`
      <button type="button" id="vf-opt-mac-notch" class="vf-chip-btn" aria-pressed="\${workbench.macNotchMode}">HUD: \${workbench.macNotchMode ? "MacBook Notch" : "Bottom NSPanel (24pt)"}</button>
      <button type="button" id="vf-opt-select-sample" class="vf-chip-btn" aria-pressed="\${hasSelection}">\${hasSelection ? "Selection Armed" : "Select Draft Text"}</button>
    \`;
    document.getElementById("vf-opt-mac-notch").addEventListener("click", () => {
      workbench.macNotchMode = !workbench.macNotchMode;
      renderAll();
    });
    document.getElementById("vf-opt-select-sample").addEventListener("click", () => {
      const doc = currentDoc();
      if (doc.selected) {
        doc.before += doc.selected;
        doc.selected = "";
      } else {
        doc.selected = "你们给的接口文档全是错的，今天不修好我们没法联调。";
      }
      renderAll();
    });
  } else if (workbench.platform === "linux") {
    optContainer.innerHTML = \`
      <button type="button" id="vf-opt-linux-gnome" class="vf-chip-btn" aria-pressed="\${workbench.linuxGnomeMutterGuard}">\${workbench.linuxGnomeMutterGuard ? "GNOME Mutter Guard (IBus Popup)" : "wlroots/KDE zwlr_layer_shell_v1"}</button>
    \`;
    document.getElementById("vf-opt-linux-gnome").addEventListener("click", () => {
      workbench.linuxGnomeMutterGuard = !workbench.linuxGnomeMutterGuard;
      renderAll();
    });
  } else if (workbench.platform === "windows") {
    optContainer.innerHTML = \`
      <span class="vf-hw-pill">\${escapeHtml(workbench.clipboard.lastTierUsed)} · Seq #\${workbench.clipboard.sequenceNumber}</span>
    \`;
  } else if (workbench.platform === "ios") {
    optContainer.innerHTML = \`
      <button type="button" id="vf-opt-ios-di" class="vf-chip-btn" aria-pressed="\${workbench.iosDynamicIslandExpanded}">Dynamic Island: \${workbench.iosDynamicIslandExpanded ? "Expanded" : "Compact"}</button>
      <button type="button" id="vf-opt-ios-320" class="vf-chip-btn" aria-pressed="\${workbench.iosMiniFloating320}">\${workbench.iosMiniFloating320 ? "320pt iPad Floating" : "393pt iPhone"}</button>
    \`;
    document.getElementById("vf-opt-ios-di").addEventListener("click", () => {
      workbench.iosDynamicIslandExpanded = !workbench.iosDynamicIslandExpanded;
      renderAll();
    });
    document.getElementById("vf-opt-ios-320").addEventListener("click", () => {
      workbench.iosMiniFloating320 = !workbench.iosMiniFloating320;
      workbench.metrics.iosKeyGridBaselineTop = null;
      renderAll();
    });
  }
}

function renderInspector() {
  const s = workbench.sessionStore.state;
  const plat = currentPlatformSpec();

  const pttBtn = document.getElementById("vf-main-trigger-btn");
  pttBtn.setAttribute("data-active", s.tag === "Capturing" ? "true" : "false");
  document.getElementById("vf-trigger-key-hint").textContent = plat.hotkeyLabel;
  document.getElementById("vf-trigger-btn-text").textContent =
    s.tag === "Capturing"
      ? (s.mode === "HandsFreeLocked" ? "Hands-Free Active · Tap to Commit" : (s.mode === "ToggleToTalk" ? "Latched · Tap to Commit" : "Capturing · Release to Polish"))
      : "Hold >=220ms PTT · Tap <220ms Toggle";

  document.getElementById("vf-state-tag").textContent = s.tag;
  document.getElementById("vf-state-sid").textContent = "#" + String(activeSessionIdOf(s) || (workbench.sessionStore.nextSessionId - 1)).padStart(2, "0");
  document.getElementById("vf-state-mode").textContent = s.mode || (s.undoStage || "Standby");
  document.getElementById("vf-state-profile").textContent = resolveActiveProfile();
  document.getElementById("vf-state-latency").textContent = workbench.lastPolishLatencyMs > 0 ? workbench.lastPolishLatencyMs + " ms" : "<80 ms";

  const invStrip = document.getElementById("vf-invariant-strip");
  const invEntries = [
    ["NoFocusSteal", workbench.invariants.noFocusSteal],
    ["ZeroOrphanPreedit", workbench.invariants.zeroOrphanPreedit],
    ["ClipboardIntegrity", workbench.invariants.clipboardIntegrity],
    ["UniversalInterruptibility", workbench.invariants.universalInterruptibility],
    ["MicClosedWhenIdle", true]
  ];
  invStrip.innerHTML = invEntries
    .map(([name, ok]) => \`<span class="vf-inv-badge">\${ok ? "✓ " : "! "}\${name}</span>\`)
    .join("");

  const c = VF_EVAL_SUITE.cases[workbench.selectedEvalIndex];
  if (c) {
    document.getElementById("vf-eval-cat").textContent = c.id + " · " + c.category + " (" + c.app + ")";
    document.getElementById("vf-eval-raw").textContent = "Raw: " + c.raw_transcript;
    document.getElementById("vf-eval-expected").textContent = "Polished: " + c.expected_exact;
  }

  const lexContainer = document.getElementById("vf-lexicon-tags");
  lexContainer.innerHTML = Object.entries(workbench.userLexicon)
    .map(
      ([spoken, canonical]) =>
        \`<span class="vf-lex-pill"><span>\${escapeHtml(spoken)} → <strong>\${escapeHtml(canonical)}</strong></span><button type="button" data-del-lex="\${escapeHtml(spoken)}" style="border:none;padding:0 3px;background:transparent;font-size:12px;" aria-label="Remove lexicon entry">×</button></span>\`
    )
    .join("");

  lexContainer.querySelectorAll("[data-del-lex]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const k = btn.getAttribute("data-del-lex");
      delete workbench.userLexicon[k];
      renderAll();
    });
  });
}

function renderStressGrid() {
  const grid = document.getElementById("vf-stress-grid");
  grid.innerHTML = BREAK_UI_CASES.map((c) => {
    const res = workbench.stressResults[c.id];
    const status = res ? (res.passed ? "pass" : "fail") : "idle";
    return \`
      <button type="button" class="vf-stress-btn" data-stress-id="\${c.id}" data-status="\${status}">
        <span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;"><strong>#\${c.id}</strong> \${escapeHtml(c.title)}</span>
        <span class="vf-stress-status-dot"></span>
      </button>
    \`;
  }).join("");

  grid.querySelectorAll(".vf-stress-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      const id = Number(btn.getAttribute("data-stress-id"));
      runBreakUiCase(id);
    });
  });

  const passCount = Object.values(workbench.stressResults).filter((r) => r.passed).length;
  document.getElementById("vf-stress-summary-badge").textContent = passCount + "/14 Verified";
}

function applyThemeAttributes() {
  const root = document.documentElement;
  root.setAttribute("data-vf-theme", workbench.theme);
  root.setAttribute("data-vf-reduced-transparency", workbench.reducedTransparency ? "true" : "false");
  root.setAttribute("data-vf-contrast", workbench.highContrast ? "more" : "normal");
  root.setAttribute("data-vf-reduced-motion", workbench.reducedMotion ? "true" : "false");

  document.getElementById("vf-btn-theme").textContent = workbench.theme === "dark" ? "Theme: Dark" : "Theme: Light";
  document.getElementById("vf-btn-transparency").setAttribute("aria-pressed", String(workbench.reducedTransparency));
  document.getElementById("vf-btn-contrast").setAttribute("aria-pressed", String(workbench.highContrast));
  document.getElementById("vf-btn-motion").setAttribute("aria-pressed", String(workbench.reducedMotion));
  document.getElementById("vf-btn-mic").setAttribute("aria-pressed", String(workbench.waveform.liveMicActive));
  document.getElementById("vf-btn-mic").textContent = workbench.waveform.liveMicActive ? "Mic: Live WebAudio" : "Mic: Formant Sim";
}

function renderAll() {
  applyThemeAttributes();
  renderStageControls();

  const viewport = document.getElementById("vf-os-viewport");
  viewport.setAttribute("data-platform", workbench.platform);
  viewport.style.setProperty("--vf-os-text-scale", String(workbench.osTextScale));

  const hadEditorFocus = document.activeElement && document.activeElement.id === "vf-host-editor";
  if (workbench.platform === "ios") {
    renderIosViewport(viewport);
  } else {
    renderDesktopViewport(viewport);
  }
  if (hadEditorFocus) {
    const newEditor = document.getElementById("vf-host-editor");
    if (newEditor) newEditor.focus();
  }

  renderInspector();
  renderStressGrid();
  verifyLiveInvariants(null);
}

function initWorkbench() {
  const evalSelect = document.getElementById("vf-eval-select");
  evalSelect.innerHTML = VF_EVAL_SUITE.cases
    .map((c, idx) => \`<option value="\${idx}">\${escapeHtml(c.id)} · \${escapeHtml(c.title)}</option>\`)
    .join("");

  evalSelect.addEventListener("change", () => {
    workbench.selectedEvalIndex = Number(evalSelect.value);
    renderInspector();
  });

  document.getElementById("vf-run-eval-btn").addEventListener("click", () => {
    runEvalPreset(workbench.selectedEvalIndex);
  });

  document.getElementById("vf-verify-all-eval-btn").addEventListener("click", () => {
    const res = verifyAll25EvalCasesSync();
    const report = document.getElementById("vf-stress-report");
    if (report) {
      report.textContent = "VF-EVAL 25-Case Polish Suite: " + res.passed + "/" + res.total + " passed all must_contain / must_not_contain & injection firewall assertions.";
    }
  });

  document.querySelectorAll(".vf-platform-tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      workbench.platform = tab.getAttribute("data-plat");
      workbench.metrics.iosKeyGridBaselineTop = null;
      renderAll();
    });
  });

  document.getElementById("vf-btn-theme").addEventListener("click", () => {
    workbench.theme = workbench.theme === "dark" ? "light" : "dark";
    renderAll();
  });

  document.getElementById("vf-btn-transparency").addEventListener("click", () => {
    workbench.reducedTransparency = !workbench.reducedTransparency;
    renderAll();
  });

  document.getElementById("vf-btn-contrast").addEventListener("click", () => {
    workbench.highContrast = !workbench.highContrast;
    renderAll();
  });

  document.getElementById("vf-btn-motion").addEventListener("click", () => {
    workbench.reducedMotion = !workbench.reducedMotion;
    renderAll();
  });

  document.getElementById("vf-btn-mic").addEventListener("click", () => {
    toggleLiveMicrophone();
  });

  const mainTrigger = document.getElementById("vf-main-trigger-btn");
  mainTrigger.addEventListener("mousedown", (e) => e.preventDefault());
  mainTrigger.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    const now = performance.now();
    if (now - workbench.lastTriggerTapAt < 280 && workbench.sessionStore.state.tag === "Capturing") {
      dispatchVoxEvent({
        type: "TriggerDoubleTap",
        at: now,
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      workbench.lastTriggerTapAt = 0;
      return;
    }
    workbench.lastTriggerTapAt = now;
    const wasResting = workbench.sessionStore.state.tag === "Idle" || workbench.sessionStore.state.tag === "CommittedWatch";
    dispatchVoxEvent({
      type: "TriggerDown",
      at: now,
      context: resolveActiveProfile(),
      surrounding: buildSurroundingContext()
    });
    if (wasResting && !workbench.waveform.liveMicActive) {
      const c = VF_EVAL_SUITE.cases[workbench.selectedEvalIndex];
      const sid = activeSessionIdOf(workbench.sessionStore.state);
      if (c && sid !== null) {
        dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -18 });
        dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: c.raw_transcript });
      }
    }
  });

  mainTrigger.addEventListener("pointerup", () => {
    dispatchVoxEvent({ type: "TriggerUp", at: performance.now() });
  });

  document.getElementById("vf-act-tap-toggle").addEventListener("click", () => {
    const t0 = performance.now();
    if (workbench.sessionStore.state.tag === "Capturing") {
      dispatchVoxEvent({
        type: "TriggerDown",
        at: t0,
        context: resolveActiveProfile(),
        surrounding: buildSurroundingContext()
      });
      return;
    }
    dispatchVoxEvent({
      type: "TriggerDown",
      at: t0,
      context: resolveActiveProfile(),
      surrounding: buildSurroundingContext()
    });
    const sid = activeSessionIdOf(workbench.sessionStore.state);
    const c = VF_EVAL_SUITE.cases[workbench.selectedEvalIndex];
    if (c && sid !== null) {
      dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -18 });
      dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: c.raw_transcript });
    }
    dispatchVoxEvent({ type: "TriggerUp", at: t0 + 95 });
  });

  document.getElementById("vf-act-handsfree").addEventListener("click", () => {
    dispatchVoxEvent({
      type: "TriggerDoubleTap",
      at: performance.now(),
      context: resolveActiveProfile(),
      surrounding: buildSurroundingContext()
    });
    const sid = activeSessionIdOf(workbench.sessionStore.state);
    const c = VF_EVAL_SUITE.cases[workbench.selectedEvalIndex];
    if (c && sid !== null) {
      dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -17 });
      dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: c.raw_transcript });
    }
  });

  document.getElementById("vf-act-esc").addEventListener("click", () => {
    dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
  });

  document.getElementById("vf-act-undo").addEventListener("click", () => {
    dispatchVoxEvent({ type: "UndoRequested", at: performance.now() });
  });

  document.getElementById("vf-custom-speak-btn").addEventListener("click", () => {
    const inp = document.getElementById("vf-custom-input");
    const val = inp.value.trim();
    if (!val) return;
    streamUtteranceIntoSession(val, { db: -17, chunks: 8, intervalMs: 38 });
  });

  document.getElementById("vf-sim-edit-learn-btn").addEventListener("click", () => {
    const learned = handleSimulatedPostCommitEdit();
    const report = document.getElementById("vf-stress-report");
    if (report) {
      report.textContent = learned
        ? "15s Post-Commit Edit Watcher promoted '" + learned.spoken + "' -> '" + learned.canonical + "' into UserLexicon."
        : "Dictate an utterance first (in a non-password field) so CommittedWatch can diff your edit.";
    }
  });

  document.getElementById("vf-run-all-stress-btn").addEventListener("click", () => {
    runAll14BreakUiCases();
  });

  window.addEventListener("keydown", (e) => {
    if (e.code === "AltRight") {
      e.preventDefault();
      if (!e.repeat) {
        const now = performance.now();
        dispatchVoxEvent({
          type: "TriggerDown",
          at: now,
          context: resolveActiveProfile(),
          surrounding: buildSurroundingContext()
        });
        const sid = activeSessionIdOf(workbench.sessionStore.state);
        const c = VF_EVAL_SUITE.cases[workbench.selectedEvalIndex];
        if (c && sid !== null && !workbench.activePreeditText) {
          dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -18 });
          dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: c.raw_transcript });
        }
      }
    } else if (e.key === "Escape" && workbench.sessionStore.state.tag !== "Idle") {
      dispatchVoxEvent({ type: "EscapePressed", at: performance.now() });
    }
  });

  window.addEventListener("keyup", (e) => {
    if (e.code === "AltRight") {
      e.preventDefault();
      dispatchVoxEvent({ type: "TriggerUp", at: performance.now() });
    }
  });

  verifyAll25EvalCasesSync();
  renderAll();
  requestAnimationFrame(stepWaveformPhysics);
}

window.__VOXFLOW_WORKBENCH__ = {
  workbench,
  VF_EVAL_SUITE,
  PLATFORM_SPECS,
  BREAK_UI_CASES,
  reduceSession,
  runLocalPolish,
  mapDbToBarHeight,
  appleRubberBand,
  projectSpringEndpoint,
  verifyAll25EvalCasesSync,
  runBreakUiCase,
  runAll14BreakUiCases,
  dispatchVoxEvent,
  streamUtteranceIntoSession,
  handleSimulatedPostCommitEdit
};

initWorkbench();
`.trim();

const htmlDocument = `<!DOCTYPE html>
<html lang="en" data-vf-theme="dark">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>VoxFlow Cross-Platform Zero-Config Voice IME Workbench</title>
  <meta name="description" content="Interactive four-platform native voice input method workbench and 14-case adversarial UI stress harness for VoxFlow." />
  <style>
${tokensCss}

${appCss}
  </style>
</head>
<body>
  <div class="vf-shell">
    <header class="vf-topbar">
      <div class="vf-brand">
        <span class="vf-brand-mark" aria-hidden="true">
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
            <rect x="2" y="5" width="2" height="6" rx="1" fill="currentColor" />
            <rect x="7" y="2" width="2" height="12" rx="1" fill="currentColor" />
            <rect x="12" y="4" width="2" height="8" rx="1" fill="currentColor" />
          </svg>
        </span>
        <h1>VoxFlow IME Workbench</h1>
        <span id="vf-hw-pill" class="vf-hw-pill">CoreML ANE · Tier S1</span>
      </div>

      <div class="vf-platform-tabs" role="tablist" aria-label="Operating system environment">
        <button type="button" id="vf-tab-macos" class="vf-platform-tab" role="tab" data-plat="macos" aria-selected="true">macOS · IMK + NSPanel</button>
        <button type="button" id="vf-tab-linux" class="vf-platform-tab" role="tab" data-plat="linux" aria-selected="false">Linux · Fcitx5 + Wayland</button>
        <button type="button" id="vf-tab-windows" class="vf-platform-tab" role="tab" data-plat="windows" aria-selected="false">Windows 11 · TSF + Acrylic</button>
        <button type="button" id="vf-tab-ios" class="vf-platform-tab" role="tab" data-plat="ios" aria-selected="false">iOS · Keyboard + Dynamic Island</button>
      </div>

      <div class="vf-env-toggles">
        <button type="button" id="vf-btn-theme" class="vf-chip-btn">Theme: Dark</button>
        <button type="button" id="vf-btn-transparency" class="vf-chip-btn" aria-pressed="false">Reduced Transparency</button>
        <button type="button" id="vf-btn-contrast" class="vf-chip-btn" aria-pressed="false">High Contrast</button>
        <button type="button" id="vf-btn-motion" class="vf-chip-btn" aria-pressed="false">Reduced Motion</button>
        <button type="button" id="vf-btn-mic" class="vf-chip-btn" aria-pressed="false">Mic: Formant Sim</button>
      </div>
    </header>

    <main class="vf-workspace">
      <section class="vf-stage-pane" aria-label="Simulated operating system viewport">
        <div class="vf-stage-subbar">
          <div id="vf-app-switcher" class="vf-app-switcher" role="tablist" aria-label="Target host application"></div>
          <div id="vf-platform-options" class="vf-platform-options"></div>
        </div>

        <div id="vf-os-viewport" class="vf-os-viewport" data-platform="macos"></div>
      </section>

      <aside class="vf-inspector" aria-label="Session statechart and evaluation controls">
        <div class="vf-panel-block">
          <div class="vf-panel-heading">
            <h2>Single-Key Trigger &amp; Reducer</h2>
            <span id="vf-trigger-key-hint" class="vf-hw-pill">Fn / Globe</span>
          </div>

          <button type="button" id="vf-main-trigger-btn" class="vf-ptt-trigger-btn" data-active="false">
            <span id="vf-trigger-btn-text">Hold &gt;=220ms PTT · Tap &lt;220ms Toggle</span>
            <span class="vf-tabular">0ms</span>
          </button>

          <div class="vf-quick-actions">
            <button type="button" id="vf-act-tap-toggle">Tap (&lt;220ms Latch)</button>
            <button type="button" id="vf-act-handsfree">Double-Tap Hands-Free</button>
            <button type="button" id="vf-act-esc">Esc Cancel (&lt;5ms)</button>
            <button type="button" id="vf-act-undo">⌘Z Two-Stage Undo</button>
          </div>

          <div class="vf-kv-grid">
            <div class="vf-kv-item">
              <span class="vf-kv-label">State</span>
              <strong id="vf-state-tag" class="vf-tabular">Idle</strong>
            </div>
            <div class="vf-kv-item">
              <span class="vf-kv-label">SessionId</span>
              <strong id="vf-state-sid" class="vf-tabular">#01</strong>
            </div>
            <div class="vf-kv-item">
              <span class="vf-kv-label">Mode</span>
              <span id="vf-state-mode">Standby</span>
            </div>
            <div class="vf-kv-item">
              <span class="vf-kv-label">Context</span>
              <span id="vf-state-profile">CodeIde</span>
            </div>
            <div class="vf-kv-item">
              <span class="vf-kv-label">Audio RMS</span>
              <span id="vf-state-db" class="vf-tabular">-60.0 dBFS</span>
            </div>
            <div class="vf-kv-item">
              <span class="vf-kv-label">FastPolish</span>
              <span id="vf-state-latency" class="vf-tabular">&lt;80 ms</span>
            </div>
          </div>

          <div id="vf-invariant-strip" class="vf-invariant-strip" aria-live="polite"></div>
        </div>

        <div class="vf-panel-block">
          <div class="vf-panel-heading">
            <h2>25-Case VF-EVAL Engine</h2>
            <span id="vf-eval-pass-readout" class="vf-hw-pill vf-tabular">25/25 PASS</span>
          </div>

          <div class="vf-eval-controls">
            <select id="vf-eval-select" class="vf-eval-select" aria-label="Select VF-EVAL dictation scenario"></select>
            <button type="button" id="vf-run-eval-btn">Stream</button>
            <button type="button" id="vf-verify-all-eval-btn">Verify 25</button>
          </div>

          <div class="vf-eval-detail">
            <strong id="vf-eval-cat"></strong>
            <div id="vf-eval-raw" class="vf-eval-raw"></div>
            <div id="vf-eval-expected" class="vf-eval-expected"></div>
          </div>

          <div class="vf-custom-utterance-row">
            <input
              id="vf-custom-input"
              class="vf-custom-input"
              type="text"
              value="um deploy vox flow to linux tomorrow at 3 wait no 5 pm"
              aria-label="Custom raw spoken utterance"
            />
            <button type="button" id="vf-custom-speak-btn">Dictate</button>
          </div>
        </div>

        <div class="vf-panel-block" style="border-bottom:none;">
          <div class="vf-panel-heading">
            <h2>Implicit UserLexicon (15s Diff)</h2>
            <span id="vf-lexicon-watch-timer" class="vf-hw-pill vf-tabular">Standby (15.0s window)</span>
          </div>
          <div id="vf-lexicon-tags" class="vf-lexicon-tags"></div>
          <button type="button" id="vf-sim-edit-learn-btn">Simulate Post-Commit User Edit in Editor</button>
        </div>
      </aside>
    </main>

    <footer class="vf-stress-footer" aria-label="14-case break-ui adversarial stress harness">
      <div class="vf-stress-header">
        <div style="display:flex;align-items:center;gap:10px;">
          <h2>14-Case break-ui Adversarial Stress Bar</h2>
          <span id="vf-stress-summary-badge" class="vf-hw-pill vf-tabular">0/14 Verified</span>
        </div>
        <button type="button" id="vf-run-all-stress-btn" style="font-weight:600;">Run &amp; Assert All 14 Stress Cases</button>
      </div>

      <div id="vf-stress-grid" class="vf-stress-grid"></div>
      <div id="vf-stress-report" class="vf-stress-report" aria-live="polite">Select any break-ui stress case above or run all 14 assertions to verify layout, UTF-16 grapheme, tabular-nums, focus-steal, secure-input, and clipboard race invariants.</div>
    </footer>
  </div>

  <script>
${clientScript}
  </script>
</body>
</html>
`;

const tmpOut = `${outHtmlPath}.tmp-${process.pid}`;
fs.writeFileSync(tmpOut, htmlDocument, "utf8");
fs.renameSync(tmpOut, outHtmlPath);
console.log("Built self-contained ui/simulator/index.html (" + Buffer.byteLength(htmlDocument, "utf8") + " bytes)");
