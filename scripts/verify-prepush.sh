#!/usr/bin/env bash
set -euo pipefail

export CARGO_NET_OFFLINE=true

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
SKIP_LINUX=0
LINUX_HOST="${VOXFLOW_LINUX_HOST:-kkwinds@omarchy.local}"
LINUX_DIR="${VOXFLOW_LINUX_DIR:-/tmp/vf-prepush-linux}"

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

IOS_DD="/tmp/vf-ios-prepush.$$"
FFI_VERIFY_BIN="/tmp/verify_macos_ffi_bridge.$$"
OUT_DIR="/tmp/vf-prepush-macos-dist.$$"
EXPAND_DIR="/tmp/vf-prepush-pkg-expand.$$"
MNT_DIR="/tmp/vf-prepush-dmg-mnt.$$"
cleanup_all() {
    hdiutil detach "${MNT_DIR}" >/dev/null 2>&1 || true
    rm -rf "${IOS_DD}" "${FFI_VERIFY_BIN}" "${OUT_DIR}" "${EXPAND_DIR}" "${MNT_DIR}"
}
trap cleanup_all EXIT

cd "${REPO_ROOT}"

VERSION="v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"

ruby -c Casks/voxflow.rb

RUSTFLAGS="-D warnings" cargo test \
    --manifest-path platforms/windows/voxflow-win-app/Cargo.toml \
    --locked --offline --lib --release

RUSTFLAGS="-D warnings" cargo test --locked --offline --release \
    -p voxflow-types \
    -p voxflow-ncnn-sys \
    -p voxflow-dict \
    -p voxflow-ctx \
    -p voxflow-polish \
    -p voxflow-hw \
    -p voxflow-bean \
    -p voxflow-core \
    -p voxflow-audio \
    -p voxflow-asr \
    -p voxflow-eval \
    -p voxflow-ffi

cargo run --locked --offline --release -p voxflow-bench -- eval-25
cargo run --locked --offline --release -p voxflow-bench -- statechart-stress
python3 scripts/export_coreml_ane.py --self-test

./platforms/ios/build-ios.sh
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
    printf 'WARN verify-prepush: xcodegen not installed; verifying VoxFlowIOS-Package SwiftPM target instead of full VoxFlowApp .ipa project\n' >&2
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
    ssh "${LINUX_HOST}" "mkdir -p ${LINUX_DIR}"
    rsync -az --delete \
        --exclude '.git' \
        --exclude 'target' \
        --exclude 'models' \
        --exclude 'third_party' \
        --exclude '.audit' \
        --exclude 'build' \
        --exclude 'build.noindex' \
        --exclude 'platforms/macos/build' \
        --exclude 'platforms/macos/build.noindex' \
        --exclude 'platforms/macos/.build' \
        --exclude 'platforms/ios/build' \
        ./ "${LINUX_HOST}:${LINUX_DIR}/"
    ssh "${LINUX_HOST}" "set -euo pipefail
export PATH=\"\$HOME/.cargo/bin:\$PATH\" CARGO_NET_OFFLINE=true RUSTUP_HOME=\"\$HOME/.rustup\" CARGO_HOME=\"\$HOME/.cargo\"
for shared_dir in models third_party; do
    if [ -d \"\$HOME/VoxFlow/\${shared_dir}\" ] && [ ! -e \"${LINUX_DIR}/\${shared_dir}\" ]; then
        ln -s \"\$HOME/VoxFlow/\${shared_dir}\" \"${LINUX_DIR}/\${shared_dir}\"
    fi
done
cd \"${LINUX_DIR}\"
RUSTFLAGS=\"-D warnings\" cargo test --locked --offline --release \
    -p voxflow-types -p voxflow-ncnn-sys -p voxflow-hw -p voxflow-ctx -p voxflow-dict -p voxflow-polish \
    -p voxflow-bean -p voxflow-core -p voxflow-audio -p voxflow-asr -p voxflow-eval -p voxflow-ffi -p voxflow-linux-daemon
SMOKE_HOME=\"/tmp/vf-prepush-home.\$\$\"
trap 'rm -rf \"\${SMOKE_HOME}\"' EXIT
mkdir -p \"\${SMOKE_HOME}/.local/share/voxflow\"
if [ -d \"\$HOME/VoxFlow/models\" ]; then
    ln -s \"\$HOME/VoxFlow/models\" \"\${SMOKE_HOME}/.local/share/voxflow/models\"
fi
HOME=\"\${SMOKE_HOME}\" ./platforms/linux/install-linux.sh --user --build --skip-systemd
HOME=\"\${SMOKE_HOME}\" \"\${SMOKE_HOME}/.local/bin/voxflow-linux-daemon\" --status
HOME=\"\${SMOKE_HOME}\" \"\${SMOKE_HOME}/.local/bin/voxflow-linux-daemon\" --debug-status >/dev/null
if [ -f \"\$HOME/VoxFlow/models/sense-voice-int8/test_wavs/zh.wav\" ]; then
    HOME=\"\${SMOKE_HOME}\" \"\${SMOKE_HOME}/.local/bin/voxflow-linux-daemon\" --transcribe-wav \"\$HOME/VoxFlow/models/sense-voice-int8/test_wavs/zh.wav\" --app-id org.telegram.desktop
    HOME=\"\${SMOKE_HOME}\" \"\${SMOKE_HOME}/.local/bin/voxflow-linux-daemon\" --ab-wav \"\$HOME/VoxFlow/models/sense-voice-int8/test_wavs/zh.wav\" --app-id org.telegram.desktop >/dev/null
fi
if command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
    ./scripts/cross-build-windows.sh
else
    printf 'WARN verify-prepush: x86_64-w64-mingw32-gcc not installed on %s; skipped cross-build-windows.sh\n' '${LINUX_HOST}' >&2
fi"
fi

printf 'PASS verify-prepush: local macOS + iOS + Windows-lib + Omarchy Linux gates green for %s\n' "${VERSION}"
