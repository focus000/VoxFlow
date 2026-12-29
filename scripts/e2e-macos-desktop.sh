#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

if [[ "$(uname -s)" != "Darwin" ]]; then
    printf 'e2e-macos-desktop.sh requires a macOS 15+ Aqua desktop session. Current host: %s\n' "$(uname -s)" >&2
    exit 1
fi

VOXFLOW_APP="${VOXFLOW_MACOS_APP:-/Library/Input Methods/VoxFlow.app}"
if [[ ! -d "${VOXFLOW_APP}" && -d "${REPO_ROOT}/platforms/macos/build/VoxFlow.app" ]]; then
    VOXFLOW_APP="${REPO_ROOT}/platforms/macos/build/VoxFlow.app"
fi
VOXFLOW_BIN="${VOXFLOW_APP}/Contents/MacOS/VoxFlowMac"

if [[ ! -x "${VOXFLOW_BIN}" ]]; then
    printf 'e2e-macos-desktop.sh: missing VoxFlowMac binary at %s\n' "${VOXFLOW_BIN}" >&2
    exit 1
fi

TEST_EDITOR_APP="/tmp/VoxFlowTestEditor.app"
IPC_HELPER_BIN="/tmp/voxflow-e2e-ipc"
EDITOR_OUT_FILE="/tmp/voxflow-macos-editor-out.txt"
SCREENSHOT_OUT="${VOXFLOW_MACOS_E2E_SCREENSHOT:-/tmp/voxflow-macos-e2e-desktop.png}"
DOCTOR_OUT="/tmp/voxflow-macos-doctor.txt"
CI_ACTIVE_WAV="/tmp/voxflow-ci-active.wav"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vf-macos-e2e.XXXXXX")"
ORIG_INPUT_DEV=""
ORIG_OUTPUT_DEV=""
E2E_FAILED=1

dump_diagnostics() {
    printf '\n=== VoxFlow macOS E2E Failure Diagnostics ===\n' >&2
    if [[ -x "${VOXFLOW_BIN}" ]]; then
        printf -- '--- VoxFlowMac --doctor ---\n' >&2
        "${VOXFLOW_BIN}" --doctor >&2 || true
    fi
    if [[ -f "${EDITOR_OUT_FILE}" ]]; then
        printf -- '--- %s ---\n' "${EDITOR_OUT_FILE}" >&2
        cat "${EDITOR_OUT_FILE}" >&2 || true
        printf '\n' >&2
    fi
    printf -- '--- pbpaste ---\n' >&2
    /usr/bin/pbpaste >&2 || true
    printf '\n--- Running VoxFlow processes ---\n' >&2
    /bin/ps aux | /usr/bin/grep -iE 'VoxFlow|coreaudiod' | /usr/bin/grep -v grep >&2 || true
    printf -- '--- Unified Log (com.voxflow.inputmethod.macos, last 2m) ---\n' >&2
    /usr/bin/log show --last 2m --style compact \
        --predicate 'subsystem == "com.voxflow.inputmethod.macos"' >&2 || true
}

cleanup() {
    local exit_code=$?
    if [[ "${E2E_FAILED}" -ne 0 || "${exit_code}" -ne 0 ]]; then
        dump_diagnostics
    fi
    if [[ -x "${IPC_HELPER_BIN}" ]]; then
        "${IPC_HELPER_BIN}" editor-cmd quit >/dev/null 2>&1 || true
    fi
    /bin/launchctl bootout "gui/$(id -u)/com.voxflow.macos.agent" >/dev/null 2>&1 || true
    /usr/bin/killall VoxFlowTestEditor >/dev/null 2>&1 || true
    /usr/bin/killall VoxFlowMac >/dev/null 2>&1 || true
    if command -v SwitchAudioSource >/dev/null 2>&1; then
        if [[ -n "${ORIG_INPUT_DEV}" ]]; then
            SwitchAudioSource -t input -s "${ORIG_INPUT_DEV}" >/dev/null 2>&1 || true
        fi
        if [[ -n "${ORIG_OUTPUT_DEV}" ]]; then
            SwitchAudioSource -t output -s "${ORIG_OUTPUT_DEV}" >/dev/null 2>&1 || true
        fi
    fi
    rm -rf "${WORK_DIR}" "${CI_ACTIVE_WAV}"
}
trap cleanup EXIT

log_step() {
    printf '\n==> %s\n' "$*"
}

