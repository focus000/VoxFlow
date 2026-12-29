#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

DAEMON_BIN="${VOXFLOW_E2E_DAEMON_BIN:-${VOXFLOW_DAEMON_BIN:-${REPO_ROOT}/target/release/voxflow-linux-daemon}}"
MODELS_DIR="${VOXFLOW_MODELS_DIR:-${REPO_ROOT}/models}"
SCREENSHOT_OUT="${VOXFLOW_E2E_SCREENSHOT:-/tmp/voxflow-linux-e2e-hud.png}"
INNER_MODE=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --inner)
            INNER_MODE=1
            shift
            ;;
        --daemon-bin)
            DAEMON_BIN="$2"
            shift 2
            ;;
        --models-dir)
            MODELS_DIR="$2"
            shift 2
            ;;
        --screenshot)
            SCREENSHOT_OUT="$2"
            shift 2
            ;;
        *)
            printf 'e2e-linux-desktop.sh: unknown argument %s\n' "$1" >&2
            exit 2
            ;;
    esac
done

if [[ -x /usr/bin/python3 ]]; then
    SYS_PYTHON="/usr/bin/python3"
else
    SYS_PYTHON="python3"
fi

for required_cmd in dbus-run-session Xvfb openbox pulseaudio pactl paplay xdotool "${SYS_PYTHON}" import xwininfo; do
    if ! command -v "${required_cmd}" >/dev/null 2>&1; then
        printf 'e2e-linux-desktop.sh: missing required command: %s\n' "${required_cmd}" >&2
        exit 1
    fi
done

if [[ ! -x "${DAEMON_BIN}" ]]; then
    printf '[e2e] Building release voxflow-linux-daemon...\n'
    RUSTFLAGS="-D warnings" cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" --release -p voxflow-linux-daemon
fi

if [[ "${INNER_MODE}" -eq 0 ]]; then
    OUTER_WORK="$(mktemp -d "${TMPDIR:-/tmp}/vf-linux-e2e.XXXXXX")"
    trap 'rm -rf "${OUTER_WORK}"' EXIT
    VOXFLOW_E2E_WORKDIR="${OUTER_WORK}" dbus-run-session -- bash "$0" \
        --inner \
        --daemon-bin "${DAEMON_BIN}" \
        --models-dir "${MODELS_DIR}" \
        --screenshot "${SCREENSHOT_OUT}"
    exit 0
fi

WORK_DIR="${VOXFLOW_E2E_WORKDIR:?missing VOXFLOW_E2E_WORKDIR}"

if [[ -s "${MODELS_DIR}/test-wavs/zh.wav" ]]; then
    ZH_WAV="${MODELS_DIR}/test-wavs/zh.wav"
elif [[ -s "${MODELS_DIR}/sense-voice-int8/test_wavs/zh.wav" ]]; then
    ZH_WAV="${MODELS_DIR}/sense-voice-int8/test_wavs/zh.wav"
elif [[ -s "${REPO_ROOT}/models/test-wavs/zh.wav" ]]; then
    ZH_WAV="${REPO_ROOT}/models/test-wavs/zh.wav"
elif [[ -s "${REPO_ROOT}/models/sense-voice-int8/test_wavs/zh.wav" ]]; then
    ZH_WAV="${REPO_ROOT}/models/sense-voice-int8/test_wavs/zh.wav"
else
    ZH_WAV="${WORK_DIR}/zh.wav"
    printf '[e2e] Fetching zh.wav test fixture into %s...\n' "${ZH_WAV}"
    curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 \
        -o "${ZH_WAV}" \
        "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/test_wavs/zh.wav"
fi

if [[ -s "${MODELS_DIR}/test-wavs/Obama.wav" ]]; then
    OBAMA_WAV="${MODELS_DIR}/test-wavs/Obama.wav"
elif [[ -s "${MODELS_DIR}/sense-voice-int8/test_wavs/en.wav" ]]; then
    OBAMA_WAV="${MODELS_DIR}/sense-voice-int8/test_wavs/en.wav"
