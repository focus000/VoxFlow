#!/usr/bin/env bash
set -euo pipefail

VERSION="${VOXFLOW_VERSION:-v0.1.1}"
REPO="${VOXFLOW_GITHUB_REPO:-focus000/VoxFlow}"
MODE="system"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --user)
            MODE="user"
            shift
            ;;
        --system)
            MODE="system"
            shift
            ;;
        --version)
            VERSION="$2"
            shift 2
            ;;
        --help|-h)
            printf 'Usage: %s [--system | --user] [--version <vX.Y.Z>]\n' "$0"
            exit 0
            ;;
        *)
            printf 'install-macos.sh: unknown option %s\n' "$1" >&2
            exit 2
            ;;
    esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
    printf 'install-macos.sh requires macOS 15+. Current host: %s\n' "$(uname -s)" >&2
    exit 1
fi

if [[ "${VERSION}" != v* ]]; then
    VERSION="v${VERSION}"
fi

BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
PKG_NAME="VoxFlow-${VERSION}-macos-universal.pkg"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vf-install-mac.XXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

PKG_PATH="${WORK_DIR}/${PKG_NAME}"
SUMS_PATH="${WORK_DIR}/SHA256SUMS.txt"

printf 'Downloading %s from GitHub Release %s...\n' "${PKG_NAME}" "${VERSION}"
curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 \
    -o "${PKG_PATH}" "${BASE_URL}/${PKG_NAME}"

if curl -fsSL --retry 2 --connect-timeout 15 -o "${SUMS_PATH}" "${BASE_URL}/SHA256SUMS.txt"; then
    EXPECTED_SHA="$(awk -v f="${PKG_NAME}" '$2 == f || $2 == ("*" f) {print $1; exit}' "${SUMS_PATH}")"
    if [[ -n "${EXPECTED_SHA}" ]]; then
        ACTUAL_SHA="$(shasum -a 256 "${PKG_PATH}" | awk '{print $1}')"
        if [[ "${ACTUAL_SHA}" != "${EXPECTED_SHA}" ]]; then
            printf 'install-macos.sh: SHA-256 mismatch for %s (expected %s, got %s)\n' "${PKG_NAME}" "${EXPECTED_SHA}" "${ACTUAL_SHA}" >&2
            exit 1
        fi
    fi
fi

if [[ "${MODE}" == "system" ]]; then
    printf 'Installing VoxFlow into /Library/Input Methods/VoxFlow.app...\n'
    sudo /usr/sbin/installer -pkg "${PKG_PATH}" -target /
    TARGET_APP="/Library/Input Methods/VoxFlow.app"
else
    EXPAND_DIR="${WORK_DIR}/expanded"
    pkgutil --expand-full "${PKG_PATH}" "${EXPAND_DIR}"
    PAYLOAD_APP="${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/VoxFlow.app"
    DEST_DIR="${HOME}/Library/Input Methods"
    TARGET_APP="${DEST_DIR}/VoxFlow.app"
    TMP_APP="${DEST_DIR}/.VoxFlow.app.tmp.$$"
    mkdir -p "${DEST_DIR}"
    rm -rf "${TMP_APP}"
    ditto "${PAYLOAD_APP}" "${TMP_APP}"
    xattr -dr com.apple.quarantine "${TMP_APP}" 2>/dev/null || true
    rm -rf "${TARGET_APP}"
    mv "${TMP_APP}" "${TARGET_APP}"
fi

if [[ -x "${TARGET_APP}/Contents/MacOS/voxflow-register-ime" ]]; then
    "${TARGET_APP}/Contents/MacOS/voxflow-register-ime" "${TARGET_APP}" || true
fi
killall -HUP VoxFlowMac 2>/dev/null || true

printf 'VoxFlow %s installed at %s and enabled in macOS Input Sources.\n' "${VERSION}" "${TARGET_APP}"
printf 'Select VoxFlow from your menu bar Input Sources icon and hold Fn in any text field to speak.\n'
