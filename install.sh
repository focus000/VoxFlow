#!/bin/sh
set -eu

REPO="${VOXFLOW_REPO:-focus000/VoxFlow}"
GITHUB_URL="${VOXFLOW_GITHUB_URL:-https://github.com/${REPO}}"
PS1_URL="https://raw.githubusercontent.com/${REPO}/main/install.ps1"
MODEL_FILES="silero-vad/silero.ncnn.param
silero-vad/silero.ncnn.bin
sense-voice-int8/model.ncnn.param
sense-voice-int8/model.ncnn.bin
sense-voice-int8/tokens.txt
streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.param
streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin
streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.param
streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.bin
streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.param
streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.bin
streaming-zipformer-small/tokens.txt
qwen3-0.6b-int8/model.json
qwen3-0.6b-int8/vocab.txt
qwen3-0.6b-int8/merges.txt
qwen3-0.6b-int8/qwen3_embed_token.ncnn.param
qwen3-0.6b-int8/qwen3_embed_token.ncnn.bin
qwen3-0.6b-int8/qwen3_proj_out.ncnn.param
qwen3-0.6b-int8/qwen3_decoder.ncnn.param
qwen3-0.6b-int8/qwen3_decoder.ncnn.bin"
COREML_MODEL_FILES="SenseVoiceSmall_int8.mlmodelc/coremldata.bin
SenseVoiceSmall_int8.mlmodelc/model.mil
SenseVoiceSmall_int8.mlmodelc/weights/weight.bin
SenseVoicePreprocessor.mlmodelc/coremldata.bin
SenseVoicePreprocessor.mlmodelc/model.mil
SenseVoicePreprocessor.mlmodelc/weights/weight.bin
silero-vad-unified-256ms-v6.2.1.mlmodelc/coremldata.bin
silero-vad-unified-256ms-v6.2.1.mlmodelc/metadata.json
silero-vad-unified-256ms-v6.2.1.mlmodelc/model.mil
silero-vad-unified-256ms-v6.2.1.mlmodelc/weights/weight.bin
vocab.json
qwen3-0.6b-ane/vocab.json
qwen3-0.6b-ane/merges.txt
qwen3-0.6b-ane/qwen_embeddings.mlmodelc/weights/weight.bin
qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/weights/weight.bin
qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/weights/weight.bin"

say() {
    printf 'voxflow-install: %s\n' "$*"
}

die() {
    printf 'voxflow-install: error: %s\n' "$*" >&2
    exit 1
}

need() {
    command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

usage() {
    cat <<EOF
Usage: install.sh [--user | --system] [--print-tag] [--help]

Installs the latest VoxFlow GitHub release for this machine.
  macOS 15+ (arm64, x86_64)   VoxFlow-<tag>-macos-universal.pkg (system or --user)
  Linux x86_64 with apt       voxflow_<ver>_amd64.deb via apt-get (or --user tarball)
  Linux x86_64 without apt    voxflow-<tag>-linux-x86_64.tar.gz into ~/.local

Environment:
  VOXFLOW_VERSION         install this tag instead of the latest release (v0.1.12 or 0.1.12)
  VOXFLOW_INSTALL_MODE    system or user (default: auto)
  VOXFLOW_INSTALL_METHOD  Linux only: deb or tarball (default: deb when dpkg and apt-get exist)
EOF
}

valid_tag() {
    case "$1" in
        */* | *' '* | '') return 1 ;;
        v[0-9]*.[0-9]*) return 0 ;;
        *) return 1 ;;
    esac
}

resolve_tag() {
    if [ -n "${VOXFLOW_VERSION:-}" ]; then
        case "${VOXFLOW_VERSION}" in
            v*) tag="${VOXFLOW_VERSION}" ;;
            *) tag="v${VOXFLOW_VERSION}" ;;
        esac
        valid_tag "${tag}" || die "VOXFLOW_VERSION=${VOXFLOW_VERSION} is not a release tag like v0.1.7"
        printf '%s\n' "${tag}"
        return 0
    fi
    url="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "${GITHUB_URL}/releases/latest" 2>/dev/null || true)"
    tag="${url##*/tag/}"
    if [ "${tag}" = "${url}" ] || ! valid_tag "${tag}"; then
        tag="$(curl -fsSL -H 'Accept: application/vnd.github+json' \
            "https://api.github.com/repos/${REPO}/releases/latest" 2>/dev/null \
            | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1 || true)"
    fi
    valid_tag "${tag}" || die "cannot resolve the latest release tag of ${GITHUB_URL}"
    printf '%s\n' "${tag}"
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        die "neither sha256sum nor shasum is available"
    fi
}