elif [[ -s "${REPO_ROOT}/models/test-wavs/Obama.wav" ]]; then
    OBAMA_WAV="${REPO_ROOT}/models/test-wavs/Obama.wav"
elif [[ -s "${REPO_ROOT}/models/sense-voice-int8/test_wavs/en.wav" ]]; then
    OBAMA_WAV="${REPO_ROOT}/models/sense-voice-int8/test_wavs/en.wav"
else
    OBAMA_WAV="${WORK_DIR}/en.wav"
    printf '[e2e] Fetching English test WAV fixture into %s...\n' "${OBAMA_WAV}"
    if ! curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 \
        -o "${OBAMA_WAV}" \
        "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/test_wavs/en.wav"; then
        curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 \
            -o "${OBAMA_WAV}" \
            "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/Obama.wav"
    fi
fi
XVFB_PID=""
OPENBOX_PID=""
PULSE_PID=""
DAEMON_PID=""
EDITOR_PID=""
E2E_FAILED=1

cleanup() {
    if [[ "${E2E_FAILED}" -ne 0 && -f "${WORK_DIR}/daemon.log" ]]; then
        printf '\n=== voxflow-linux-daemon log ===\n' >&2
        cat "${WORK_DIR}/daemon.log" >&2 || true
    fi
    if [[ "${E2E_FAILED}" -ne 0 && -f "${WORK_DIR}/editor.log" ]]; then
        printf '\n=== GTK3 target editor log ===\n' >&2
        cat "${WORK_DIR}/editor.log" >&2 || true
    fi
    if [[ "${E2E_FAILED}" -ne 0 && -f "${WORK_DIR}/editor_state.json" ]]; then
        printf '\n=== GTK3 target editor state ===\n' >&2
        cat "${WORK_DIR}/editor_state.json" >&2 || true
    fi
    for pid_var in "${EDITOR_PID}" "${DAEMON_PID}" "${PULSE_PID}" "${OPENBOX_PID}" "${XVFB_PID}"; do
        if [[ -n "${pid_var}" ]] && kill -0 "${pid_var}" 2>/dev/null; then
            kill "${pid_var}" 2>/dev/null || true
            wait "${pid_var}" 2>/dev/null || true
        fi
    done
}
trap cleanup EXIT

export HOME="${WORK_DIR}/home"
export XDG_RUNTIME_DIR="${WORK_DIR}/runtime"
export XDG_CONFIG_HOME="${HOME}/.config"
export XDG_DATA_HOME="${HOME}/.local/share"
export VOXFLOW_SOCKET="${XDG_RUNTIME_DIR}/voxflow.sock"
export VOXFLOW_MODELS_DIR="${MODELS_DIR}"
export NO_AT_BRIDGE=1
unset WAYLAND_DISPLAY || true
unset VOXFLOW_TRIGGER_KEY || true

mkdir -p "${HOME}" "${XDG_RUNTIME_DIR}" "${XDG_CONFIG_HOME}" "${XDG_DATA_HOME}" "${WORK_DIR}/bin"
chmod 0700 "${XDG_RUNTIME_DIR}"

ln -sf "${DAEMON_BIN}" "${WORK_DIR}/bin/voxflow-linux-daemon"
ln -sf "${DAEMON_BIN}" "${WORK_DIR}/bin/voxflow"
export PATH="${WORK_DIR}/bin:${PATH}"

cat > "${HOME}/.asoundrc" <<'EOF'
pcm.!default {
    type pulse
}
ctl.!default {
    type pulse
}
EOF

DISP_NUM=""
for candidate in $(seq 95 135); do
    if [[ ! -e "/tmp/.X${candidate}-lock" && ! -S "/tmp/.X11-unix/X${candidate}" ]]; then
        DISP_NUM="${candidate}"
        break
    fi
done
if [[ -z "${DISP_NUM}" ]]; then
    printf 'e2e-linux-desktop.sh: no free X11 display number in 95..135\n' >&2
    exit 1
fi

