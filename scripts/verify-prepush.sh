#!/usr/bin/env bash
set -euo pipefail

export CARGO_NET_OFFLINE=true

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
SKIP_LINUX=0
LINUX_HOST="${VOXFLOW_LINUX_HOST:-kkwinds@omarchy.local}"
LINUX_DIR="${VOXFLOW_LINUX_DIR:-~/VoxFlow}"

for arg in "$@"; do
    case "${arg}" in
        --skip-linux)
            SKIP_LINUX=1
            ;;
        --syntax-check)
            bash -n "$0"
            printf 'PASS verify-prepush.sh syntax check\n'
            exit 0
            ;;
        *)
            printf 'Unknown option: %s\nUsage: %s [--skip-linux] [--syntax-check]\n' "${arg}" "$0" >&2
            exit 2
            ;;
    esac
done

cd "${REPO_ROOT}"

VERSION="v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"

RUSTFLAGS="-D warnings" cargo test \
    --manifest-path platforms/windows/voxflow-win-app/Cargo.toml \
    --locked --offline --lib --release

RUSTFLAGS="-D warnings" cargo test --locked --offline --release \
    -p voxflow-types \
    -p voxflow-dict \
    -p voxflow-ctx \
    -p voxflow-polish \
    -p voxflow-hw \
    -p voxflow-bean \
    -p voxflow-core \
    -p voxflow-audio \
    -p voxflow-asr \
    -p voxflow-ffi

cargo run --locked --offline --release -p voxflow-bench -- eval-25
cargo run --locked --offline --release -p voxflow-bench -- statechart-stress
python3 scripts/export_coreml_ane.py --self-test

./platforms/ios/build-ios.sh
IOS_DD="/tmp/vf-ios-prepush.$$"
rm -rf "${IOS_DD}"
if command -v xcodegen >/dev/null 2>&1; then
    xcodebuild \
        -project platforms/ios/VoxFlowIOS.xcodeproj \
        -scheme VoxFlowApp \
        -configuration Release \
        -sdk iphoneos \
        -derivedDataPath "${IOS_DD}" \
        CODE_SIGNING_ALLOWED=NO \
        CODE_SIGNING_REQUIRED=NO \
        CODE_SIGN_IDENTITY="" \
        AD_HOC_CODE_SIGNING_ALLOWED=YES \
        build >/dev/null
else
    (
        cd platforms/ios
        xcodebuild \
            -scheme VoxFlowIOS-Package \
            -destination 'generic/platform=iOS' \
            -derivedDataPath "${IOS_DD}" \
            CODE_SIGNING_ALLOWED=NO \
            build >/dev/null
    )
fi
rm -rf "${IOS_DD}"

VOXFLOW_VERSION="${VERSION}" ./platforms/macos/build-macos.sh

FFI_VERIFY_BIN="/tmp/verify_macos_ffi_bridge.$$"
clang -std=c11 -O2 -Wall -Wextra -Werror \
    -I include \
    platforms/macos/Tests/verify_macos_ffi_bridge.c \
    platforms/macos/build/universal/libvoxflow_ffi.a \
    -lc++ -lm -lpthread \
    -o "${FFI_VERIFY_BIN}"
"${FFI_VERIFY_BIN}"
rm -f "${FFI_VERIFY_BIN}"

swift test --package-path platforms/macos -c release --no-parallel

platforms/macos/build/VoxFlow.app/Contents/MacOS/voxflow-register-ime --dry-run platforms/macos/build/VoxFlow.app
platforms/macos/build/Applications/VoxFlow.app/Contents/MacOS/VoxFlowLauncher --dry-run
platforms/macos/build/Applications/VoxFlow.app/Contents/MacOS/VoxFlowLauncher --version

LAUNCHER_BYTES="$(stat -f '%z' platforms/macos/build/Applications/VoxFlow.app/Contents/MacOS/VoxFlowLauncher)"
printf 'VoxFlowLauncher universal binary size: %s bytes\n' "${LAUNCHER_BYTES}"
test "${LAUNCHER_BYTES}" -lt 131072