editor_text_body() {
    if [[ ! -f "${EDITOR_OUT_FILE}" ]]; then
        return 0
    fi
    /usr/bin/sed '1,/^---TEXT---$/d' "${EDITOR_OUT_FILE}"
}

editor_meta_field() {
    local key="$1"
    if [[ ! -f "${EDITOR_OUT_FILE}" ]]; then
        return 0
    fi
    /usr/bin/awk -F'=' -v k="${key}" '$1 == k {print $2; exit}' "${EDITOR_OUT_FILE}"
}

assert_contains_chinese_keywords() {
    local label="$1"
    local text="$2"
    python3 - "${label}" "${text}" <<'PY'
import sys

label = sys.argv[1]
text = sys.argv[2]
hanzi = [ch for ch in text if "\u4e00" <= ch <= "\u9fff"]
expected_any = (
    ("开放" in text) or ("九" in text) or ("9" in text) or ("五" in text) or ("5" in text)
    or ("欢迎" in text) or ("晚上" in text) or ("大家" in text) or ("参加" in text) or ("今天" in text)
)
if len(hanzi) < 3 or not expected_any:
    raise SystemExit(
        f"[FAIL] {label}: expected Mandarin transcript containing 开放时间/九点/五点 or 晚上好/欢迎大家, got: {text!r}"
    )
print(f"[OK] {label}: verified Mandarin transcript ({len(hanzi)} Hanzi): {text!r}")
PY
}

assert_contains_english_keywords() {
    local label="$1"
    local text="$2"
    python3 - "${label}" "${text}" <<'PY'
import sys

label = sys.argv[1]
text = sys.argv[2]
lower = text.lower()
ascii_letters = sum(1 for ch in lower if "a" <= ch <= "z")
keywords = ("america", "and", "that", "so", "people", "world", "who")
if ascii_letters < 15 or not any(k in lower for k in keywords):
    raise SystemExit(
        f"[FAIL] {label}: expected English transcript (>=15 letters + keyword), got: {text!r}"
    )
print(f"[OK] {label}: verified English transcript ({ascii_letters} ASCII letters): {text!r}")
PY
}

log_step "1/6 Configuring BlackHole 2ch virtual audio loopback and SwitchAudioSource"
if [[ ! -d "/Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver" ]]; then
    HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 brew install --cask blackhole-2ch \
        || HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 brew install blackhole-2ch
fi
if ! command -v SwitchAudioSource >/dev/null 2>&1; then
    HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 brew install switchaudio-osx
fi

ORIG_INPUT_DEV="$(SwitchAudioSource -t input -c 2>/dev/null || true)"
ORIG_OUTPUT_DEV="$(SwitchAudioSource -t output -c 2>/dev/null || true)"

if ! SwitchAudioSource -a 2>/dev/null | /usr/bin/grep -Fq "BlackHole 2ch"; then
    sudo /usr/bin/killall coreaudiod 2>/dev/null \
        || sudo /bin/launchctl kickstart -kp system/com.apple.audio.coreaudiod 2>/dev/null \
        || true
fi

BH_READY=0
for _ in $(seq 1 40); do
    if SwitchAudioSource -a 2>/dev/null | /usr/bin/grep -Fq "BlackHole 2ch"; then
        BH_READY=1
        break
    fi
    sleep 0.5
done

if [[ "${BH_READY}" -ne 1 ]]; then
    sudo /bin/launchctl kickstart -kp system/com.apple.audio.coreaudiod 2>/dev/null || true
    for _ in $(seq 1 30); do
        if SwitchAudioSource -a 2>/dev/null | /usr/bin/grep -Fq "BlackHole 2ch"; then
            BH_READY=1
            break
        fi
        sleep 0.5
    done
fi

if [[ "${BH_READY}" -ne 1 ]]; then
    printf 'BlackHole 2ch did not appear in SwitchAudioSource -a:\n' >&2
    SwitchAudioSource -a >&2 || true
    exit 1
fi

SwitchAudioSource -t input -s "BlackHole 2ch"
SwitchAudioSource -t output -s "BlackHole 2ch"
ACTIVE_IN="$(SwitchAudioSource -t input -c)"
ACTIVE_OUT="$(SwitchAudioSource -t output -c)"
printf 'CoreAudio loopback active: input=%s output=%s\n' "${ACTIVE_IN}" "${ACTIVE_OUT}"
[[ "${ACTIVE_IN}" == "BlackHole 2ch" ]]
[[ "${ACTIVE_OUT}" == "BlackHole 2ch" ]]