export DISPLAY=":${DISP_NUM}"
printf '[e2e] Starting Xvfb on %s (1280x800x24)...\n' "${DISPLAY}"
Xvfb "${DISPLAY}" -screen 0 1280x800x24 +extension XTEST +extension SHAPE +extension XFIXES +extension RENDER -nolisten tcp >"${WORK_DIR}/xvfb.log" 2>&1 &
XVFB_PID="$!"

for _ in $(seq 1 60); do
    if xdpyinfo -display "${DISPLAY}" >/dev/null 2>&1; then
        break
    fi
    sleep 0.1
done
xdpyinfo -display "${DISPLAY}" >/dev/null

xsetroot -solid "#1e222a" 2>/dev/null || true
openbox --sm-disable >"${WORK_DIR}/openbox.log" 2>&1 &
OPENBOX_PID="$!"
sleep 0.6

cat > "${WORK_DIR}/default.pa" <<'EOF'
load-module module-native-protocol-unix
load-module module-null-sink sink_name=voxflow_null sink_properties=device.description=VoxFlow_Null_Sink rate=16000 channels=1
load-module module-remap-source master=voxflow_null.monitor source_name=Virtual_Mic source_properties=device.description=VoxFlow_Virtual_Mic rate=16000 channels=1
set-default-sink voxflow_null
set-default-source Virtual_Mic
EOF

printf '[e2e] Starting isolated PulseAudio server with Virtual_Mic remap source...\n'
pulseaudio --daemonize=no --exit-idle-time=-1 --disallow-exit -n -F "${WORK_DIR}/default.pa" >"${WORK_DIR}/pulse.log" 2>&1 &
PULSE_PID="$!"

for _ in $(seq 1 60); do
    if pactl info >/dev/null 2>&1; then
        break
    fi
    sleep 0.1
done
DEFAULT_SRC="$(pactl get-default-source)"
printf '[e2e] PulseAudio default source: %s\n' "${DEFAULT_SRC}"
if [[ "${DEFAULT_SRC}" != "Virtual_Mic" ]]; then
    printf 'e2e-linux-desktop.sh: expected default source Virtual_Mic, got %s\n' "${DEFAULT_SRC}" >&2
    exit 1
fi

printf '[e2e] Launching voxflow-linux-daemon --daemon...\n'
voxflow-linux-daemon --daemon >"${WORK_DIR}/daemon.log" 2>&1 &
DAEMON_PID="$!"

for _ in $(seq 1 80); do
    if voxflow --status --json 2>/dev/null | grep -q '"daemon_running":[[:space:]]*true'; then
        break
    fi
    sleep 0.1
done

printf '[e2e] Verifying voxflow --doctor live readiness report...\n'
voxflow --doctor
DOCTOR_JSON="${WORK_DIR}/doctor.json"
voxflow --doctor --json > "${DOCTOR_JSON}"

"${SYS_PYTHON}" - "${DOCTOR_JSON}" <<'PY'
import json
import sys

with open(sys.argv[1], "r", encoding="utf-8") as fh:
    doc = json.load(fh)

assert doc["healthy"] is True, f"doctor not healthy: {doc}"
assert doc["daemon_reachable"] is True, f"daemon not reachable: {doc}"
assert doc["audio_backend_kind"] == "HardwareCpal", f"expected HardwareCpal, got {doc}"
assert doc["hud_backend"] == "x11_override_redirect_argb_clickthrough", f"unexpected hud_backend: {doc}"
assert doc["hotkey_grabbed"] is True, f"expected F5 hotkey_grabbed=True: {doc}"
assert doc["trigger_key"] == "f5", f"expected trigger_key=f5: {doc}"
assert doc["models_ready"] is True, f"expected models_ready=True: {doc}"
assert doc["clipboard_ready"] is True, f"expected clipboard_ready=True: {doc}"
assert doc["xtest_ready"] is True, f"expected xtest_ready=True: {doc}"
print("[e2e] Doctor JSON assertions PASSED.")
PY

printf '[e2e] Verifying duplicate --daemon exits 0 cleanly as single-instance no-op...\n'
voxflow-linux-daemon --daemon