LAUNCH_LSUI="$(/usr/libexec/PlistBuddy -c 'Print :LSUIElement' platforms/macos/build/Applications/VoxFlow.app/Contents/Info.plist)"
test "${LAUNCH_LSUI}" = "false" || test "${LAUNCH_LSUI}" = "0"

OUT_DIR="/tmp/vf-prepush-macos-dist.$$"
EXPAND_DIR="/tmp/vf-prepush-pkg-expand.$$"
MNT_DIR="/tmp/vf-prepush-dmg-mnt.$$"
cleanup_pkg() {
    hdiutil detach "${MNT_DIR}" >/dev/null 2>&1 || true
    rm -rf "${OUT_DIR}" "${EXPAND_DIR}" "${MNT_DIR}"
}
trap cleanup_pkg EXIT

./platforms/macos/package-macos.sh --version "${VERSION}" --out-dir "${OUT_DIR}"
PKG_FILE="${OUT_DIR}/VoxFlow-${VERSION}-macos-universal.pkg"
DMG_FILE="${OUT_DIR}/VoxFlow-${VERSION}-macos-universal.dmg"
test -s "${PKG_FILE}"
test -s "${DMG_FILE}"

pkgutil --expand-full "${PKG_FILE}" "${EXPAND_DIR}"
test -x "${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Library/Input Methods/VoxFlow.app/Contents/MacOS/VoxFlowMac"
test -x "${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Library/Input Methods/VoxFlow.app/Contents/MacOS/voxflow-register-ime"
test -f "${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Library/Input Methods/VoxFlow.app/Contents/Resources/AppIcon.icns"
test -x "${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Applications/VoxFlow.app/Contents/MacOS/VoxFlowLauncher"
test -f "${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Applications/VoxFlow.app/Contents/Resources/AppIcon.icns"
test -x "${EXPAND_DIR}/VoxFlowComponent.pkg/Scripts/preinstall"
test -x "${EXPAND_DIR}/VoxFlowComponent.pkg/Scripts/postinstall"
codesign --verify --deep --strict --verbose=2 "${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Library/Input Methods/VoxFlow.app"
codesign --verify --deep --strict --verbose=2 "${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Applications/VoxFlow.app"

mkdir -p "${MNT_DIR}"
hdiutil attach "${DMG_FILE}" -nobrowse -readonly -mountpoint "${MNT_DIR}" >/dev/null
test -f "${MNT_DIR}/VoxFlow-Installer.pkg"
test -f "${MNT_DIR}/README.txt"
hdiutil detach "${MNT_DIR}" >/dev/null

if [[ "${SKIP_LINUX}" -eq 0 ]]; then
    rsync -az \
        --exclude '.git' \
        --exclude 'target' \
        --exclude 'models' \
        --exclude '.audit' \
        --exclude 'build' \
        --exclude 'platforms/macos/build' \
        --exclude 'platforms/macos/.build' \
        --exclude 'platforms/ios/build' \
        ./ "${LINUX_HOST}:${LINUX_DIR}/"
    ssh "${LINUX_HOST}" "export PATH=\"\$HOME/.cargo/bin:\$PATH\" CARGO_NET_OFFLINE=true && cd ${LINUX_DIR} && RUSTFLAGS=\"-D warnings\" cargo test --locked --offline --release -p voxflow-types -p voxflow-hw -p voxflow-ctx -p voxflow-dict -p voxflow-polish -p voxflow-bean -p voxflow-core -p voxflow-audio -p voxflow-asr -p voxflow-ffi -p voxflow-linux-daemon && ./platforms/linux/install-linux.sh --user --build && if command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then ./scripts/cross-build-windows.sh; fi"
fi

printf 'PASS verify-prepush: all local macOS + iOS + Windows-lock + Omarchy Linux gates green for %s\n' "${VERSION}"