log_step "2/6 Compiling standalone native AppKit target editor (/tmp/VoxFlowTestEditor.app) and IPC helper"
rm -rf "${TEST_EDITOR_APP}" "${IPC_HELPER_BIN}" "${EDITOR_OUT_FILE}"
mkdir -p "${TEST_EDITOR_APP}/Contents/MacOS" "${TEST_EDITOR_APP}/Contents/Resources"

cat > "${TEST_EDITOR_APP}/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>VoxFlowTestEditor</string>
    <key>CFBundleExecutable</key>
    <string>VoxFlowTestEditor</string>
    <key>CFBundleIdentifier</key>
    <string>com.voxflow.testeditor</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>VoxFlowTestEditor</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>1.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSMinimumSystemVersion</key>
    <string>15.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

EDITOR_SWIFT_SRC="${WORK_DIR}/VoxFlowTestEditor.swift"
cat > "${EDITOR_SWIFT_SRC}" <<'EOF'
import AppKit
import Foundation

@MainActor
final class TestEditorAppDelegate: NSObject, NSApplicationDelegate, NSTextViewDelegate {
    private static let cmdNotification = Notification.Name("com.voxflow.testeditor.cmd")
    private let outputURL = URL(fileURLWithPath: "/tmp/voxflow-macos-editor-out.txt")

    private var window: NSWindow!
    private var textView: NSTextView!
    private var timer: Timer?
    private var focusGuardArmed = false
    private var voxflowStoleFocus = false

    func applicationDidFinishLaunching(_ notification: Notification) {
        installMenuBar()

        let win = NSWindow(
            contentRect: NSRect(x: 160, y: 200, width: 720, height: 420),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        win.title = "VoxFlow E2E Target Editor"
        win.isReleasedWhenClosed = false

        let scroll = NSScrollView(frame: win.contentView!.bounds)
        scroll.autoresizingMask = [.width, .height]
        scroll.hasVerticalScroller = true

        let tv = NSTextView(frame: scroll.bounds)
        tv.autoresizingMask = [.width, .height]
        tv.isEditable = true
        tv.isSelectable = true
        tv.isRichText = false
        tv.isAutomaticQuoteSubstitutionEnabled = false
        tv.isAutomaticDashSubstitutionEnabled = false
        tv.isAutomaticSpellingCorrectionEnabled = false
        tv.isAutomaticTextReplacementEnabled = false
        tv.font = NSFont.systemFont(ofSize: 18, weight: .regular)
        tv.delegate = self

        scroll.documentView = tv
        win.contentView = scroll
        win.center()

        self.window = win
        self.textView = tv

        DistributedNotificationCenter.default().addObserver(
            self,
            selector: #selector(handleDistributedCommand(_:)),
            name: Self.cmdNotification,
            object: nil,
            suspensionBehavior: .deliverImmediately
        )

        bringEditorFront()
        focusGuardArmed = true
        writeSnapshot()

        timer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.pollFocusAndWriteSnapshot()
            }
        }
    }

    func textDidChange(_ notification: Notification) {
        writeSnapshot()
    }

    @objc nonisolated private func handleDistributedCommand(_ notification: Notification) {
        guard let cmd = notification.userInfo?["cmd"] as? String else { return }
        Task { @MainActor in
            self.executeCommand(cmd)
        }
    }

    private func executeCommand(_ cmd: String) {
        switch cmd {
        case "clear":
            textView.string = ""
            voxflowStoleFocus = false
            focusGuardArmed = true
            writeSnapshot()
        case "focus":
            bringEditorFront()
            voxflowStoleFocus = false
            focusGuardArmed = true
            writeSnapshot()
        case "paste":
            textView.paste(nil)
            writeSnapshot()
        case "quit":
            writeSnapshot()
            NSApplication.shared.terminate(nil)
        default:
            break
        }
    }

    private func bringEditorFront() {
        NSApplication.shared.activate()
        window.makeKeyAndOrderFront(nil)
        window.orderFrontRegardless()
        _ = window.makeFirstResponder(textView)
    }

    private func pollFocusAndWriteSnapshot() {
        let frontBundle = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? ""
        if focusGuardArmed && frontBundle == "com.voxflow.inputmethod.macos" {
            voxflowStoleFocus = true
        }
        writeSnapshot()
    }

    private func writeSnapshot() {
        let frontBundle = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "unknown"
        let isActive = NSApplication.shared.isActive
        let isKey = window?.isKeyWindow ?? false
        let body = textView?.string ?? ""
        let payload = [
            "FOCUS_ACTIVE=\(isActive)",
            "KEY_WINDOW=\(isKey)",
            "FRONTMOST_BUNDLE=\(frontBundle)",
            "VOXFLOW_STOLE_FOCUS=\(voxflowStoleFocus)",
            "---TEXT---",
            body
        ].joined(separator: "\n")
        try? Data(payload.utf8).write(to: outputURL, options: .atomic)
    }

    private func installMenuBar() {
        let mainMenu = NSMenu()

        let appMenuItem = NSMenuItem()
        mainMenu.addItem(appMenuItem)
        let appMenu = NSMenu()
        appMenu.addItem(
            withTitle: "Quit VoxFlowTestEditor",
            action: #selector(NSApplication.terminate(_:)),
            keyEquivalent: "q"
        )
        appMenuItem.submenu = appMenu

        let editMenuItem = NSMenuItem()
        mainMenu.addItem(editMenuItem)
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        editMenu.addItem(NSMenuItem.separator())
        editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        editMenu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        editMenuItem.submenu = editMenu

        NSApplication.shared.mainMenu = mainMenu
    }
}