EDITOR_PY="${WORK_DIR}/gtk_target_editor.py"
EDITOR_STATE="${WORK_DIR}/editor_state.json"
EDITOR_CMD="${WORK_DIR}/editor_cmd.txt"
CLIPBOARD_GUARD="VOXFLOW_CLIPBOARD_GUARD_42"

cat > "${EDITOR_PY}" <<'PY'
import json
import os
import sys
import gi

gi.require_version("Gdk", "3.0")
gi.require_version("GdkX11", "3.0")
gi.require_version("Gtk", "3.0")
gi.require_version("Pango", "1.0")
from gi.repository import Gdk, GdkX11, GLib, Gtk, Pango

state_path = sys.argv[1]
cmd_path = sys.argv[2]
guard_token = sys.argv[3]

class TargetEditorApp:
    def __init__(self):
        self.focus_armed = False
        self.raw_focus_out_events = 0
        self.focus_stolen_events = 0
        self.win = Gtk.Window(type=Gtk.WindowType.TOPLEVEL)
        self.win.set_title("VoxFlow E2E Target GTK3 Editor")
        self.win.set_wmclass("voxflow-e2e-editor", "VoxflowEditor")
        self.win.set_default_size(840, 480)
        self.win.move(220, 64)

        vbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        vbox.set_margin_top(14)
        vbox.set_margin_bottom(14)
        vbox.set_margin_start(16)
        vbox.set_margin_end(16)

        header = Gtk.Label(label="VoxFlow Linux Desktop E2E — Target GTK3 Editor (Focus & Clipboard Guard Armed)")
        header.set_xalign(0.0)
        vbox.pack_start(header, False, False, 0)

        scroller = Gtk.ScrolledWindow()
        scroller.set_hexpand(True)
        scroller.set_vexpand(True)

        self.text_view = Gtk.TextView()
        self.text_view.set_editable(True)
        self.text_view.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
        self.text_view.set_left_margin(12)
        self.text_view.set_right_margin(12)
        self.text_view.set_top_margin(12)
        self.text_view.set_bottom_margin(12)
        self.text_view.override_font(Pango.FontDescription("Noto Sans CJK SC, Sans 14"))

        self.buf = self.text_view.get_buffer()
        self.buf.connect("changed", self.on_buffer_changed)
        self.win.connect("focus-out-event", self.on_focus_out)
        self.win.connect("destroy", Gtk.main_quit)

        scroller.add(self.text_view)
        vbox.pack_start(scroller, True, True, 0)
        self.win.add(vbox)
        self.win.show_all()
        self.text_view.grab_focus()

        GLib.timeout_add(60, self.on_tick)

    def active_screen_xid(self):
        screen = self.win.get_screen()
        if screen is None:
            return 0
        active = screen.get_active_window()
        if active is not None and isinstance(active, GdkX11.X11Window):
            return int(active.get_xid())
        return 0

    def check_focus_owner(self):
        if not self.focus_armed:
            return
        my_xid = self.current_xid()
        act_xid = self.active_screen_xid()
        if my_xid != 0 and act_xid != 0 and act_xid != my_xid:
            self.focus_stolen_events += 1

    def on_focus_out(self, _widget, _event):
        if self.focus_armed:
            self.raw_focus_out_events += 1
            self.check_focus_owner()
        self.write_state()
        return False

    def on_buffer_changed(self, _buf):
        self.write_state()

    def current_xid(self):
        gdk_win = self.win.get_window()
        if gdk_win is not None and isinstance(gdk_win, GdkX11.X11Window):
            return int(gdk_win.get_xid())
        return 0

    def write_state(self):
        start_iter = self.buf.get_start_iter()
        end_iter = self.buf.get_end_iter()
        text = self.buf.get_text(start_iter, end_iter, True)
        payload = {
            "ready": self.current_xid() != 0,
            "xid": self.current_xid(),
            "active_xid": self.active_screen_xid(),
            "armed": self.focus_armed,
            "has_toplevel_focus": bool(self.win.has_toplevel_focus()),
            "is_active": bool(self.win.is_active()),
            "raw_focus_out_events": self.raw_focus_out_events,
            "focus_stolen_events": self.focus_stolen_events,
            "text": text,
        }
        tmp = state_path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as fh:
            json.dump(payload, fh, ensure_ascii=False)
        os.replace(tmp, state_path)

    def on_tick(self):
        if os.path.exists(cmd_path):
            try:
                with open(cmd_path, "r", encoding="utf-8") as fh:
                    cmd = fh.read().strip()
                os.remove(cmd_path)
            except OSError:
                cmd = ""
            if cmd == "arm":
                cb = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
                cb.set_text(guard_token, -1)
                cb.store()
                self.text_view.grab_focus()
                self.raw_focus_out_events = 0
                self.focus_stolen_events = 0
                self.focus_armed = True
            elif cmd == "separator":
                end_iter = self.buf.get_end_iter()
                self.buf.insert(end_iter, "\n---SCENARIO_B---\n")
                end_iter = self.buf.get_end_iter()
                self.buf.place_cursor(end_iter)
                self.raw_focus_out_events = 0
        self.check_focus_owner()
        self.write_state()
        return True