fetch() {
    if [ -t 2 ]; then
        progress="--progress-bar"
    else
        progress="-sS"
    fi
    curl -fL --retry 5 --retry-delay 2 --retry-connrefused --connect-timeout 20 "${progress}" -o "$2" "$1" \
        || die "download failed: $1"
}

fetch_release_asset() {
    say "downloading $1"
    fetch "${GITHUB_URL}/releases/download/${TAG}/$1" "${WORK}/$1"
    expected="$(awk -v f="$1" '$2 == f || $2 == ("*" f) {print $1; exit}' "${WORK}/SHA256SUMS.txt")"
    [ -n "${expected}" ] || die "SHA256SUMS.txt of ${TAG} has no entry for $1"
    actual="$(sha256_of "${WORK}/$1")"
    [ "${actual}" = "${expected}" ] || die "SHA-256 mismatch for $1 (expected ${expected}, got ${actual})"
    say "verified SHA-256 $1"
}

as_root() {
    if [ "$(id -u)" -eq 0 ]; then
        "$@"
    elif [ ! -t 0 ] && ( : </dev/tty ) 2>/dev/null; then
        sudo "$@" </dev/tty
    else
        sudo "$@"
    fi
}

can_root() {
    [ "$(id -u)" -eq 0 ] || command -v sudo >/dev/null 2>&1
}

models_complete() {
    [ -d "$1" ] || return 1
    for rel in ${MODEL_FILES}; do
        [ -s "$1/${rel}" ] || return 1
    done
    return 0
}

coreml_models_complete() {
    [ -d "$1" ] || return 1
    for rel in ${COREML_MODEL_FILES}; do
        [ -s "$1/${rel}" ] || return 1
    done
    return 0
}

install_models_to() {
    models_dst="$1"
    if models_complete "${models_dst}"; then
        say "models already present in ${models_dst}"
        return 0
    fi
    bundle="voxflow-models-ncnn-${TAG}.tar.gz"
    fetch_release_asset "${bundle}"
    models_parent="$(dirname "${models_dst}")"
    mkdir -p "${models_parent}"
    stage="${models_dst}.tmp.$$"
    rm -rf "${stage}"
    mkdir -p "${stage}"
    tar -xzf "${WORK}/${bundle}" -C "${stage}"
    rm -f "${WORK}/${bundle}"
    if [ -d "${stage}/models/silero-vad" ]; then
        mv "${stage}/models" "${stage}.inner"
        rm -rf "${stage}"
        mv "${stage}.inner" "${stage}"
    fi
    models_complete "${stage}" || { rm -rf "${stage}"; die "${bundle} is missing model files"; }
    rm -rf "${models_dst}"
    mv "${stage}" "${models_dst}"
    say "models installed in ${models_dst}"
}

install_coreml_models_to() {
    coreml_dst="$1"
    if coreml_models_complete "${coreml_dst}"; then
        say "CoreML ANE models already present in ${coreml_dst}"
        return 0
    fi
    bundle="voxflow-models-coreml-ane-${TAG}.tar.gz"
    fetch_release_asset "${bundle}"
    coreml_parent="$(dirname "${coreml_dst}")"
    mkdir -p "${coreml_parent}"
    stage="${coreml_dst}.tmp.$$"
    rm -rf "${stage}"
    mkdir -p "${stage}"
    tar -xzf "${WORK}/${bundle}" -C "${stage}"
    rm -f "${WORK}/${bundle}"
    if [ -d "${stage}/coreml-ane/SenseVoiceSmall_int8.mlmodelc" ]; then
        mv "${stage}/coreml-ane" "${stage}.inner"
        rm -rf "${stage}"
        mv "${stage}.inner" "${stage}"
    elif [ -d "${stage}/CoreMLModels/SenseVoiceSmall_int8.mlmodelc" ]; then
        mv "${stage}/CoreMLModels" "${stage}.inner"
        rm -rf "${stage}"
        mv "${stage}.inner" "${stage}"
    fi
    coreml_models_complete "${stage}" || { rm -rf "${stage}"; die "${bundle} is missing CoreML ANE model files"; }
    rm -rf "${coreml_dst}"
    mv "${stage}" "${coreml_dst}"
    say "CoreML ANE models installed in ${coreml_dst}"
}

