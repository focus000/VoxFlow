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

mkdir -p "${PKG_ROOT}/Library/Input Methods" "${PKG_ROOT}/Applications" "${PKG_SCRIPTS}"
ditto "${APP_BUNDLE}" "${PKG_ROOT}/Library/Input Methods/VoxFlow.app"
ditto "${LAUNCHER_BUNDLE}" "${PKG_ROOT}/Applications/VoxFlow.app"

cat > "${PKG_SCRIPTS}/preinstall" <<'EOF'
#!/bin/bash
set -e

IME_APP="/Library/Input Methods/VoxFlow.app"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"

/usr/bin/killall VoxFlowMac 2>/dev/null || true
for _ in 1 2 3 4 5 6 7 8 9 10; do
    /usr/bin/pgrep -x VoxFlowMac >/dev/null 2>&1 || break
    /bin/sleep 0.1
done
/usr/bin/killall -9 VoxFlowMac 2>/dev/null || true

if [[ -d "${IME_APP}" ]]; then
    if [[ -x "${LSREGISTER}" ]]; then
        "${LSREGISTER}" -u "${IME_APP}" >/dev/null 2>&1 || true
    fi
    /bin/rm -rf "${IME_APP}" 2>/dev/null || true
fi

exit 0
EOF
chmod 0755 "${PKG_SCRIPTS}/preinstall"

cat > "${PKG_SCRIPTS}/postinstall" <<'EOF'
#!/bin/bash
set -e

IME_APP="/Library/Input Methods/VoxFlow.app"
LAUNCHER_APP="/Applications/VoxFlow.app"
HELPER_BIN="${IME_APP}/Contents/MacOS/voxflow-register-ime"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"

for bundle in "${IME_APP}" "${LAUNCHER_APP}"; do
    if [[ -d "${bundle}" ]]; then
        /usr/bin/xattr -dr com.apple.quarantine "${bundle}" 2>/dev/null || true
        /bin/chmod -R a+rX "${bundle}" 2>/dev/null || true
    fi
done

CONSOLE_USER="${SUDO_USER:-}"
if [[ -z "${CONSOLE_USER}" || "${CONSOLE_USER}" == "root" ]]; then
    CONSOLE_USER="$(/usr/bin/stat -f '%Su' /dev/console 2>/dev/null || true)"
fi
CONSOLE_UID=""
CONSOLE_HOME=""
if [[ -n "${CONSOLE_USER}" && "${CONSOLE_USER}" != "root" && "${CONSOLE_USER}" != "loginwindow" && "${CONSOLE_USER}" != "_mbsetupuser" ]]; then
    CONSOLE_UID="$(/usr/bin/id -u "${CONSOLE_USER}" 2>/dev/null || true)"
    CONSOLE_HOME="$(/usr/bin/dscl . -read "/Users/${CONSOLE_USER}" NFSHomeDirectory 2>/dev/null | /usr/bin/awk '{print $2}' || true)"
fi

/usr/bin/killall VoxFlowMac 2>/dev/null || true
for _ in 1 2 3 4 5 6 7 8 9 10; do
    /usr/bin/pgrep -x VoxFlowMac >/dev/null 2>&1 || break
    /bin/sleep 0.1
done
/usr/bin/killall -9 VoxFlowMac 2>/dev/null || true

if [[ -n "${CONSOLE_HOME}" && -d "${CONSOLE_HOME}" ]]; then
    for stale_user_bundle in "${CONSOLE_HOME}/Applications/VoxFlow.app" "${CONSOLE_HOME}/Library/Input Methods/VoxFlow.app"; do
        if [[ -d "${stale_user_bundle}" ]]; then
            if [[ -x "${LSREGISTER}" ]]; then
                "${LSREGISTER}" -u "${stale_user_bundle}" >/dev/null 2>&1 || true
                if [[ -n "${CONSOLE_UID}" ]]; then
                    /bin/launchctl asuser "${CONSOLE_UID}" "${LSREGISTER}" -u "${stale_user_bundle}" >/dev/null 2>&1 || true
                fi
            fi
            /bin/rm -rf "${stale_user_bundle}" 2>/dev/null || true
        fi
    done
fi

if [[ -d "${IME_APP}" ]]; then
    /usr/bin/xattr -d "com.apple.lastuseddate#PS" "${IME_APP}" 2>/dev/null || true
    /usr/bin/xattr -d "com.apple.metadata:kMDItemLastUsedDate" "${IME_APP}" 2>/dev/null || true
fi

if [[ -x "${LSREGISTER}" ]]; then
    "${LSREGISTER}" -u "${IME_APP}" >/dev/null 2>&1 || true
    "${LSREGISTER}" -f "${LAUNCHER_APP}" >/dev/null 2>&1 || true
    if [[ -n "${CONSOLE_UID}" ]]; then
        /bin/launchctl asuser "${CONSOLE_UID}" "${LSREGISTER}" -u "${IME_APP}" >/dev/null 2>&1 || true
        /bin/launchctl asuser "${CONSOLE_UID}" "${LSREGISTER}" -f "${LAUNCHER_APP}" >/dev/null 2>&1 || true
    fi
fi

if [[ -x "${HELPER_BIN}" ]]; then
    "${HELPER_BIN}" "${IME_APP}" >/dev/null 2>&1 || true
    if [[ -n "${CONSOLE_UID}" ]]; then
        /bin/launchctl asuser "${CONSOLE_UID}" /usr/bin/sudo -u "${CONSOLE_USER}" \
            "${HELPER_BIN}" "${IME_APP}" >/dev/null 2>&1 || true
    fi
fi

if [[ -d "${IME_APP}" ]] && /usr/bin/codesign -dv "${IME_APP}" 2>&1 | /usr/bin/grep -q "TeamIdentifier=not set"; then
    /usr/bin/tccutil reset Accessibility com.voxflow.inputmethod.macos 2>/dev/null || true
fi

if [[ -n "${CONSOLE_UID}" && -x "${IME_APP}/Contents/MacOS/VoxFlowMac" ]]; then
    /bin/launchctl asuser "${CONSOLE_UID}" /usr/bin/sudo -u "${CONSOLE_USER}" \
        "${IME_APP}/Contents/MacOS/VoxFlowMac" --open-welcome </dev/null >/dev/null 2>&1 &
fi

exit 0
EOF
chmod 0755 "${PKG_SCRIPTS}/postinstall"

COMPONENT_PLIST="${WORK_DIR}/component.plist"
pkgbuild --analyze --root "${PKG_ROOT}" "${COMPONENT_PLIST}"
for idx in 0 1 2; do
    if /usr/libexec/PlistBuddy -c "Print :${idx}:RootRelativeBundlePath" "${COMPONENT_PLIST}" >/dev/null 2>&1; then
        /usr/libexec/PlistBuddy -c "Set :${idx}:BundleIsRelocatable false" "${COMPONENT_PLIST}" 2>/dev/null || true
        /usr/libexec/PlistBuddy -c "Set :${idx}:BundleOverwriteAction upgrade" "${COMPONENT_PLIST}" 2>/dev/null || \
            /usr/libexec/PlistBuddy -c "Add :${idx}:BundleOverwriteAction string upgrade" "${COMPONENT_PLIST}" 2>/dev/null || true
    fi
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
  3. Grant Microphone and Accessibility permissions in the Welcome window, hold Option+Space (or Right Option / Fn Hold), and speak Chinese or English in any text field.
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