TargetEditorApp()
Gtk.main()
PY

read_x11_clipboard() {
    "${SYS_PYTHON}" - <<'PY'
import gi
gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, Gtk
Gtk.init([])
cb = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
txt = cb.wait_for_text()
print("" if txt is None else txt, end="")
PY
}

printf '[e2e] Launching standalone Python GTK3 target editor window...\n'
"${SYS_PYTHON}" "${EDITOR_PY}" "${EDITOR_STATE}" "${EDITOR_CMD}" "${CLIPBOARD_GUARD}" >"${WORK_DIR}/editor.log" 2>&1 &
EDITOR_PID="$!"

EDITOR_XID=""
for _ in $(seq 1 80); do
    if [[ -f "${EDITOR_STATE}" ]]; then
        EDITOR_XID="$("${SYS_PYTHON}" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["xid"] if d.get("ready") else "")' "${EDITOR_STATE}" 2>/dev/null || true)"
        if [[ -n "${EDITOR_XID}" && "${EDITOR_XID}" != "0" ]]; then
            break
        fi
    fi
    sleep 0.1
done
if [[ -z "${EDITOR_XID}" || "${EDITOR_XID}" == "0" ]]; then
    printf 'e2e-linux-desktop.sh: GTK3 target editor failed to map X11 window\n' >&2
    exit 1
fi

xdotool windowactivate --sync "${EDITOR_XID}"
sleep 0.25
printf 'arm\n' > "${EDITOR_CMD}"

for _ in $(seq 1 40); do
    if "${SYS_PYTHON}" -c 'import json,sys; d=json.load(open(sys.argv[1])); sys.exit(0 if d.get("armed") and d.get("has_toplevel_focus") else 1)' "${EDITOR_STATE}" 2>/dev/null; then
        break
    fi
    sleep 0.1
done

ACTIVE_BEFORE="$(xdotool getactivewindow)"
if [[ "${ACTIVE_BEFORE}" != "${EDITOR_XID}" ]]; then
    printf 'e2e-linux-desktop.sh: expected active X11 window %s, got %s\n' "${EDITOR_XID}" "${ACTIVE_BEFORE}" >&2
    exit 1
fi

INITIAL_CLIP="$(read_x11_clipboard)"
if [[ "${INITIAL_CLIP}" != "${CLIPBOARD_GUARD}" ]]; then
    printf 'e2e-linux-desktop.sh: failed pre-populating clipboard guard (got "%s")\n' "${INITIAL_CLIP}" >&2
    exit 1
fi
printf '[e2e] Editor XID=%s focused and ClipboardIntegrity guard "%s" armed.\n' "${EDITOR_XID}" "${CLIPBOARD_GUARD}"

printf '[e2e] === Scenario A: Physical F5 Hold-to-Talk Mandarin Chinese (%s) ===\n' "${ZH_WAV}"
xdotool keydown F5