install_models() {
    install_models_to "${XDG_DATA_HOME:-${HOME}/.local/share}/voxflow/models"
}

install_macos_models() {
    if [ "${ARCH}" = "arm64" ]; then
        if [ "$(id -u)" -eq 0 ]; then
            mac_coreml_dst="/Library/Application Support/VoxFlow/CoreMLModels"
            install_coreml_models_to "${mac_coreml_dst}"
            chmod -R a+rX "/Library/Application Support/VoxFlow"
        else
            mac_coreml_dst="${HOME}/Library/Application Support/VoxFlow/CoreMLModels"
            install_coreml_models_to "${mac_coreml_dst}"
        fi
    else
        if [ "$(id -u)" -eq 0 ]; then
            mac_models_dst="/Library/Application Support/VoxFlow/models"
            install_models_to "${mac_models_dst}"
            chmod -R a+rX "/Library/Application Support/VoxFlow"
        else
            mac_models_dst="${HOME}/Library/Application Support/VoxFlow/models"
            install_models_to "${mac_models_dst}"
        fi
    fi
}

enable_user_service() {
    command -v systemctl >/dev/null 2>&1 || return 0
    systemctl --user show-environment >/dev/null 2>&1 || return 0
    systemctl --user daemon-reload >/dev/null 2>&1 || true
    systemctl --user enable voxflow.service >/dev/null 2>&1 || true
    systemctl --user restart voxflow.service >/dev/null 2>&1 || true
}

can_noninteractive_root() {
    [ "$(id -u)" -eq 0 ] || (command -v sudo >/dev/null 2>&1 && sudo -n true >/dev/null 2>&1)
}

has_interactive_tty() {
    if [ -t 0 ]; then
        return 0
    fi
    if { [ -t 1 ] || [ -t 2 ]; } && ( : </dev/tty ) 2>/dev/null; then
        return 0
    fi
    return 1
}

macos_lsregister() {
    lsreg="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    if [ -x "${lsreg}" ]; then
        "${lsreg}" "$@" >/dev/null 2>&1 || true
    fi
}

terminate_voxflow_macos() {
    killall VoxFlowMac 2>/dev/null || true
    i=0
    while [ "${i}" -lt 10 ]; do
        pgrep -x VoxFlowMac >/dev/null 2>&1 || return 0
        sleep 0.1
        i=$((i + 1))
    done
    killall -9 VoxFlowMac 2>/dev/null || true
}

purge_macos_user_bundles() {
    for stale in "${HOME}/Applications/VoxFlow.app" "${HOME}/Library/Input Methods/VoxFlow.app"; do
        if [ -d "${stale}" ]; then
            macos_lsregister -u "${stale}"
            rm -rf "${stale}"
        fi
    done
}