@main
enum VoxFlowTestEditorMain {
    @MainActor
    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.regular)
        let delegate = TestEditorAppDelegate()
        app.delegate = delegate
        app.run()
    }
}
EOF

swiftc -parse-as-library -swift-version 6 -O \
    "${EDITOR_SWIFT_SRC}" \
    -framework AppKit \
    -o "${TEST_EDITOR_APP}/Contents/MacOS/VoxFlowTestEditor"
codesign --force --deep --sign - "${TEST_EDITOR_APP}"

IPC_SWIFT_SRC="${WORK_DIR}/VoxFlowE2EIPC.swift"
cat > "${IPC_SWIFT_SRC}" <<'EOF'
@preconcurrency import ApplicationServices
@preconcurrency import Carbon.HIToolbox
import Darwin
import Foundation

@main
enum VoxFlowE2EIPC {
    static func main() {
        let args = Array(CommandLine.arguments.dropFirst())
        guard let mode = args.first else {
            fputs("Usage: voxflow-e2e-ipc <editor-cmd|cgevent-f5|cgevent-cmd-v> [arg]\n", stderr)
            Darwin.exit(2)
        }
        switch mode {
        case "editor-cmd":
            let cmd = args.count > 1 ? args[1] : "focus"
            DistributedNotificationCenter.default().postNotificationName(
                Notification.Name("com.voxflow.testeditor.cmd"),
                object: nil,
                userInfo: ["cmd": cmd],
                deliverImmediately: true
            )
            _ = CFRunLoopRunInMode(CFRunLoopMode.defaultMode, 0.04, false)
        case "cgevent-f5":
            let holdMs = args.count > 1 ? (UInt32(args[1]) ?? 600) : 600
            guard let src = CGEventSource(stateID: .combinedSessionState),
                  let down = CGEvent(keyboardEventSource: src, virtualKey: CGKeyCode(kVK_F5), keyDown: true),
                  let up = CGEvent(keyboardEventSource: src, virtualKey: CGKeyCode(kVK_F5), keyDown: false)
            else {
                Darwin.exit(1)
            }
            down.post(tap: .cghidEventTap)
            usleep(holdMs * 1_000)
            up.post(tap: .cghidEventTap)
        case "cgevent-cmd-v":
            guard let src = CGEventSource(stateID: .combinedSessionState),
                  let down = CGEvent(keyboardEventSource: src, virtualKey: CGKeyCode(kVK_ANSI_V), keyDown: true),
                  let up = CGEvent(keyboardEventSource: src, virtualKey: CGKeyCode(kVK_ANSI_V), keyDown: false)
            else {
                Darwin.exit(1)
            }
            down.flags = .maskCommand
            up.flags = .maskCommand
            down.post(tap: .cghidEventTap)
            usleep(30_000)
            up.post(tap: .cghidEventTap)
        default:
            Darwin.exit(2)
        }
    }
}
EOF

