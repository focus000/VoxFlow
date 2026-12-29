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

HOST_ARCH="${VOXFLOW_HOST_ARCH:-$(uname -m)}"
if [[ -z "${VOXFLOW_HOST_ARCH:-}" && "${HOST_ARCH}" != "arm64" && "$(/usr/sbin/sysctl -n hw.optional.arm64 2>/dev/null || printf 0)" == "1" ]]; then
    HOST_ARCH="arm64"
fi

if [[ "${HOST_ARCH}" == "arm64" ]]; then
    MODEL_FILES=(
        "SenseVoiceSmall_int8.mlmodelc/coremldata.bin"
        "SenseVoiceSmall_int8.mlmodelc/model.mil"
        "SenseVoiceSmall_int8.mlmodelc/weights/weight.bin"
        "SenseVoicePreprocessor.mlmodelc/coremldata.bin"
        "SenseVoicePreprocessor.mlmodelc/model.mil"
        "SenseVoicePreprocessor.mlmodelc/weights/weight.bin"
        "silero-vad-unified-256ms-v6.2.1.mlmodelc/coremldata.bin"
        "silero-vad-unified-256ms-v6.2.1.mlmodelc/metadata.json"
        "silero-vad-unified-256ms-v6.2.1.mlmodelc/model.mil"
        "silero-vad-unified-256ms-v6.2.1.mlmodelc/weights/weight.bin"
        "vocab.json"
        "qwen3-0.6b-ane/vocab.json"
        "qwen3-0.6b-ane/merges.txt"
        "qwen3-0.6b-ane/qwen_embeddings.mlmodelc/weights/weight.bin"
        "qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/weights/weight.bin"
        "qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/weights/weight.bin"
    )
    MODELS_NAME="voxflow-models-coreml-ane-${VERSION}.tar.gz"
    MODELS_SUBDIR="CoreMLModels"
    MODELS_LABEL="CoreML ANE speech and Qwen3-0.6B models"
else
    MODEL_FILES=(
        "silero-vad/silero.ncnn.param"
        "silero-vad/silero.ncnn.bin"
        "sense-voice-int8/model.ncnn.param"
        "sense-voice-int8/model.ncnn.bin"
        "sense-voice-int8/tokens.txt"
        "streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.param"
        "streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin"
        "streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.param"
        "streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.bin"
        "streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.param"
        "streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.bin"
        "streaming-zipformer-small/tokens.txt"
        "qwen3-0.6b-int8/model.json"
        "qwen3-0.6b-int8/vocab.txt"
        "qwen3-0.6b-int8/merges.txt"
        "qwen3-0.6b-int8/qwen3_embed_token.ncnn.param"
        "qwen3-0.6b-int8/qwen3_embed_token.ncnn.bin"
        "qwen3-0.6b-int8/qwen3_proj_out.ncnn.param"
        "qwen3-0.6b-int8/qwen3_decoder.ncnn.param"
        "qwen3-0.6b-int8/qwen3_decoder.ncnn.bin"
    )
    MODELS_NAME="voxflow-models-ncnn-${VERSION}.tar.gz"
    MODELS_SUBDIR="models"
    MODELS_LABEL="Multilingual ncnn speech and Qwen3-0.6B models"
fi

models_complete() {
    local dir="$1"
    [[ -d "${dir}" ]] || return 1
    for rel in "${MODEL_FILES[@]}"; do
        [[ -s "${dir}/${rel}" ]] || return 1
    done
    return 0
}

BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
PKG_NAME="VoxFlow-${VERSION}-macos-universal.pkg"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vf-install-mac.XXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

PKG_PATH="${WORK_DIR}/${PKG_NAME}"
MODELS_TAR_PATH="${WORK_DIR}/${MODELS_NAME}"
SUMS_PATH="${WORK_DIR}/SHA256SUMS.txt"

HAVE_SUMS=0
if curl -fsSL --retry 2 --connect-timeout 15 -o "${SUMS_PATH}" "${BASE_URL}/SHA256SUMS.txt"; then
    HAVE_SUMS=1
fi

verify_asset_sha256() {
    local asset_name="$1"
    local asset_path="$2"
    if [[ "${HAVE_SUMS}" -eq 1 ]]; then
        local expected_sha
        expected_sha="$(awk -v f="${asset_name}" '$2 == f || $2 == ("*" f) {print $1; exit}' "${SUMS_PATH}")"
        if [[ -n "${expected_sha}" ]]; then
            local actual_sha
            actual_sha="$(shasum -a 256 "${asset_path}" | awk '{print $1}')"
            if [[ "${actual_sha}" != "${expected_sha}" ]]; then
                printf 'install-macos.sh: SHA-256 mismatch for %s (expected %s, got %s)\n' "${asset_name}" "${expected_sha}" "${actual_sha}" >&2
                exit 1
            fi
        fi
    fi
}