install_macos_user_pkg() {
    pkg_file="$1"
    expand_dir="${WORK}/expanded"
    rm -rf "${expand_dir}"
    pkgutil --expand-full "${pkg_file}" "${expand_dir}"
    payload_ime="${expand_dir}/VoxFlowComponent.pkg/Payload/Library/Input Methods/VoxFlow.app"
    payload_launcher="${expand_dir}/VoxFlowComponent.pkg/Payload/Applications/VoxFlow.app"
    [ -d "${payload_ime}" ] || die "expanded package missing Input Methods payload"

    terminate_voxflow_macos

    for sys_stale in "/Applications/VoxFlow.app" "/Library/Input Methods/VoxFlow.app"; do
        if [ -d "${sys_stale}" ]; then
            macos_lsregister -u "${sys_stale}"
            if can_noninteractive_root || has_interactive_tty; then
                as_root rm -rf "${sys_stale}" 2>/dev/null || true
                as_root pkgutil --forget com.voxflow.inputmethod.macos.pkg >/dev/null 2>&1 || true
            fi
        fi
    done

    dest_dir="${HOME}/Library/Input Methods"
    target_app="${dest_dir}/VoxFlow.app"
    tmp_app="${dest_dir}/.VoxFlow.app.tmp.$$"
    mkdir -p "${dest_dir}"
    rm -rf "${tmp_app}"
    ditto "${payload_ime}" "${tmp_app}"
    xattr -dr com.apple.quarantine "${tmp_app}" 2>/dev/null || true
    xattr -d "com.apple.lastuseddate#PS" "${tmp_app}" 2>/dev/null || true
    xattr -d "com.apple.metadata:kMDItemLastUsedDate" "${tmp_app}" 2>/dev/null || true
    rm -rf "${target_app}"
    mv "${tmp_app}" "${target_app}"
    macos_lsregister -u "${target_app}"

    if [ -d "${payload_launcher}" ]; then
        user_apps="${HOME}/Applications"
        user_launcher="${user_apps}/VoxFlow.app"
        tmp_launcher="${user_apps}/.VoxFlow.app.tmp.$$"
        mkdir -p "${user_apps}"
        rm -rf "${tmp_launcher}"
        ditto "${payload_launcher}" "${tmp_launcher}"
        xattr -dr com.apple.quarantine "${tmp_launcher}" 2>/dev/null || true
        rm -rf "${user_launcher}"
        mv "${tmp_launcher}" "${user_launcher}"
        macos_lsregister -f "${user_launcher}"
    fi

    if [ -x "${target_app}/Contents/MacOS/voxflow-register-ime" ]; then
        "${target_app}/Contents/MacOS/voxflow-register-ime" "${target_app}" || true
    fi
    if /usr/bin/codesign -dv "${target_app}" 2>&1 | /usr/bin/grep -q "TeamIdentifier=not set"; then
        /usr/bin/tccutil reset Accessibility com.voxflow.inputmethod.macos 2>/dev/null || true
    fi
    if [ -x "${target_app}/Contents/MacOS/VoxFlowMac" ]; then
        "${target_app}/Contents/MacOS/VoxFlowMac" --open-welcome </dev/null >/dev/null 2>&1 &
    fi
    say "VoxFlow ${TAG} installed in ${target_app} and ${HOME}/Applications/VoxFlow.app"
}

install_macos() {
    pkg="VoxFlow-${TAG}-macos-universal.pkg"
    fetch_release_asset "${pkg}"
    install_macos_models
    if [ "${INSTALL_MODE}" = "user" ]; then
        install_macos_user_pkg "${WORK}/${pkg}"
        return 0
    fi
    if [ "${INSTALL_MODE}" = "auto" ] && ! can_noninteractive_root && ! has_interactive_tty; then
        say "no interactive sudo terminal available, installing into ~/Library/Input Methods and ~/Applications"
        install_macos_user_pkg "${WORK}/${pkg}"
        return 0
    fi
    say "running installer(8), sudo may ask for your password"
    if as_root /usr/sbin/installer -pkg "${WORK}/${pkg}" -target /; then
        purge_macos_user_bundles
        macos_lsregister -u "/Library/Input Methods/VoxFlow.app"
        macos_lsregister -f "/Applications/VoxFlow.app"
        if [ -x "/Library/Input Methods/VoxFlow.app/Contents/MacOS/voxflow-register-ime" ]; then
            "/Library/Input Methods/VoxFlow.app/Contents/MacOS/voxflow-register-ime" "/Library/Input Methods/VoxFlow.app" >/dev/null 2>&1 || true
        fi
        say "VoxFlow ${TAG} installed in /Applications/VoxFlow.app and /Library/Input Methods/VoxFlow.app"
        return 0
    fi
    if [ "${INSTALL_MODE}" = "auto" ]; then
        say "system installer unavailable without root, falling back to ~/Library/Input Methods and ~/Applications"
        install_macos_user_pkg "${WORK}/${pkg}"
        return 0
    fi
    die "system-wide package installation failed"
}

install_linux_deb() {
    deb="voxflow_${TAG#v}_amd64.deb"
    fetch_release_asset "${deb}"
    chmod 0755 "${WORK}"
    chmod 0644 "${WORK}/${deb}"
    say "running apt-get install, sudo may ask for your password"
    if ! as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y --allow-downgrades "${WORK}/${deb}"; then
        say "refreshing apt package lists and retrying"
        as_root env DEBIAN_FRONTEND=noninteractive apt-get update
        as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y --allow-downgrades "${WORK}/${deb}"
    fi
    install_models
    enable_user_service
    say "VoxFlow ${TAG} installed in /usr/bin/voxflow-linux-daemon"
}