swiftc -parse-as-library -swift-version 6 -O \
    "${IPC_SWIFT_SRC}" \
    -framework ApplicationServices \
    -framework Carbon \
    -framework Foundation \
    -o "${IPC_HELPER_BIN}"

log_step "3/6 Preparing test WAV fixtures, non-fatal TCC pre-seeding, and verifying VoxFlowMac --doctor"
ZH_WAV="${REPO_ROOT}/models/sense-voice-int8/test_wavs/zh.wav"
if [[ ! -s "${ZH_WAV}" ]]; then
    ZH_WAV="${HOME}/Library/Application Support/VoxFlow/models/sense-voice-int8/test_wavs/zh.wav"
fi
if [[ ! -s "${ZH_WAV}" ]]; then
    ZH_WAV="${WORK_DIR}/zh.wav"
    if ! curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 -o "${ZH_WAV}" \
        "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/test_wavs/zh.wav"; then
        LEI_FULL="${WORK_DIR}/lei-jun-test.wav"
        curl -fL --retry 3 -o "${LEI_FULL}" \
            "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/lei-jun-test.wav"
        python3 - "${LEI_FULL}" "${ZH_WAV}" 29.0 34.5 <<'PY'
import sys, wave
src, dst, t0, t1 = sys.argv[1], sys.argv[2], float(sys.argv[3]), float(sys.argv[4])
with wave.open(src, "rb") as r:
    sr = r.getframerate()
    r.setpos(min(int(t0 * sr), max(0, r.getnframes() - 1)))
    frames = r.readframes(int((t1 - t0) * sr))
    with wave.open(dst, "wb") as w:
        w.setparams(r.getparams())
        w.writeframes(frames)
PY
    fi
fi

OBAMA_RAW="${REPO_ROOT}/models/test-wavs/Obama.wav"
if [[ ! -s "${OBAMA_RAW}" ]]; then
    OBAMA_RAW="${WORK_DIR}/Obama-full.wav"
    curl -fL --retry 3 -o "${OBAMA_RAW}" \
        "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/Obama.wav"
fi
EN_WAV="${WORK_DIR}/Obama-7s.wav"
python3 - "${OBAMA_RAW}" "${EN_WAV}" 36.0 43.0 <<'PY'
import sys, wave
src, dst, t0, t1 = sys.argv[1], sys.argv[2], float(sys.argv[3]), float(sys.argv[4])
with wave.open(src, "rb") as r:
    sr = r.getframerate()
    start = min(int(t0 * sr), max(0, r.getnframes() - int(7.0 * sr)))
    r.setpos(max(0, start))
    frames = r.readframes(int((t1 - t0) * sr))
    with wave.open(dst, "wb") as w:
        w.setparams(r.getparams())
        w.writeframes(frames)
PY

seed_tcc_db_nonfatal() {
    local db_path="$1"
    local use_sudo="$2"
    [[ -f "${db_path}" ]] || return 0
    local sql="INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, indirect_object_identifier) VALUES ('kTCCServiceMicrophone', 'com.voxflow.inputmethod.macos', 0, 2, 4, 1, 'UNUSED'), ('kTCCServiceAccessibility', 'com.voxflow.inputmethod.macos', 0, 2, 4, 1, 'UNUSED');"
    if [[ "${use_sudo}" -eq 1 ]]; then
        sudo /usr/bin/sqlite3 "${db_path}" "${sql}" >/dev/null 2>&1 || true
    else
        /usr/bin/sqlite3 "${db_path}" "${sql}" >/dev/null 2>&1 || true
    fi
}
seed_tcc_db_nonfatal "${HOME}/Library/Application Support/com.apple.TCC/TCC.db" 0
seed_tcc_db_nonfatal "/Library/Application Support/com.apple.TCC/TCC.db" 1

VOXFLOW_TRIGGER_KEY=f5 "${VOXFLOW_BIN}" --doctor | tee "${DOCTOR_OUT}"

for required_key in \
    "version:" \
    "bundle_path:" \
    "running_pids:" \
    "stale_user_bundles:" \
    "speech_engine_backend:" \
    "coreml_models_ready:" \
    "ncnn_models_ready:" \
    "mic_permission:" \
    "accessibility_trusted:" \
    "trigger_shortcut:"; do
    if ! /usr/bin/grep -Fq "${required_key}" "${DOCTOR_OUT}"; then
        printf 'Missing expected key %s in --doctor output\n' "${required_key}" >&2
        exit 1
    fi
