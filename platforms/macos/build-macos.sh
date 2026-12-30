#!/usr/bin/env bash
set -euo pipefail

export PATH="${HOME}/.cargo/bin:${HOME}/.local/share/mise/shims:${PATH}:/opt/homebrew/bin:/usr/local/bin"
if command -v rustup >/dev/null 2>&1; then
    export PATH="$(dirname "$(command -v rustup)"):${PATH}"
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
BUILD_DIR="${SCRIPT_DIR}/build"
UNIVERSAL_LIB_DIR="${BUILD_DIR}/universal"
APP_OUT="${BUILD_DIR}/VoxFlow.app"
LAUNCHER_DIR="${BUILD_DIR}/Applications"
LAUNCHER_OUT="${LAUNCHER_DIR}/VoxFlow.app"
INSTALL_IMK=0
BUNDLE_VERSION="${VOXFLOW_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "${REPO_ROOT}/Cargo.toml" | head -n 1)}"
BUNDLE_VERSION="${BUNDLE_VERSION#v}"
IFS='.' read -r VF_MAJ VF_MIN VF_PAT <<< "${BUNDLE_VERSION%%-*}"
if [[ "${VF_MAJ:-}" =~ ^[0-9]+$ && "${VF_MIN:-}" =~ ^[0-9]+$ && "${VF_PAT:-}" =~ ^[0-9]+$ ]]; then
    BUNDLE_BUILD_NUMBER=$((10#${VF_MAJ} * 10000 + 10#${VF_MIN} * 100 + 10#${VF_PAT}))
else
    BUNDLE_BUILD_NUMBER=111
fi
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"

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
    printf 'build-macos.sh requires macOS 15+ with Xcode 16+ (Swift 6.0+, lipo, codesign). Current host: %s\n' "$(uname -s)" >&2
    exit 1
fi

BUILD_STORAGE_DIR="${SCRIPT_DIR}/build.noindex"
if [[ -d "${BUILD_DIR}" && ! -L "${BUILD_DIR}" ]]; then
    rm -rf "${BUILD_DIR}"
fi
mkdir -p "${BUILD_STORAGE_DIR}"
ln -sfn build.noindex "${BUILD_DIR}"
mkdir -p "${UNIVERSAL_LIB_DIR}" "${LAUNCHER_DIR}"

export MACOSX_DEPLOYMENT_TARGET="15.0"

rustup target add aarch64-apple-darwin x86_64-apple-darwin

cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" \
    --release -p voxflow-ffi --target aarch64-apple-darwin
cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" \
    --release -p voxflow-ffi --target x86_64-apple-darwin

TMP_LIB="${UNIVERSAL_LIB_DIR}/.libvoxflow_ffi.a.$$"
STAGING_APP="${BUILD_DIR}/.VoxFlow.app.staging.$$"
STAGING_LAUNCHER="${BUILD_DIR}/.VoxFlowLauncher.app.staging.$$"
trap 'rm -rf "${TMP_LIB}" "${STAGING_APP}" "${STAGING_LAUNCHER}"' EXIT

lipo -create \
    "${REPO_ROOT}/target/aarch64-apple-darwin/release/libvoxflow_ffi.a" \
    "${REPO_ROOT}/target/x86_64-apple-darwin/release/libvoxflow_ffi.a" \
    -output "${TMP_LIB}"
mv -f "${TMP_LIB}" "${UNIVERSAL_LIB_DIR}/libvoxflow_ffi.a"
lipo -info "${UNIVERSAL_LIB_DIR}/libvoxflow_ffi.a"

swift build --package-path "${SCRIPT_DIR}" --scratch-path "${BUILD_DIR}/spm-arm64" -c release --triple arm64-apple-macosx15.0
ARM64_BIN_PATH="$(swift build --package-path "${SCRIPT_DIR}" --scratch-path "${BUILD_DIR}/spm-arm64" -c release --triple arm64-apple-macosx15.0 --show-bin-path)"

swift build --package-path "${SCRIPT_DIR}" --scratch-path "${BUILD_DIR}/spm-x86_64" -c release --triple x86_64-apple-macosx15.0
X86_64_BIN_PATH="$(swift build --package-path "${SCRIPT_DIR}" --scratch-path "${BUILD_DIR}/spm-x86_64" -c release --triple x86_64-apple-macosx15.0 --show-bin-path)"
mkdir -p "${STAGING_APP}/Contents/MacOS" "${STAGING_APP}/Contents/Resources"
mkdir -p "${STAGING_LAUNCHER}/Contents/MacOS" "${STAGING_LAUNCHER}/Contents/Resources"

lipo -create \
    "${ARM64_BIN_PATH}/VoxFlowMac" \
    "${X86_64_BIN_PATH}/VoxFlowMac" \
    -output "${STAGING_APP}/Contents/MacOS/VoxFlowMac"
chmod 0755 "${STAGING_APP}/Contents/MacOS/VoxFlowMac"
lipo -info "${STAGING_APP}/Contents/MacOS/VoxFlowMac"

clang -arch arm64 -arch x86_64 -mmacosx-version-min=15.0 -O2 -fobjc-arc \
    -framework Carbon -framework Foundation \
    "${SCRIPT_DIR}/Tools/voxflow_register_ime.m" \
    -o "${STAGING_APP}/Contents/MacOS/voxflow-register-ime"
chmod 0755 "${STAGING_APP}/Contents/MacOS/voxflow-register-ime"
lipo -info "${STAGING_APP}/Contents/MacOS/voxflow-register-ime"

LAUNCHER_ARM64="${BUILD_DIR}/.VoxFlowLauncher.arm64.$$"
LAUNCHER_X86_64="${BUILD_DIR}/.VoxFlowLauncher.x86_64.$$"
clang -std=c11 -arch arm64 -mmacosx-version-min=15.0 -Oz -Wl,-dead_strip \
    -Wall -Wextra -Werror -framework CoreFoundation \
    "${SCRIPT_DIR}/Tools/voxflow_launcher.c" \
    -o "${LAUNCHER_ARM64}"
clang -std=c11 -arch x86_64 -mmacosx-version-min=15.0 -Oz -Wl,-dead_strip -Wl,-segalign,0x1000 \
    -Wall -Wextra -Werror -framework CoreFoundation \
    "${SCRIPT_DIR}/Tools/voxflow_launcher.c" \
    -o "${LAUNCHER_X86_64}"
strip -Sx "${LAUNCHER_ARM64}" "${LAUNCHER_X86_64}" 2>/dev/null || true
lipo -create -segalign x86_64 0x1000 "${LAUNCHER_X86_64}" "${LAUNCHER_ARM64}" \
    -output "${STAGING_LAUNCHER}/Contents/MacOS/VoxFlowLauncher"
rm -f "${LAUNCHER_ARM64}" "${LAUNCHER_X86_64}"
chmod 0755 "${STAGING_LAUNCHER}/Contents/MacOS/VoxFlowLauncher"
lipo -info "${STAGING_LAUNCHER}/Contents/MacOS/VoxFlowLauncher"

cp -f "${SCRIPT_DIR}/Resources/Info.plist" "${STAGING_APP}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${BUNDLE_VERSION}" "${STAGING_APP}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${BUNDLE_BUILD_NUMBER}" "${STAGING_APP}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleGetInfoString VoxFlow v${BUNDLE_VERSION}" "${STAGING_APP}/Contents/Info.plist" 2>/dev/null || \
    /usr/libexec/PlistBuddy -c "Add :CFBundleGetInfoString string VoxFlow v${BUNDLE_VERSION}" "${STAGING_APP}/Contents/Info.plist"

cp -f "${SCRIPT_DIR}/Resources/Launcher-Info.plist" "${STAGING_LAUNCHER}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${BUNDLE_VERSION}" "${STAGING_LAUNCHER}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${BUNDLE_BUILD_NUMBER}" "${STAGING_LAUNCHER}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleGetInfoString VoxFlow v${BUNDLE_VERSION}" "${STAGING_LAUNCHER}/Contents/Info.plist" 2>/dev/null || \
    /usr/libexec/PlistBuddy -c "Add :CFBundleGetInfoString string VoxFlow v${BUNDLE_VERSION}" "${STAGING_LAUNCHER}/Contents/Info.plist"

cp -f "${REPO_ROOT}/ui/tokens/apple-tokens.json" "${STAGING_APP}/Contents/Resources/apple-tokens.json"
printf 'APPL????' > "${STAGING_APP}/Contents/PkgInfo"
printf 'APPL????' > "${STAGING_LAUNCHER}/Contents/PkgInfo"

swift "${SCRIPT_DIR}/Tools/generate_macos_icons.swift" "${STAGING_APP}/Contents/Resources"
cp -f "${STAGING_APP}/Contents/Resources/AppIcon.icns" "${STAGING_LAUNCHER}/Contents/Resources/AppIcon.icns"

if [[ -d "${REPO_ROOT}/models/coreml" ]]; then
    cp -R "${REPO_ROOT}/models/coreml" "${STAGING_APP}/Contents/Resources/CoreMLModels"
fi

SIGN_IDENTITY="${VOXFLOW_CODESIGN_IDENTITY:--}"
if [[ "${SIGN_IDENTITY}" != "-" ]]; then
    codesign --force --options runtime --timestamp \
        --sign "${SIGN_IDENTITY}" \
        "${STAGING_APP}/Contents/MacOS/voxflow-register-ime"
    codesign --force --options runtime --timestamp \
        --entitlements "${SCRIPT_DIR}/Resources/VoxFlow.entitlements" \
        --sign "${SIGN_IDENTITY}" \
        "${STAGING_APP}"
    codesign --force --options runtime --timestamp \
        --sign "${SIGN_IDENTITY}" \
        "${STAGING_LAUNCHER}"
else
    codesign --force --sign - "${STAGING_APP}/Contents/MacOS/voxflow-register-ime"
    codesign --force --deep \
        --entitlements "${SCRIPT_DIR}/Resources/VoxFlow.entitlements" \
        --sign - \
        "${STAGING_APP}"
    codesign --force --deep \
        --sign - \
        "${STAGING_LAUNCHER}"
fi

codesign --verify --deep --strict --verbose=2 "${STAGING_APP}"
codesign --verify --deep --strict --verbose=2 "${STAGING_LAUNCHER}"

rm -rf "${APP_OUT}" "${LAUNCHER_OUT}"
mv "${STAGING_APP}" "${APP_OUT}"
mv "${STAGING_LAUNCHER}" "${LAUNCHER_OUT}"
if [[ -x "${LSREGISTER}" ]]; then
    "${LSREGISTER}" -u "${APP_OUT}" "${LAUNCHER_OUT}" >/dev/null 2>&1 || true
fi
printf 'Built universal Input Method bundle: %s\n' "${APP_OUT}"
printf 'Built universal Launchpad companion bundle: %s\n' "${LAUNCHER_OUT}"

if [[ "${INSTALL_IMK}" -eq 1 ]]; then
    killall VoxFlowMac 2>/dev/null || true
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        pgrep -x VoxFlowMac >/dev/null 2>&1 || break
        sleep 0.1
    done
    killall -9 VoxFlowMac 2>/dev/null || true

    if [[ -x "${LSREGISTER}" ]]; then
        "${LSREGISTER}" -u "/Applications/VoxFlow.app" "/Library/Input Methods/VoxFlow.app" >/dev/null 2>&1 || true
    fi

    DEST_DIR="${HOME}/Library/Input Methods"
    DEST_APP="${DEST_DIR}/VoxFlow.app"
    TMP_DEST="${DEST_DIR}/.VoxFlow.app.install.$$"
    mkdir -p "${DEST_DIR}"
    rm -rf "${TMP_DEST}"
    cp -R "${APP_OUT}" "${TMP_DEST}"
    xattr -dr com.apple.quarantine "${TMP_DEST}" 2>/dev/null || true
    rm -rf "${DEST_APP}"
    mv "${TMP_DEST}" "${DEST_APP}"

    USER_APPS_DIR="${HOME}/Applications"
    USER_LAUNCHER_APP="${USER_APPS_DIR}/VoxFlow.app"
    TMP_LAUNCHER="${USER_APPS_DIR}/.VoxFlow.app.install.$$"
    mkdir -p "${USER_APPS_DIR}"
    rm -rf "${TMP_LAUNCHER}"
    cp -R "${LAUNCHER_OUT}" "${TMP_LAUNCHER}"
    xattr -dr com.apple.quarantine "${TMP_LAUNCHER}" 2>/dev/null || true
    rm -rf "${USER_LAUNCHER_APP}"
    mv "${TMP_LAUNCHER}" "${USER_LAUNCHER_APP}"

    if [[ -x "${LSREGISTER}" ]]; then
        "${LSREGISTER}" -u "${DEST_APP}" >/dev/null 2>&1 || true
        "${LSREGISTER}" -f "${USER_LAUNCHER_APP}" >/dev/null 2>&1 || true
    fi

    USER_SUPPORT_DIR="${HOME}/Library/Application Support/VoxFlow"
    if [[ "$(uname -m)" == "arm64" && -d "${REPO_ROOT}/models/coreml-ane/SenseVoiceSmall_int8.mlmodelc" && ( ! -d "${USER_SUPPORT_DIR}/CoreMLModels/SenseVoiceSmall_int8.mlmodelc" || ! -d "${USER_SUPPORT_DIR}/CoreMLModels/qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc" ) ]]; then
        mkdir -p "${USER_SUPPORT_DIR}"
        TMP_COREML="${USER_SUPPORT_DIR}/.CoreMLModels.install.$$"
        rm -rf "${TMP_COREML}"
        cp -R "${REPO_ROOT}/models/coreml-ane" "${TMP_COREML}"
        rm -rf "${USER_SUPPORT_DIR}/CoreMLModels"
        mv "${TMP_COREML}" "${USER_SUPPORT_DIR}/CoreMLModels"
    elif [[ "$(uname -m)" == "x86_64" && -d "${REPO_ROOT}/models/sense-voice-int8" && ( ! -d "${USER_SUPPORT_DIR}/models/sense-voice-int8" || ! -f "${USER_SUPPORT_DIR}/models/qwen3-0.6b-int8/qwen3_decoder.ncnn.bin" ) ]]; then
        mkdir -p "${USER_SUPPORT_DIR}"
        TMP_NCNN="${USER_SUPPORT_DIR}/.models.install.$$"
        rm -rf "${TMP_NCNN}"
        mkdir -p "${TMP_NCNN}"
        cp -R "${REPO_ROOT}/models/silero-vad" "${REPO_ROOT}/models/sense-voice-int8" "${TMP_NCNN}/"
        if [[ -d "${REPO_ROOT}/models/streaming-zipformer-small" ]]; then
            cp -R "${REPO_ROOT}/models/streaming-zipformer-small" "${TMP_NCNN}/"
        fi
        if [[ -d "${REPO_ROOT}/models/qwen3-0.6b-int8" ]]; then
            cp -R "${REPO_ROOT}/models/qwen3-0.6b-int8" "${TMP_NCNN}/"
        fi
        rm -rf "${USER_SUPPORT_DIR}/models"
        mv "${TMP_NCNN}" "${USER_SUPPORT_DIR}/models"
    fi

    "${DEST_APP}/Contents/MacOS/voxflow-register-ime" "${DEST_APP}" || true
    if /usr/bin/codesign -dv "${DEST_APP}" 2>&1 | /usr/bin/grep -q "TeamIdentifier=not set"; then
        /usr/bin/tccutil reset Accessibility com.voxflow.inputmethod.macos 2>/dev/null || true
    fi
    "${DEST_APP}/Contents/MacOS/VoxFlowMac" --open-welcome </dev/null >/dev/null 2>&1 &
    printf 'Installed Input Method (%s) and Launchpad app (%s)\n' "${DEST_APP}" "${USER_LAUNCHER_APP}"
fi
