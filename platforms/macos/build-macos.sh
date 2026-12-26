#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
BUILD_DIR="${SCRIPT_DIR}/build"
UNIVERSAL_LIB_DIR="${BUILD_DIR}/universal"
APP_OUT="${BUILD_DIR}/VoxFlow.app"
INSTALL_IMK=0

for arg in "$@"; do
    case "${arg}" in
        --install)
            INSTALL_IMK=1
            ;;
        *)
            printf 'Unknown flag: %s\nUsage: %s [--install]\n' "${arg}" "$0" >&2
            exit 1
            ;;
    esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
    printf 'build-macos.sh requires macOS Xcode 16.3+ (Swift 6.3, lipo, codesign). Current host: %s\n' "$(uname -s)" >&2
    exit 1
fi

mkdir -p "${UNIVERSAL_LIB_DIR}"

rustup target add aarch64-apple-darwin x86_64-apple-darwin

cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" \
    --release -p voxflow-ffi --target aarch64-apple-darwin
cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" \
    --release -p voxflow-ffi --target x86_64-apple-darwin

TMP_LIB="${UNIVERSAL_LIB_DIR}/.libvoxflow_ffi.a.$$"
trap 'rm -rf "${TMP_LIB}" "${BUILD_DIR}/.VoxFlow.app.staging.$$"' EXIT

lipo -create \
    "${REPO_ROOT}/target/aarch64-apple-darwin/release/libvoxflow_ffi.a" \
    "${REPO_ROOT}/target/x86_64-apple-darwin/release/libvoxflow_ffi.a" \
    -output "${TMP_LIB}"
mv -f "${TMP_LIB}" "${UNIVERSAL_LIB_DIR}/libvoxflow_ffi.a"
lipo -info "${UNIVERSAL_LIB_DIR}/libvoxflow_ffi.a"

swift build --package-path "${SCRIPT_DIR}" -c release --arch arm64 --arch x86_64

SWIFT_BIN_PATH="$(swift build --package-path "${SCRIPT_DIR}" -c release --arch arm64 --arch x86_64 --show-bin-path)"
STAGING_APP="${BUILD_DIR}/.VoxFlow.app.staging.$$"
mkdir -p "${STAGING_APP}/Contents/MacOS" "${STAGING_APP}/Contents/Resources"

cp -f "${SWIFT_BIN_PATH}/VoxFlow" "${STAGING_APP}/Contents/MacOS/VoxFlow"
chmod 0755 "${STAGING_APP}/Contents/MacOS/VoxFlow"
cp -f "${SCRIPT_DIR}/Resources/Info.plist" "${STAGING_APP}/Contents/Info.plist"
cp -f "${REPO_ROOT}/ui/tokens/apple-tokens.json" "${STAGING_APP}/Contents/Resources/apple-tokens.json"
printf 'APPL????' > "${STAGING_APP}/Contents/PkgInfo"

if [[ -d "${REPO_ROOT}/models/coreml" ]]; then
    cp -R "${REPO_ROOT}/models/coreml" "${STAGING_APP}/Contents/Resources/CoreMLModels"
fi

SIGN_IDENTITY="${VOXFLOW_CODESIGN_IDENTITY:--}"
codesign --force --options runtime \
    --entitlements "${SCRIPT_DIR}/Resources/VoxFlow.entitlements" \
    --sign "${SIGN_IDENTITY}" \
    "${STAGING_APP}"

rm -rf "${APP_OUT}"
mv "${STAGING_APP}" "${APP_OUT}"
printf 'Built universal Input Method bundle: %s\n' "${APP_OUT}"

if [[ "${INSTALL_IMK}" -eq 1 ]]; then
    DEST_DIR="${HOME}/Library/Input Methods"
    DEST_APP="${DEST_DIR}/VoxFlow.app"
    TMP_DEST="${DEST_DIR}/.VoxFlow.app.install.$$"
    mkdir -p "${DEST_DIR}"
    rm -rf "${TMP_DEST}"
    cp -R "${APP_OUT}" "${TMP_DEST}"
    rm -rf "${DEST_APP}"
    mv "${TMP_DEST}" "${DEST_APP}"
    killall -HUP VoxFlow 2>/dev/null || true
    printf 'Installed Input Method bundle: %s\n' "${DEST_APP}"
fi