done

STALE_BUNDLES="$(/usr/bin/awk -F': ' '/^stale_user_bundles:/ {print $2; exit}' "${DOCTOR_OUT}")"
if [[ "${STALE_BUNDLES}" != "none" ]]; then
    printf 'Detected stale legacy user bundles: %s\n' "${STALE_BUNDLES}" >&2
    exit 1
fi

BACKEND_LINE="$(/usr/bin/awk -F': ' '/^speech_engine_backend:/ {print $2; exit}' "${DOCTOR_OUT}")"
if [[ "${BACKEND_LINE}" == speech_framework_fallback* ]]; then
    log_step "Staging local multilingual ncnn weights for virtualized host without hardware ANE"
    if [[ ! -s "${REPO_ROOT}/models/sense-voice-int8/model.ncnn.bin" ]]; then
        bash "${REPO_ROOT}/scripts/fetch-models.sh"
    fi
    USER_NCNN_DIR="${HOME}/Library/Application Support/VoxFlow/models"
    mkdir -p "$(dirname "${USER_NCNN_DIR}")"
    rm -rf "${USER_NCNN_DIR}"
    cp -R "${REPO_ROOT}/models" "${USER_NCNN_DIR}"
    VOXFLOW_TRIGGER_KEY=f5 "${VOXFLOW_BIN}" --doctor | tee "${DOCTOR_OUT}"
fi

COREML_READY="$(/usr/bin/awk -F': ' '/^coreml_models_ready:/ {print $2; exit}' "${DOCTOR_OUT}")"
NCNN_READY="$(/usr/bin/awk -F': ' '/^ncnn_models_ready:/ {print $2; exit}' "${DOCTOR_OUT}")"
if [[ "${COREML_READY}" != "true" && "${NCNN_READY}" != "true" ]]; then
    printf 'Neither CoreML ANE nor ncnn models are ready on disk\n' >&2
    exit 1
fi

MIC_PERM="$(/usr/bin/awk -F': ' '/^mic_permission:/ {print $2; exit}' "${DOCTOR_OUT}")"
AX_TRUSTED="$(/usr/bin/awk -F': ' '/^accessibility_trusted:/ {print $2; exit}' "${DOCTOR_OUT}")"
printf 'Detected TCC permissions: mic_permission=%s accessibility_trusted=%s\n' "${MIC_PERM}" "${AX_TRUSTED}"

log_step "4/6 Launching VoxFlowTestEditor.app in Aqua desktop session"
/bin/launchctl bootout "gui/$(id -u)/com.voxflow.macos.agent" >/dev/null 2>&1 || true
/usr/bin/killall VoxFlowMac >/dev/null 2>&1 || true
/usr/bin/killall VoxFlowTestEditor >/dev/null 2>&1 || true
sleep 0.4

/usr/bin/open -a "${TEST_EDITOR_APP}"
for _ in $(seq 1 40); do
    if [[ -f "${EDITOR_OUT_FILE}" ]] && [[ "$(editor_meta_field FRONTMOST_BUNDLE)" == "com.voxflow.testeditor" ]]; then
        break
    fi
    sleep 0.25
done
if [[ ! -f "${EDITOR_OUT_FILE}" ]]; then
    printf 'VoxFlowTestEditor.app failed to create %s\n' "${EDITOR_OUT_FILE}" >&2
    exit 1
fi

focus_and_clear_editor() {
    /usr/bin/open -a "${TEST_EDITOR_APP}"
    "${IPC_HELPER_BIN}" editor-cmd focus
    "${IPC_HELPER_BIN}" editor-cmd clear
    for _ in $(seq 1 25); do
        if [[ "$(editor_meta_field FRONTMOST_BUNDLE)" == "com.voxflow.testeditor" ]] \
            && [[ -z "$(editor_text_body)" ]]; then
            return 0
        fi
        sleep 0.2
    done
}

verify_no_focus_steal() {
    local phase_label="$1"
    local stole
    stole="$(editor_meta_field VOXFLOW_STOLE_FOCUS)"
    local front
    front="$(editor_meta_field FRONTMOST_BUNDLE)"
    if [[ "${stole}" == "true" || "${front}" == "com.voxflow.inputmethod.macos" ]]; then
        printf '[FAIL] NoFocusSteal violated during %s (VOXFLOW_STOLE_FOCUS=%s FRONTMOST_BUNDLE=%s)\n' \
            "${phase_label}" "${stole}" "${front}" >&2
        exit 1
    fi
    if ! /usr/bin/pgrep -x VoxFlowMac >/dev/null 2>&1; then
        printf '[FAIL] VoxFlowMac exited unexpectedly during %s\n' "${phase_label}" >&2
        exit 1
    fi
}

