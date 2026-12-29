#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_BUNDLE="${SCRIPT_DIR}/build/VoxFlow.app"
LAUNCHER_BUNDLE="${SCRIPT_DIR}/build/Applications/VoxFlow.app"
VERSION="${VOXFLOW_VERSION:-v$(sed -n 's/^version = "\(.*\)"/\1/p' "${SCRIPT_DIR}/../../Cargo.toml" | head -n 1)}"
OUT_DIR="${VOXFLOW_MACOS_DIST_DIR:-${SCRIPT_DIR}/dist}"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            VERSION="$2"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="$2"
            shift 2
            ;;
        --app)
            APP_BUNDLE="$2"
            shift 2
            ;;
        --launcher)
            LAUNCHER_BUNDLE="$2"
            shift 2
            ;;
        *)
            printf 'package-macos.sh: unknown option %s\n' "$1" >&2
            exit 2
            ;;
    esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
    printf 'package-macos.sh requires macOS 15+. Current host: %s\n' "$(uname -s)" >&2
    exit 1
fi

if [[ "${VERSION}" != v* ]]; then
    VERSION="v${VERSION}"
fi
CLEAN_VERSION="${VERSION#v}"

if [[ ! -d "${APP_BUNDLE}" || ! -d "${LAUNCHER_BUNDLE}" ]]; then
    VOXFLOW_VERSION="${VERSION}" "${SCRIPT_DIR}/build-macos.sh"
fi

codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"
codesign --verify --deep --strict --verbose=2 "${LAUNCHER_BUNDLE}"

mkdir -p "${OUT_DIR}"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vf-mac-pkg.XXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

PKG_ROOT="${WORK_DIR}/pkg-root"
PKG_SCRIPTS="${WORK_DIR}/pkg-scripts"
COMPONENT_PKG="${WORK_DIR}/VoxFlowComponent.pkg"
DIST_XML="${WORK_DIR}/Distribution.xml"
PKG_NAME="VoxFlow-${VERSION}-macos-universal.pkg"
DMG_NAME="VoxFlow-${VERSION}-macos-universal.dmg"
PKG_OUT="${OUT_DIR}/${PKG_NAME}"
DMG_OUT="${OUT_DIR}/${DMG_NAME}"

mkdir -p "${PKG_ROOT}/Library/Input Methods" "${PKG_ROOT}/Applications" "${PKG_ROOT}/Library/LaunchAgents" "${PKG_SCRIPTS}"
ditto "${APP_BUNDLE}" "${PKG_ROOT}/Library/Input Methods/VoxFlow.app"
ditto "${LAUNCHER_BUNDLE}" "${PKG_ROOT}/Applications/VoxFlow.app"

cat > "${PKG_ROOT}/Library/LaunchAgents/com.voxflow.macos.agent.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.voxflow.macos.agent</string>
    <key>ProgramArguments</key>
    <array>
        <string>/Library/Input Methods/VoxFlow.app/Contents/MacOS/VoxFlowMac</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
EOF
chmod 0644 "${PKG_ROOT}/Library/LaunchAgents/com.voxflow.macos.agent.plist"

cat > "${PKG_SCRIPTS}/postinstall" <<'EOF'
#!/bin/bash
set -e

IME_APP="/Library/Input Methods/VoxFlow.app"
LAUNCHER_APP="/Applications/VoxFlow.app"
LAUNCH_AGENT_PLIST="/Library/LaunchAgents/com.voxflow.macos.agent.plist"
HELPER_BIN="${IME_APP}/Contents/MacOS/voxflow-register-ime"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"

for bundle in "${IME_APP}" "${LAUNCHER_APP}"; do
    if [[ -d "${bundle}" ]]; then
        /usr/bin/xattr -dr com.apple.quarantine "${bundle}" 2>/dev/null || true
        /bin/chmod -R a+rX "${bundle}" 2>/dev/null || true
    fi
done

if [[ -f "${LAUNCH_AGENT_PLIST}" ]]; then
    /usr/sbin/chown root:wheel "${LAUNCH_AGENT_PLIST}" 2>/dev/null || true
    /bin/chmod 0644 "${LAUNCH_AGENT_PLIST}" 2>/dev/null || true