CAPTURED_STATE_OK=0
for _ in $(seq 1 40); do
    STATUS_NOW="$(voxflow --status --json)"
    if printf '%s' "${STATUS_NOW}" | grep -q '"session_state":[[:space:]]*"capturing:PushToTalk"' \
        && printf '%s' "${STATUS_NOW}" | grep -q '"escape_grabbed":[[:space:]]*true' \
        && printf '%s' "${STATUS_NOW}" | grep -q '"audio_backend":[[:space:]]*"cpal:'; then
        CAPTURED_STATE_OK=1
        break
    fi
    sleep 0.05
done
if [[ "${CAPTURED_STATE_OK}" -ne 1 ]]; then
    printf 'e2e-linux-desktop.sh: daemon did not enter capturing:PushToTalk on F5 keydown\n' >&2
    voxflow --status --json >&2 || true
    exit 1
fi

paplay --device=voxflow_null "${ZH_WAV}" &
PAPLAY_ZH_PID="$!"

sleep 3.2

ACTIVE_DURING_HUD="$(xdotool getactivewindow)"
if [[ "${ACTIVE_DURING_HUD}" != "${EDITOR_XID}" ]]; then
    printf 'e2e-linux-desktop.sh: NoFocusSteal violation during HUD display (active=%s, expected=%s)\n' "${ACTIVE_DURING_HUD}" "${EDITOR_XID}" >&2
    exit 1
fi

ROOT_TREE="$(xwininfo -root -tree)"
if ! printf '%s\n' "${ROOT_TREE}" | grep -Eq '(176x40|212x40|380x88)\+'; then
    printf 'e2e-linux-desktop.sh: expected mapped VoxFlow HUD capsule geometry (176x40/212x40/380x88) in X11 root tree\n' >&2
    printf '%s\n' "${ROOT_TREE}" >&2
    exit 1
fi

import -window root "${SCREENSHOT_OUT}"
printf '[e2e] Captured live X11 desktop HUD screenshot: %s\n' "${SCREENSHOT_OUT}"

wait "${PAPLAY_ZH_PID}"
sleep 0.35
xdotool keyup F5

ZH_COMMITTED=0
for _ in $(seq 1 120); do
    if "${SYS_PYTHON}" -c 'import json,sys; d=json.load(open(sys.argv[1])); sys.exit(0 if len(d.get("text","").strip()) > 0 else 1)' "${EDITOR_STATE}" 2>/dev/null; then
        STATUS_AFTER_ZH="$(voxflow --status --json)"
        if ! printf '%s' "${STATUS_AFTER_ZH}" | grep -q '"session_state":[[:space:]]*"capturing' \
            && ! printf '%s' "${STATUS_AFTER_ZH}" | grep -q '"session_state":[[:space:]]*"polishing"'; then
            ZH_COMMITTED=1
            break
        fi
    fi
    sleep 0.1
done
if [[ "${ZH_COMMITTED}" -ne 1 ]]; then
    printf 'e2e-linux-desktop.sh: timed out waiting for Chinese utterance commit into GTK3 TextView\n' >&2
    exit 1
fi

CLIP_AFTER_ZH="$(read_x11_clipboard)"
STATUS_POST_ZH="${WORK_DIR}/status_post_zh.json"
voxflow --status --json > "${STATUS_POST_ZH}"

"${SYS_PYTHON}" - "${EDITOR_STATE}" "${STATUS_POST_ZH}" "${CLIP_AFTER_ZH}" "${CLIPBOARD_GUARD}" <<'PY'
import json
import sys

editor = json.load(open(sys.argv[1], "r", encoding="utf-8"))
status = json.load(open(sys.argv[2], "r", encoding="utf-8"))
clip_now = sys.argv[3]
clip_expected = sys.argv[4]

text = editor["text"].strip()
print(f"[e2e] Scenario A GTK3 TextView received: {text!r}")

