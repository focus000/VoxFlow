#!/usr/bin/env bash
set -euo pipefail

VERSION="${VOXFLOW_VERSION:-}"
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

if [[ -z "${VERSION}" ]]; then
    LATEST_URL="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest" 2>/dev/null || true)"
    VERSION="${LATEST_URL##*/tag/}"
    if [[ "${VERSION}" == "${LATEST_URL}" || ! "${VERSION}" =~ ^v[0-9]+\.[0-9]+ || "${VERSION}" == */* ]]; then
        VERSION="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" 2>/dev/null \
            | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1 || true)"
    fi
    if [[ ! "${VERSION}" =~ ^v[0-9]+\.[0-9]+ ]]; then
        printf 'install-macos.sh: cannot resolve the latest release tag of %s; pass --version <vX.Y.Z>\n' "${REPO}" >&2
        exit 1
    fi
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
    printf 'Installing VoxFlow into /Applications/VoxFlow.app and /Library/Input Methods/VoxFlow.app...\n'
    sudo /usr/sbin/installer -pkg "${PKG_PATH}" -target /
    TARGET_APP="/Library/Input Methods/VoxFlow.app"
else
    EXPAND_DIR="${WORK_DIR}/expanded"
    pkgutil --expand-full "${PKG_PATH}" "${EXPAND_DIR}"
    PAYLOAD_IME="${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Library/Input Methods/VoxFlow.app"
    PAYLOAD_LAUNCHER="${EXPAND_DIR}/VoxFlowComponent.pkg/Payload/Applications/VoxFlow.app"

    DEST_DIR="${HOME}/Library/Input Methods"
    TARGET_APP="${DEST_DIR}/VoxFlow.app"
    TMP_APP="${DEST_DIR}/.VoxFlow.app.tmp.$$"
    mkdir -p "${DEST_DIR}"
    rm -rf "${TMP_APP}"
    ditto "${PAYLOAD_IME}" "${TMP_APP}"
    xattr -dr com.apple.quarantine "${TMP_APP}" 2>/dev/null || true
    rm -rf "${TARGET_APP}"
    mv "${TMP_APP}" "${TARGET_APP}"

    if [[ -d "${PAYLOAD_LAUNCHER}" ]]; then
        USER_APPS="${HOME}/Applications"
        USER_LAUNCHER="${USER_APPS}/VoxFlow.app"
        TMP_LAUNCHER="${USER_APPS}/.VoxFlow.app.tmp.$$"
        mkdir -p "${USER_APPS}"
        rm -rf "${TMP_LAUNCHER}"
        ditto "${PAYLOAD_LAUNCHER}" "${TMP_LAUNCHER}"
        xattr -dr com.apple.quarantine "${TMP_LAUNCHER}" 2>/dev/null || true
        rm -rf "${USER_LAUNCHER}"
        mv "${TMP_LAUNCHER}" "${USER_LAUNCHER}"
    fi

    if [[ -x "${TARGET_APP}/Contents/MacOS/voxflow-register-ime" ]]; then
        "${TARGET_APP}/Contents/MacOS/voxflow-register-ime" "${TARGET_APP}" || true
    fi
    killall VoxFlowMac 2>/dev/null || true
    sleep 0.2
    /usr/bin/open -a "${TARGET_APP}" --args --open-welcome 2>/dev/null || true
fi

printf 'VoxFlow %s installed at %s and visible in Launchpad (/Applications/VoxFlow.app).\n' "${VERSION}" "${TARGET_APP}"
printf 'Grant Microphone & On-Device Speech in the Welcome window, then hold Fn in any text field to speak.\n'