fi

CONSOLE_USER="$(/usr/bin/stat -f '%Su' /dev/console 2>/dev/null || true)"
CONSOLE_UID=""
if [[ -n "${CONSOLE_USER}" && "${CONSOLE_USER}" != "root" && "${CONSOLE_USER}" != "loginwindow" && "${CONSOLE_USER}" != "_mbsetupuser" ]]; then
    CONSOLE_UID="$(/usr/bin/id -u "${CONSOLE_USER}" 2>/dev/null || true)"
fi

if [[ -n "${CONSOLE_UID}" && -f "${LAUNCH_AGENT_PLIST}" ]]; then
    /bin/launchctl bootout "gui/${CONSOLE_UID}/com.voxflow.macos.agent" >/dev/null 2>&1 || true
fi

/usr/bin/killall VoxFlowMac 2>/dev/null || true
/bin/sleep 0.2

if [[ -n "${CONSOLE_USER}" && -d "/Users/${CONSOLE_USER}" ]]; then
    for legacy_bundle in \
        "/Users/${CONSOLE_USER}/Library/Input Methods/VoxFlow.app" \
        "/Users/${CONSOLE_USER}/Applications/VoxFlow.app"; do
        if [[ -d "${legacy_bundle}" ]]; then
            if [[ -x "${LSREGISTER}" ]]; then
                "${LSREGISTER}" -u "${legacy_bundle}" >/dev/null 2>&1 || true
            fi
            /bin/rm -rf "${legacy_bundle}" 2>/dev/null || true
        fi
    done
fi

if [[ -x "${LSREGISTER}" ]]; then
    "${LSREGISTER}" -f "${LAUNCHER_APP}" >/dev/null 2>&1 || true
    "${LSREGISTER}" -f "${IME_APP}" >/dev/null 2>&1 || true
fi

if [[ -x "${HELPER_BIN}" ]]; then
    "${HELPER_BIN}" "${IME_APP}" >/dev/null 2>&1 || true
    if [[ -n "${CONSOLE_UID}" ]]; then
        /bin/launchctl asuser "${CONSOLE_UID}" /usr/bin/sudo -u "${CONSOLE_USER}" \
            "${HELPER_BIN}" "${IME_APP}" >/dev/null 2>&1 || true
    fi
fi

if [[ -n "${CONSOLE_UID}" && -d "${IME_APP}" ]]; then
    if [[ -f "${LAUNCH_AGENT_PLIST}" ]]; then
        /bin/launchctl bootstrap "gui/${CONSOLE_UID}" "${LAUNCH_AGENT_PLIST}" >/dev/null 2>&1 || true
    fi
    /bin/launchctl asuser "${CONSOLE_UID}" /usr/bin/open -a "${IME_APP}" --args --open-welcome >/dev/null 2>&1 || true
fi

exit 0
EOF
chmod 0755 "${PKG_SCRIPTS}/postinstall"

COMPONENT_PLIST="${WORK_DIR}/component.plist"
pkgbuild --analyze --root "${PKG_ROOT}" "${COMPONENT_PLIST}"
for idx in 0 1 2; do
    /usr/libexec/PlistBuddy -c "Set :${idx}:BundleIsRelocatable false" "${COMPONENT_PLIST}" 2>/dev/null || true
done

pkgbuild \
    --root "${PKG_ROOT}" \
    --component-plist "${COMPONENT_PLIST}" \
    --scripts "${PKG_SCRIPTS}" \
    --identifier "com.voxflow.inputmethod.macos.pkg" \
    --version "${CLEAN_VERSION}" \
    --install-location "/" \
    "${COMPONENT_PKG}"