verify_or_paste_committed_output() {
    local scenario_label="$1"
    local lang="$2"
    local sentinel="$3"
    local committed_text=""

    if [[ "${AX_TRUSTED}" == "true" ]]; then
        for _ in $(seq 1 40); do
            committed_text="$(editor_text_body)"
            if [[ -n "${committed_text}" ]]; then
                break
            fi
            sleep 0.25
        done
    else
        local clip=""
        for _ in $(seq 1 40); do
            clip="$(/usr/bin/pbpaste 2>/dev/null || true)"
            if [[ -n "${clip}" && "${clip}" != "${sentinel}" ]]; then
                break
            fi
            sleep 0.25
        done
        if [[ -z "${clip}" || "${clip}" == "${sentinel}" ]]; then
            printf '[FAIL] %s: AXIsProcessTrusted()==false and NSPasteboard did not receive fallback transcript (pbpaste=%s)\n' \
                "${scenario_label}" "${clip}" >&2
            exit 1
        fi
        printf '[OK] %s: NSPasteboard rescued transcript under untrusted Accessibility: %s\n' "${scenario_label}" "${clip}"
        "${IPC_HELPER_BIN}" cgevent-cmd-v || true
        sleep 0.4
        committed_text="$(editor_text_body)"
        if [[ -z "${committed_text}" ]]; then
            "${IPC_HELPER_BIN}" editor-cmd paste
            for _ in $(seq 1 20); do
                committed_text="$(editor_text_body)"
                if [[ -n "${committed_text}" ]]; then
                    break
                fi
                sleep 0.2
            done
        fi
    fi

    if [[ "${lang}" == "zh" ]]; then
        assert_contains_chinese_keywords "${scenario_label}" "${committed_text}"
    else
        assert_contains_english_keywords "${scenario_label}" "${committed_text}"
    fi
    verify_no_focus_steal "${scenario_label}"
}

ACOUSTIC_BLACKHOLE_VERIFIED=0
if [[ "${MIC_PERM}" == "authorized" ]]; then
    log_step "5a/6 Testing live BlackHole 2ch acoustic loopback (afplay -> CoreAudio 48kHz 2ch discrete input)"
    VOXFLOW_TRIGGER_KEY=f5 VOXFLOW_SUPPRESS_WELCOME=1 VOXFLOW_DISABLE_AUTO_MODEL_FETCH=1 "${VOXFLOW_BIN}" >/dev/null 2>&1 &
    sleep 2.5
    focus_and_clear_editor
    printf 'VOXFLOW_BH_CLIPBOARD_SENTINEL' | /usr/bin/pbcopy

    "${VOXFLOW_BIN}" --start
    sleep 0.3
    /usr/bin/afplay "${ZH_WAV}" &
    AFPLAY_PID=$!
    sleep 1.5
    /usr/sbin/screencapture -x "${SCREENSHOT_OUT}"
    verify_no_focus_steal "BlackHole-afplay-capturing"
    wait "${AFPLAY_PID}" || true
    sleep 0.3
    "${VOXFLOW_BIN}" --stop
    sleep 1.5

    BH_EDITOR_TEXT="$(editor_text_body)"
    BH_CLIP_TEXT="$(/usr/bin/pbpaste 2>/dev/null || true)"
    if [[ -n "${BH_EDITOR_TEXT}" ]] || [[ -n "${BH_CLIP_TEXT}" && "${BH_CLIP_TEXT}" != "VOXFLOW_BH_CLIPBOARD_SENTINEL" ]]; then
        verify_or_paste_committed_output "BlackHole-2ch-Acoustic-Mandarin" "zh" "VOXFLOW_BH_CLIPBOARD_SENTINEL"
        ACOUSTIC_BLACKHOLE_VERIFIED=1
    else
        printf 'Note: CoreAudio VM input returned digital silence despite mic_permission=authorized; running VOXFLOW_CI_AUDIO_WAV_PATH 48kHz 2ch stereo verification.\n'
    fi
    /usr/bin/killall VoxFlowMac >/dev/null 2>&1 || true
    sleep 0.4