assert "开放时间" in text, f"expected '开放时间' in GTK3 TextView, got {text!r}"
assert ("九点" in text or "9点" in text or "9:00" in text), f"expected 9 o'clock token in {text!r}"
assert ("五点" in text or "5点" in text or "5:00" in text), f"expected 5 o'clock token in {text!r}"
assert editor["focus_stolen_events"] == 0, f"NoFocusSteal violated: focus_stolen_events={editor['focus_stolen_events']}"
assert editor["active_xid"] == editor["xid"], f"active X11 window left editor: {editor}"
assert editor["has_toplevel_focus"] is True, f"editor lost toplevel focus: {editor}"
assert clip_now == clip_expected, f"ClipboardIntegrity violated: expected {clip_expected!r}, got {clip_now!r}"
assert status["escape_grabbed"] is False, f"XK_Escape must be ungrabbed after session commit: {status}"
assert status["audio_backend"] == "closed_idle", f"MicClosedWhenIdle violated: {status}"
print("[e2e] Scenario A assertions (Chinese ASR + NoFocusSteal + ClipboardIntegrity + MicClosedWhenIdle) PASSED.")
PY

printf '[e2e] === Scenario B: CLI --toggle Hands-Free English (%s) ===\n' "${OBAMA_WAV}"
printf 'separator\n' > "${EDITOR_CMD}"
for _ in $(seq 1 40); do
    if "${SYS_PYTHON}" -c 'import json,sys; d=json.load(open(sys.argv[1])); sys.exit(0 if "---SCENARIO_B---" in d.get("text","") else 1)' "${EDITOR_STATE}" 2>/dev/null; then
        break
    fi
    sleep 0.05
done

voxflow --toggle
STATUS_HF="$(voxflow --status --json)"
if ! printf '%s' "${STATUS_HF}" | grep -q '"session_state":[[:space:]]*"capturing:HandsFreeLocked"'; then
    printf 'e2e-linux-desktop.sh: expected capturing:HandsFreeLocked after voxflow --toggle\n' >&2
    printf '%s\n' "${STATUS_HF}" >&2
    exit 1
fi

timeout 11 paplay --device=voxflow_null "${OBAMA_WAV}" || true
sleep 0.35
voxflow --toggle

EN_COMMITTED=0
for _ in $(seq 1 100); do
    if "${SYS_PYTHON}" -c '
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
parts = d.get("text", "").split("---SCENARIO_B---", 1)
after = parts[1].strip() if len(parts) == 2 else ""
alpha = sum(1 for c in after if c.isascii() and c.isalpha())
sys.exit(0 if alpha >= 10 else 1)
' "${EDITOR_STATE}" 2>/dev/null; then
        EN_COMMITTED=1
        break
    fi
    sleep 0.1
done
if [[ "${EN_COMMITTED}" -ne 1 ]]; then
    printf 'e2e-linux-desktop.sh: timed out waiting for English Hands-Free commit into GTK3 TextView\n' >&2
    exit 1
fi

CLIP_AFTER_EN="$(read_x11_clipboard)"
ACTIVE_AFTER_EN="$(xdotool getactivewindow)"
if [[ "${ACTIVE_AFTER_EN}" != "${EDITOR_XID}" ]]; then
    printf 'e2e-linux-desktop.sh: active window changed after Scenario B (got %s, expected %s)\n' "${ACTIVE_AFTER_EN}" "${EDITOR_XID}" >&2
    exit 1
fi

"${SYS_PYTHON}" - "${EDITOR_STATE}" "${CLIP_AFTER_EN}" "${CLIPBOARD_GUARD}" <<'PY'
import json
import sys

editor = json.load(open(sys.argv[1], "r", encoding="utf-8"))
clip_now = sys.argv[2]
clip_expected = sys.argv[3]

full_text = editor["text"]
zh_part, en_part = full_text.split("---SCENARIO_B---", 1)
en_clean = en_part.strip()
print(f"[e2e] Scenario B GTK3 TextView received English: {en_clean!r}")