install_linux_tarball() {
    need bash
    archive="voxflow-${TAG}-linux-x86_64.tar.gz"
    fetch_release_asset "${archive}"
    tar -xzf "${WORK}/${archive}" -C "${WORK}"
    install_models
    VOXFLOW_VERSION="${TAG}" bash "${WORK}/voxflow-${TAG}-linux-x86_64/install-linux.sh" --user
    say "VoxFlow ${TAG} installed in ${HOME}/.local/bin/voxflow-linux-daemon"
    case ":${PATH}:" in
        *":${HOME}/.local/bin:"*) ;;
        *) say "add ${HOME}/.local/bin to PATH to run voxflow-linux-daemon" ;;
    esac
}

install_linux() {
    case "${LINUX_METHOD}" in
        deb) install_linux_deb ;;
        tarball) install_linux_tarball ;;
    esac
}

PRINT_TAG=0
INSTALL_MODE="${VOXFLOW_INSTALL_MODE:-auto}"
for arg in "$@"; do
    case "${arg}" in
        --user) INSTALL_MODE="user" ;;
        --system) INSTALL_MODE="system" ;;
        --print-tag) PRINT_TAG=1 ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done
case "${INSTALL_MODE}" in
    auto | user | system) ;;
    *) die "VOXFLOW_INSTALL_MODE must be auto, user, or system (got ${INSTALL_MODE})" ;;
esac

OS="$(uname -s)"
ARCH="${VOXFLOW_HOST_ARCH:-$(uname -m)}"
case "${OS}" in
    MINGW* | MSYS* | CYGWIN* | Windows_NT)
        say "Windows detected. Run this in PowerShell instead:"
        printf '  irm %s | iex\n' "${PS1_URL}"
        exit 1
        ;;
    Darwin)
        if [ -z "${VOXFLOW_HOST_ARCH:-}" ] && [ "${ARCH}" != "arm64" ] && [ "$(/usr/sbin/sysctl -n hw.optional.arm64 2>/dev/null || printf 0)" = "1" ]; then
            ARCH="arm64"
        fi
        case "${ARCH}" in
            arm64 | x86_64) ;;
            *) die "unsupported macOS architecture ${ARCH}" ;;
        esac
        major="$(sw_vers -productVersion 2>/dev/null | cut -d. -f1)"
        case "${major}" in
            '' | *[!0-9]*) ;;
            *) [ "${major}" -ge 15 ] || die "VoxFlow requires macOS 15 or newer (found $(sw_vers -productVersion))" ;;
        esac
        ;;
    Linux)
        case "${ARCH}" in
            x86_64 | amd64) ;;
            *) die "unsupported Linux architecture ${ARCH}; VoxFlow ships x86_64 Linux builds" ;;
        esac
        LINUX_METHOD="${VOXFLOW_INSTALL_METHOD:-}"
        if [ -z "${LINUX_METHOD}" ]; then
            if [ "${INSTALL_MODE}" = "user" ]; then
                LINUX_METHOD="tarball"
            elif command -v dpkg >/dev/null 2>&1 && command -v apt-get >/dev/null 2>&1 && can_root && (can_noninteractive_root || has_interactive_tty); then
                LINUX_METHOD="deb"
            else
                LINUX_METHOD="tarball"
            fi
        fi
        case "${LINUX_METHOD}" in
            deb | tarball) ;;
            *) die "VOXFLOW_INSTALL_METHOD must be deb or tarball (got ${LINUX_METHOD})" ;;
        esac
        ;;
    *) die "unsupported operating system ${OS}; VoxFlow supports macOS, Linux x86_64, Windows, and iOS" ;;
esac

need curl
TAG="$(resolve_tag)"
if [ "${PRINT_TAG}" -eq 1 ]; then
    printf '%s\n' "${TAG}"
    exit 0
fi

need tar
need awk
WORK="$(mktemp -d "${TMPDIR:-/tmp}/voxflow-install.XXXXXX")"
trap 'rm -rf "${WORK}"' EXIT
trap 'exit 130' HUP INT TERM

say "installing VoxFlow ${TAG} for ${OS} ${ARCH}"
fetch "${GITHUB_URL}/releases/download/${TAG}/SHA256SUMS.txt" "${WORK}/SHA256SUMS.txt"

case "${OS}" in
    Darwin) install_macos ;;
    Linux) install_linux ;;
esac