printf 'Downloading %s from GitHub Release %s...\n' "${PKG_NAME}" "${VERSION}"
curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 \
    -o "${PKG_PATH}" "${BASE_URL}/${PKG_NAME}"
verify_asset_sha256 "${PKG_NAME}" "${PKG_PATH}"

if [[ "$(id -u)" -eq 0 ]]; then
    MODELS_DST="/Library/Application Support/VoxFlow/${MODELS_SUBDIR}"
else
    MODELS_DST="${HOME}/Library/Application Support/VoxFlow/${MODELS_SUBDIR}"
fi

if models_complete "${MODELS_DST}"; then
    printf '%s already installed at %s\n' "${MODELS_LABEL}" "${MODELS_DST}"
else
    printf 'Downloading %s from GitHub Release %s...\n' "${MODELS_NAME}" "${VERSION}"
    curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 \
        -o "${MODELS_TAR_PATH}" "${BASE_URL}/${MODELS_NAME}"
    verify_asset_sha256 "${MODELS_NAME}" "${MODELS_TAR_PATH}"

    mkdir -p "$(dirname "${MODELS_DST}")"
    STAGE_MODELS="${MODELS_DST}.tmp.$$"
    rm -rf "${STAGE_MODELS}"
    mkdir -p "${STAGE_MODELS}"
    tar -xzf "${MODELS_TAR_PATH}" -C "${STAGE_MODELS}"
    rm -f "${MODELS_TAR_PATH}"
    if [[ -d "${STAGE_MODELS}/models/silero-vad" ]]; then
        mv "${STAGE_MODELS}/models" "${STAGE_MODELS}.inner"
        rm -rf "${STAGE_MODELS}"
        mv "${STAGE_MODELS}.inner" "${STAGE_MODELS}"
    elif [[ -d "${STAGE_MODELS}/coreml-ane/SenseVoiceSmall_int8.mlmodelc" ]]; then
        mv "${STAGE_MODELS}/coreml-ane" "${STAGE_MODELS}.inner"
        rm -rf "${STAGE_MODELS}"
        mv "${STAGE_MODELS}.inner" "${STAGE_MODELS}"
    elif [[ -d "${STAGE_MODELS}/CoreMLModels/SenseVoiceSmall_int8.mlmodelc" ]]; then
        mv "${STAGE_MODELS}/CoreMLModels" "${STAGE_MODELS}.inner"
        rm -rf "${STAGE_MODELS}"
        mv "${STAGE_MODELS}.inner" "${STAGE_MODELS}"
    fi
    if ! models_complete "${STAGE_MODELS}"; then
        rm -rf "${STAGE_MODELS}"
        printf 'install-macos.sh: %s is missing required model files\n' "${MODELS_NAME}" >&2
        exit 1
    fi
    rm -rf "${MODELS_DST}"
    mv "${STAGE_MODELS}" "${MODELS_DST}"
    if [[ "$(id -u)" -eq 0 ]]; then
        chmod -R a+rX "/Library/Application Support/VoxFlow"
    fi
    printf '%s installed at %s\n' "${MODELS_LABEL}" "${MODELS_DST}"
fi

if [[ "${MODE}" == "system" ]]; then
    printf 'Installing VoxFlow into /Applications/VoxFlow.app and /Library/Input Methods/VoxFlow.app...\n'
    if [[ "$(id -u)" -eq 0 ]]; then
        /usr/sbin/installer -pkg "${PKG_PATH}" -target /
    else
        sudo /usr/sbin/installer -pkg "${PKG_PATH}" -target /
    fi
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
    if /usr/bin/codesign -dv "${TARGET_APP}" 2>&1 | /usr/bin/grep -q "TeamIdentifier=not set"; then
        /usr/bin/tccutil reset Accessibility com.voxflow.inputmethod.macos 2>/dev/null || true
    fi
    /usr/bin/open -a "${TARGET_APP}" --args --open-welcome 2>/dev/null || true
fi

printf 'VoxFlow %s installed at %s and visible in Launchpad (/Applications/VoxFlow.app).\n' "${VERSION}" "${TARGET_APP}"
printf 'Grant Microphone & On-Device Speech in the Welcome window, then hold Fn in any text field to speak.\n'