en_words = [w for w in en_clean.replace(".", " ").split() if any(c.isascii() and c.isalpha() for c in w)]
assert len(en_words) >= 3, f"expected >= 3 recognized English words, got {en_clean!r}"
assert "开放时间" in zh_part, "Scenario A Chinese text must remain intact in buffer"
assert editor["focus_stolen_events"] == 0, f"NoFocusSteal violated during Scenario B: {editor}"
assert editor["raw_focus_out_events"] == 0, f"HUD map/expand/paste/unmap caused unexpected focus-out-event: {editor}"
assert clip_now == clip_expected, f"ClipboardIntegrity violated after Scenario B: got {clip_now!r}"
print("[e2e] Scenario B assertions (Hands-Free English + zero raw focus-out + ClipboardIntegrity) PASSED.")
PY

printf '[e2e] === Scenario C: Tap-to-Toggle + Dynamic X11 Escape Cancel + StatusNotifier Tray Click ===\n'
xdotool key F5
TAP_OK=0
for _ in $(seq 1 30); do
    ST_TAP="$(voxflow --status --json)"
    if printf '%s' "${ST_TAP}" | grep -q '"session_state":[[:space:]]*"capturing:ToggleToTalk"' \
        && printf '%s' "${ST_TAP}" | grep -q '"escape_grabbed":[[:space:]]*true'; then
        TAP_OK=1
        break
    fi
    sleep 0.05
done
if [[ "${TAP_OK}" -ne 1 ]]; then
    printf 'e2e-linux-desktop.sh: short F5 tap did not enter capturing:ToggleToTalk with Escape grab\n' >&2
    voxflow --status --json >&2 || true
    exit 1
fi

xdotool key Escape
ESC_OK=0
for _ in $(seq 1 30); do
    ST_ESC="$(voxflow --status --json)"
    if printf '%s' "${ST_ESC}" | grep -q '"session_state":[[:space:]]*"idle"' \
        && printf '%s' "${ST_ESC}" | grep -q '"escape_grabbed":[[:space:]]*false'; then
        ESC_OK=1
        break
    fi
    sleep 0.05
done
if [[ "${ESC_OK}" -ne 1 ]]; then
    printf 'e2e-linux-desktop.sh: physical Escape did not cancel session and ungrab XK_Escape\n' >&2
    exit 1
fi

if command -v gdbus >/dev/null 2>&1; then
    SNI_DEST="org.kde.StatusNotifierItem-${DAEMON_PID}-1"
    gdbus call --session \
        --dest "${SNI_DEST}" \
        --object-path /StatusNotifierItem \
        --method org.kde.StatusNotifierItem.Activate 0 0 >/dev/null
    TRAY_OK=0
    for _ in $(seq 1 30); do
        if voxflow --status --json | grep -q '"session_state":[[:space:]]*"capturing:HandsFreeLocked"'; then
            TRAY_OK=1
            break
        fi
        sleep 0.05
    done
    if [[ "${TRAY_OK}" -ne 1 ]]; then
        printf 'e2e-linux-desktop.sh: StatusNotifierItem.Activate D-Bus click did not toggle HandsFreeLocked\n' >&2
        exit 1
    fi
    voxflow cancel >/dev/null
fi

"${SYS_PYTHON}" - "${SCREENSHOT_OUT}" <<'PY'
import os
import subprocess
import sys

png = sys.argv[1]
assert os.path.isfile(png) and os.path.getsize(png) > 4096, f"invalid screenshot {png}"
ident = subprocess.check_output(["identify", "-format", "%wx%h %m", png], text=True).strip()
assert ident == "1280x800 PNG", f"unexpected screenshot geometry/format: {ident}"
hud_mean = subprocess.check_output(
    ["convert", png, "-crop", "380x88+450+676", "+repage", "-colorspace", "Gray", "-format", "%[fx:mean]", "info:"],
    text=True,
).strip()
val = float(hud_mean)
assert 0.02 < val < 0.95, f"unexpected blank HUD crop luminance mean={val}"
print(f"[e2e] Screenshot verified ({ident}, HUD capsule crop luminance={val:.4f}).")
PY

E2E_FAILED=0
printf '\n[e2e] ALL LINUX DESKTOP GUI + VIRTUAL-MIC E2E SCENARIOS PASSED!\n'
