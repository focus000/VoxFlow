#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_BUNDLE="${SCRIPT_DIR}/build/VoxFlow.app"
VERSION="${VOXFLOW_VERSION:-v0.1.1}"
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

if [[ ! -d "${APP_BUNDLE}" ]]; then
    VOXFLOW_VERSION="${VERSION}" "${SCRIPT_DIR}/build-macos.sh"
fi

codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"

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

mkdir -p "${PKG_ROOT}" "${PKG_SCRIPTS}"
ditto "${APP_BUNDLE}" "${PKG_ROOT}/VoxFlow.app"

cat > "${PKG_SCRIPTS}/postinstall" <<'EOF'
#!/bin/bash
set -e

TARGET_APP="/Library/Input Methods/VoxFlow.app"
HELPER_BIN="${TARGET_APP}/Contents/MacOS/voxflow-register-ime"

if [[ -d "${TARGET_APP}" ]]; then
    /usr/bin/xattr -dr com.apple.quarantine "${TARGET_APP}" 2>/dev/null || true
    /bin/chmod -R a+rX "${TARGET_APP}" 2>/dev/null || true
fi

if [[ -x "${HELPER_BIN}" ]]; then
    "${HELPER_BIN}" "${TARGET_APP}" >/dev/null 2>&1 || true

    CONSOLE_USER="$(/usr/bin/stat -f '%Su' /dev/console 2>/dev/null || true)"
    if [[ -n "${CONSOLE_USER}" && "${CONSOLE_USER}" != "root" && "${CONSOLE_USER}" != "loginwindow" ]]; then
        CONSOLE_UID="$(/usr/bin/id -u "${CONSOLE_USER}" 2>/dev/null || true)"
        if [[ -n "${CONSOLE_UID}" ]]; then
            /bin/launchctl asuser "${CONSOLE_UID}" /usr/bin/sudo -u "${CONSOLE_USER}" \
                "${HELPER_BIN}" "${TARGET_APP}" >/dev/null 2>&1 || true
        fi
    fi
fi

/usr/bin/killall -HUP VoxFlowMac 2>/dev/null || true
exit 0
EOF
chmod 0755 "${PKG_SCRIPTS}/postinstall"

COMPONENT_PLIST="${WORK_DIR}/component.plist"
pkgbuild --analyze --root "${PKG_ROOT}" "${COMPONENT_PLIST}"
/usr/libexec/PlistBuddy -c "Set :0:BundleIsRelocatable false" "${COMPONENT_PLIST}" 2>/dev/null || true

pkgbuild \
    --root "${PKG_ROOT}" \
    --component-plist "${COMPONENT_PLIST}" \
    --scripts "${PKG_SCRIPTS}" \
    --identifier "com.voxflow.inputmethod.macos.pkg" \
    --version "${CLEAN_VERSION}" \
    --install-location "/Library/Input Methods" \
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
ditto "${APP_BUNDLE}" "${DMG_STAGE}/VoxFlow.app"
cp -f "${PKG_OUT}" "${DMG_STAGE}/VoxFlow-Installer.pkg"
ln -s "/Library/Input Methods" "${DMG_STAGE}/Input Methods"

cat > "${DMG_STAGE}/README.txt" <<EOF
VoxFlow ${VERSION} (macOS 15+ Universal arm64 + x86_64)

Recommended 1-Click Install:
  1. Double-click VoxFlow-Installer.pkg (or right-click -> Open on unnotarized builds).
  2. VoxFlow installs into /Library/Input Methods/VoxFlow.app and registers automatically in your macOS Input Sources menu.
  3. Select VoxFlow from the menu bar Input Sources icon, then hold Fn in any text field to speak.

Manual Bundle Install:
  Drag VoxFlow.app into the "Input Methods" folder shortcut (or ~/Library/Input Methods/), then select VoxFlow in System Settings -> Keyboard -> Input Sources.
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