fi

log_step "5b/6 Running live Aqua VoxFlow.app E2E (Mandarin zh.wav + English Obama.wav + NoFocusSteal + Screenshot)"
cp -f "${ZH_WAV}" "${CI_ACTIVE_WAV}"
VOXFLOW_TRIGGER_KEY=f5 \
VOXFLOW_SUPPRESS_WELCOME=1 \
VOXFLOW_DISABLE_AUTO_MODEL_FETCH=1 \
VOXFLOW_CI_AUDIO_WAV_PATH="${CI_ACTIVE_WAV}" \
    "${VOXFLOW_BIN}" >/dev/null 2>&1 &

for _ in $(seq 1 30); do
    if /usr/bin/pgrep -x VoxFlowMac >/dev/null 2>&1; then
        break
    fi
    sleep 0.2
done
sleep 2.2

VOXFLOW_TRIGGER_KEY=f5 "${VOXFLOW_BIN}" --doctor | tee "${DOCTOR_OUT}"
RUNNING_PIDS="$(/usr/bin/awk -F': ' '/^running_pids:/ {print $2; exit}' "${DOCTOR_OUT}")"
if [[ "${RUNNING_PIDS}" == "none" || -z "${RUNNING_PIDS}" ]]; then
    printf 'Expected live VoxFlowMac PID in --doctor running_pids, got: %s\n' "${RUNNING_PIDS}" >&2
    exit 1
fi

focus_and_clear_editor
printf 'VOXFLOW_ZH_CLIPBOARD_SENTINEL' | /usr/bin/pbcopy

"${VOXFLOW_BIN}" --start
sleep 1.4
/usr/sbin/screencapture -x "${SCREENSHOT_OUT}"
verify_no_focus_steal "Mandarin-capturing-HUD"
sleep 4.6
"${VOXFLOW_BIN}" --stop

verify_or_paste_committed_output "Aqua-E2E-Mandarin-StartStop" "zh" "VOXFLOW_ZH_CLIPBOARD_SENTINEL"

if [[ "${AX_TRUSTED}" == "true" ]]; then
    log_step "5c/6 Testing physical Carbon CGEvent F5 Hold-to-Talk into VoxFlowTestEditor.app"
    cp -f "${ZH_WAV}" "${CI_ACTIVE_WAV}"
    focus_and_clear_editor
    "${IPC_HELPER_BIN}" cgevent-f5 5900
    verify_or_paste_committed_output "Aqua-E2E-Carbon-F5-HoldToTalk" "zh" "VOXFLOW_F5_SENTINEL"
fi

log_step "6/6 Testing English utterance via --toggle (Hands-Free start + commit without cancel)"
cp -f "${EN_WAV}" "${CI_ACTIVE_WAV}"
focus_and_clear_editor
printf 'VOXFLOW_EN_CLIPBOARD_SENTINEL' | /usr/bin/pbcopy

"${VOXFLOW_BIN}" --toggle
sleep 0.8
verify_no_focus_steal "English-toggle-capturing"
sleep 6.8
"${VOXFLOW_BIN}" --toggle

verify_or_paste_committed_output "Aqua-E2E-English-ToggleCommit" "en" "VOXFLOW_EN_CLIPBOARD_SENTINEL"

if [[ ! -s "${SCREENSHOT_OUT}" ]]; then
    printf 'Expected non-empty desktop screenshot at %s\n' "${SCREENSHOT_OUT}" >&2
    exit 1
fi
SCREENSHOT_BYTES="$(/usr/bin/stat -f '%z' "${SCREENSHOT_OUT}")"
if [[ "${SCREENSHOT_BYTES}" -lt 4096 ]]; then
    printf 'Screenshot at %s is unexpectedly small (%s bytes)\n' "${SCREENSHOT_OUT}" "${SCREENSHOT_BYTES}" >&2
    exit 1
fi

E2E_FAILED=0
printf '\n[PASS] macOS Aqua Desktop E2E verified (BlackHole2ch=active, acoustic_loopback=%s, ax_trusted=%s, screenshot=%s [%s bytes])\n' \
    "${ACOUSTIC_BLACKHOLE_VERIFIED}" "${AX_TRUSTED}" "${SCREENSHOT_OUT}" "${SCREENSHOT_BYTES}"