cat > "${DIST_XML}" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
    <title>VoxFlow ${VERSION}</title>
    <organization>com.voxflow</organization>
    <domains enable_localSystem="true" enable_anywhere="false" enable_currentUserHome="false"/>
    <options customize="never" require-scripts="true" hostArchitectures="x86_64,arm64"/>
    <choices-outline>
        <line choice="default">
            <line choice="com.voxflow.inputmethod.macos.pkg"/>
        </line>
    </choices-outline>
    <choice id="default"/>
    <choice id="com.voxflow.inputmethod.macos.pkg" visible="false">
        <pkg-ref id="com.voxflow.inputmethod.macos.pkg"/>
    </choice>
    <pkg-ref id="com.voxflow.inputmethod.macos.pkg" version="${CLEAN_VERSION}" onConclusion="none">VoxFlowComponent.pkg</pkg-ref>
</installer-gui-script>
EOF

rm -f "${PKG_OUT}"
if [[ -n "${VOXFLOW_INSTALLER_IDENTITY:-}" ]]; then
    productbuild \
        --distribution "${DIST_XML}" \
        --package-path "${WORK_DIR}" \
        --sign "${VOXFLOW_INSTALLER_IDENTITY}" \
        "${PKG_OUT}"
else
    productbuild \
        --distribution "${DIST_XML}" \
        --package-path "${WORK_DIR}" \
        "${PKG_OUT}"
fi

notarize_and_staple() {
    local artifact="$1"
    if [[ -n "${APPLE_NOTARY_KEY_PATH:-}" && -n "${APPLE_NOTARY_KEY_ID:-}" && -n "${APPLE_NOTARY_ISSUER_ID:-}" ]]; then
        xcrun notarytool submit "${artifact}" \
            --key "${APPLE_NOTARY_KEY_PATH}" \
            --key-id "${APPLE_NOTARY_KEY_ID}" \
            --issuer "${APPLE_NOTARY_ISSUER_ID}" \
            --wait --timeout 30m
        xcrun stapler staple "${artifact}"
        xcrun stapler validate "${artifact}"
    elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_APP_SPECIFIC_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]]; then
        xcrun notarytool submit "${artifact}" \
            --apple-id "${APPLE_ID}" \
            --password "${APPLE_APP_SPECIFIC_PASSWORD}" \
            --team-id "${APPLE_TEAM_ID}" \
            --wait --timeout 30m
        xcrun stapler staple "${artifact}"
        xcrun stapler validate "${artifact}"
    fi
}

if [[ -n "${VOXFLOW_INSTALLER_IDENTITY:-}" ]]; then
    notarize_and_staple "${PKG_OUT}"
fi

DMG_STAGE="${WORK_DIR}/dmg-stage"
mkdir -p "${DMG_STAGE}"
cp -f "${PKG_OUT}" "${DMG_STAGE}/VoxFlow-Installer.pkg"

cat > "${DMG_STAGE}/README.txt" <<EOF
VoxFlow ${VERSION} (macOS 15+ Universal arm64 + x86_64)

1-Click Launchpad + Input Method Install:
  1. Double-click VoxFlow-Installer.pkg (or right-click -> Open on unnotarized builds).
  2. The installer places VoxFlow in /Applications/VoxFlow.app (visible in Launchpad and Spotlight), installs the InputMethodKit engine in /Library/Input Methods/VoxFlow.app, registers VoxFlow in macOS Input Sources, and opens the Welcome to VoxFlow window automatically.
  3. Click "Allow Microphone & On-Device Speech" in the Welcome window, pick F5 or Fn (Hold) as your trigger key, and speak Chinese or English in any text field.
EOF

rm -f "${DMG_OUT}"
hdiutil create \
    -volname "VoxFlow" \
    -srcfolder "${DMG_STAGE}" \
    -ov \
    -format UDZO \
    "${DMG_OUT}"

SIGN_IDENTITY="${VOXFLOW_CODESIGN_IDENTITY:--}"
if [[ "${SIGN_IDENTITY}" != "-" ]]; then
    codesign --force --timestamp --sign "${SIGN_IDENTITY}" "${DMG_OUT}"
    notarize_and_staple "${DMG_OUT}"
fi

printf 'Packaged macOS installers:\n  PKG: %s\n  DMG: %s\n' "${PKG_OUT}" "${DMG_OUT}"
