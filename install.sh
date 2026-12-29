#!/bin/sh
set -eu

REPO="${VOXFLOW_REPO:-focus000/VoxFlow}"
GITHUB_URL="https://github.com/${REPO}"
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
streaming-zipformer-small/tokens.txt"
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
vocab.json"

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
Usage: install.sh [--print-tag] [--help]

Installs the latest VoxFlow GitHub release for this machine.
  macOS 15+ (arm64, x86_64)   VoxFlow-<tag>-macos-universal.pkg via installer(8)
  Linux x86_64 with apt       voxflow_<ver>_amd64.deb via apt-get
  Linux x86_64 without apt    voxflow-<tag>-linux-x86_64.tar.gz into ~/.local

Environment:
  VOXFLOW_VERSION         install this tag instead of the latest release (v0.1.8 or 0.1.8)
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
        valid_tag "${tag}" || die "VOXFLOW_VERSION=${VOXFLOW_VERSION} is not a release tag like v0.1.8"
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
    curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 "${progress}" -o "$2" "$1" \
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

register_gnome_shortcut() {
    case "${XDG_CURRENT_DESKTOP:-}" in
        *GNOME* | *gnome*) ;;
        *) return 0 ;;
    esac
    command -v gsettings >/dev/null 2>&1 || return 0
    command -v python3 >/dev/null 2>&1 || return 0
    VOXFLOW_GNOME_CMD="$1" python3 - <<'PY' >/dev/null 2>&1 || true
import ast
import os
import subprocess
import sys

SCHEMA = "org.gnome.settings-daemon.plugins.media-keys"
CUSTOM_SCHEMA = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding"
VF_PATH = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/voxflow/"
CMD = os.environ["VOXFLOW_GNOME_CMD"]

def gget(schema, key):
    res = subprocess.run(["gsettings", "get", schema, key], capture_output=True, text=True)
    if res.returncode != 0:
        return None
    return res.stdout.strip()

def gset(schema, key, val):
    subprocess.run(
        ["gsettings", "set", schema, key, val],
        check=False,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )

raw_list = gget(SCHEMA, "custom-keybindings")
if raw_list is None:
    sys.exit(0)

if raw_list.startswith("@as "):
    paths = []
else:
    try:
        parsed = ast.literal_eval(raw_list)
        paths = [str(p) for p in parsed if isinstance(p, str)]
    except Exception:
        sys.exit(0)

f5_taken_elsewhere = False
for check_schema in ("org.gnome.desktop.wm.keybindings", SCHEMA):
    all_res = subprocess.run(["gsettings", "list-recursively", check_schema], capture_output=True, text=True)
    if all_res.returncode == 0:
        for line in all_res.stdout.splitlines():
            if "'F5'" in line or '"F5"' in line:
                f5_taken_elsewhere = True
                break

for p in paths:
    if p == VF_PATH:
        continue
    b = gget(f"{CUSTOM_SCHEMA}:{p}", "binding") or ""
    if b.strip(" '\"").upper() == "F5":
        f5_taken_elsewhere = True
        break

if VF_PATH not in paths:
    paths.append(VF_PATH)
    gset(SCHEMA, "custom-keybindings", repr(paths))

vf_spec = f"{CUSTOM_SCHEMA}:{VF_PATH}"
gset(vf_spec, "name", "VoxFlow Voice Input")
gset(vf_spec, "command", CMD)
existing_binding = (gget(vf_spec, "binding") or "").strip(" '\"")
if not existing_binding and not f5_taken_elsewhere:
    gset(vf_spec, "binding", "F5")
PY
}

enable_user_service() {
    if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
        dbus-update-activation-environment --systemd \
            DISPLAY WAYLAND_DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP \
            DBUS_SESSION_BUS_ADDRESS PULSE_SERVER PIPEWIRE_RUNTIME_DIR >/dev/null 2>&1 \
            || systemctl --user import-environment \
                DISPLAY WAYLAND_DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP \
                DBUS_SESSION_BUS_ADDRESS PULSE_SERVER PIPEWIRE_RUNTIME_DIR >/dev/null 2>&1 \
            || true
        systemctl --user daemon-reload >/dev/null 2>&1 || true
        systemctl --user enable voxflow.service >/dev/null 2>&1 || true
        systemctl --user restart voxflow.service >/dev/null 2>&1 || true
    fi

    sock_path="${VOXFLOW_SOCKET:-${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/voxflow.sock}"
    if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
        wait_step=0
        while [ "${wait_step}" -lt 8 ]; do
            [ -S "${sock_path}" ] && break
            sleep 0.25 2>/dev/null || sleep 1
            wait_step=$((wait_step + 1))
        done
        if [ ! -S "${sock_path}" ] && [ -x /usr/bin/voxflow-linux-daemon ]; then
            nohup /usr/bin/voxflow-linux-daemon --daemon </dev/null >/dev/null 2>&1 &
        fi
    fi
}

remove_stale_macos_user_bundles() {
    lsreg="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    for legacy_bundle in \
        "${HOME}/Library/Input Methods/VoxFlow.app" \
        "${HOME}/Applications/VoxFlow.app"; do
        if [ -d "${legacy_bundle}" ]; then
            say "removing legacy user bundle ${legacy_bundle}"
            if [ -x "${lsreg}" ]; then
                "${lsreg}" -u "${legacy_bundle}" >/dev/null 2>&1 || true
            fi
            rm -rf "${legacy_bundle}" 2>/dev/null || as_root rm -rf "${legacy_bundle}" 2>/dev/null || true
        fi
    done
}

install_macos() {
    pkg="VoxFlow-${TAG}-macos-universal.pkg"
    fetch_release_asset "${pkg}"
    install_macos_models
    remove_stale_macos_user_bundles
    say "running installer(8), sudo may ask for your password"
    as_root /usr/sbin/installer -pkg "${WORK}/${pkg}" -target /
    remove_stale_macos_user_bundles
    say "VoxFlow ${TAG} installed in /Applications/VoxFlow.app and /Library/Input Methods/VoxFlow.app"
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
    register_gnome_shortcut "/usr/bin/voxflow-linux-daemon --toggle"
    say "VoxFlow ${TAG} installed in /usr/bin/voxflow-linux-daemon"
    say "Hold F5 to speak, run 'voxflow toggle' for hands-free, or 'voxflow doctor' to verify"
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
    say "Hold F5 to speak, run 'voxflow toggle' for hands-free, or 'voxflow doctor' to verify"
}

install_linux() {
    case "${LINUX_METHOD}" in
        deb) install_linux_deb ;;
        tarball) install_linux_tarball ;;
    esac
}

PRINT_TAG=0
for arg in "$@"; do
    case "${arg}" in
        --print-tag) PRINT_TAG=1 ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done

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
            if command -v dpkg >/dev/null 2>&1 && command -v apt-get >/dev/null 2>&1 && can_root; then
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
