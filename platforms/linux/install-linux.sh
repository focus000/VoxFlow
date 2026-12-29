#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CANDIDATE_REPO_ROOT="$(if cd "${SCRIPT_DIR}/../.." 2>/dev/null; then pwd; fi)"
if [[ -n "${CANDIDATE_REPO_ROOT}" && -f "${CANDIDATE_REPO_ROOT}/Cargo.toml" && -d "${CANDIDATE_REPO_ROOT}/crates/voxflow-hw" ]]; then
    REPO_ROOT="${CANDIDATE_REPO_ROOT}"
    IN_SOURCE_REPO=1
else
    REPO_ROOT=""
    IN_SOURCE_REPO=0
fi

MODE="user"
PREFIX="${HOME}/.local"
CUSTOM_PREFIX=0
SKIP_BUILD=0
FORCE_BUILD=0
SKIP_SYSTEMD=0
SKIP_MODELS=0
REPO="${VOXFLOW_GITHUB_REPO:-focus000/VoxFlow}"
VERSION="${VOXFLOW_VERSION:-}"

REQUIRED_MODEL_HASHES=(
    "63f6ae6da5fd9a7667bd0ae545bdea9ede7ac8d64862cea4c7358283da31ae69:silero-vad/silero.ncnn.param"
    "f5e25dca6a759781caf9922cffffdb3124655a951237d1928d93224433cbd8ee:silero-vad/silero.ncnn.bin"
    "5360612cabac83b51426b036bf93aa5806e0d5ec15de20b57ae024e7b6a25bb7:sense-voice-int8/model.ncnn.param"
    "21f6a09a6864175f09a8bb8d420d4a455ea492566d2f10404d6131cd3dab8f3c:sense-voice-int8/model.ncnn.bin"
    "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc:sense-voice-int8/tokens.txt"
    "8025162b7d5042a4b06f3794fcd6bda7533eec65ce50533df7d8b0d91ff70887:streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.param"
    "0d3678d99dbb821d127511552c5c8451319a24469c5e5fbd9da1f7084254240f:streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin"
    "cb88f5894978fd3e85369d2f8ea55621809fceb2b5158243fb0cd025eb4f1aaf:streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.param"
    "4d1bb6ff7176907da2d19f451ba5ac13d72b56c675c8c41abd6e2f35e99bd435:streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.bin"
    "75f733e68e479904181fdcf48a6a717b2b0fecbd364413e73bd44f25828922ce:streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.param"
    "2ee60ac939e61494ef3cacf2768e0d786ed7461e636664f078dd6829877b6377:streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.bin"
    "a8e0e4ec53810e433789b54a5c0134a7eaa2ffca595a6334d54c00da858841d3:streaming-zipformer-small/tokens.txt"
)

while [[ $# -gt 0 ]]; do
    case "$1" in
        --user)
            MODE="user"
            PREFIX="${HOME}/.local"
            CUSTOM_PREFIX=0
            shift
            ;;
        --system)
            MODE="system"
            PREFIX="/usr"
            CUSTOM_PREFIX=0
            shift
            ;;
        --prefix)
            PREFIX="$2"
            CUSTOM_PREFIX=1
            shift 2
            ;;
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        --build)
            FORCE_BUILD=1
            shift
            ;;
        --skip-systemd)
            SKIP_SYSTEMD=1
            shift
            ;;
        --skip-models)
            SKIP_MODELS=1
            shift
            ;;
        --version)
            VERSION="$2"
            shift 2
            ;;
        --help|-h)
            printf 'Usage: %s [--user | --system | --prefix <dir>] [--skip-build | --build] [--skip-systemd] [--skip-models] [--version <vX.Y.Z>]\n' "$0"
            exit 0
            ;;
        *)
            printf 'install-linux.sh: unknown option %s\n' "$1" >&2
            exit 2
            ;;
    esac
done

resolve_latest_tag() {
    local url tag
    url="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest" 2>/dev/null || true)"
    tag="${url##*/tag/}"
    if [[ "${tag}" == "${url}" || ! "${tag}" =~ ^v[0-9]+\.[0-9]+ || "${tag}" == */* ]]; then
        tag="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" 2>/dev/null \
            | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1 || true)"
    fi
    if [[ ! "${tag}" =~ ^v[0-9]+\.[0-9]+ ]]; then
        printf 'install-linux.sh: cannot resolve the latest release tag of %s; pass --version <vX.Y.Z>\n' "${REPO}" >&2
        exit 1
    fi
    printf '%s\n' "${tag}"
}

if [[ -z "${VERSION}" && -f "${SCRIPT_DIR}/VERSION" ]]; then
    VERSION="$(tr -d '[:space:]' < "${SCRIPT_DIR}/VERSION")"
fi
if [[ -z "${VERSION}" && "${IN_SOURCE_REPO}" -eq 1 ]]; then
    VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "${REPO_ROOT}/Cargo.toml" | head -n 1)"
fi
if [[ -z "${VERSION}" ]]; then
    VERSION="$(resolve_latest_tag)"
fi
if [[ "${VERSION}" != v* ]]; then
    VERSION="v${VERSION}"
fi

MODELS_BUNDLE_NAME="voxflow-models-ncnn-${VERSION}.tar.gz"
MODELS_RELEASE_URL_DEFAULT="https://github.com/${REPO}/releases/download/${VERSION}/${MODELS_BUNDLE_NAME}"
MODELS_RELEASE_URL="${VOXFLOW_MODELS_URL:-${MODELS_RELEASE_URL_DEFAULT}}"
MODELS_RELEASE_SHA256="${VOXFLOW_MODELS_SHA256:-}"

install_atomic() {
    local src="$1"
    local dst="$2"
    local mode="$3"
    local dir
    dir="$(dirname "${dst}")"
    mkdir -p "${dir}"
    local tmp="${dst}.tmp.$$"
    cp -f "${src}" "${tmp}"
    chmod "${mode}" "${tmp}"
    mv -f "${tmp}" "${dst}"
}

sha256_of_file() {
    local path="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "${path}" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "${path}" | awk '{print $1}'
    else
        python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "${path}"
    fi
}

models_dir_complete() {
    local root="$1"
    local entry rel
    [[ -d "${root}" ]] || return 1
    for entry in "${REQUIRED_MODEL_HASHES[@]}"; do
        rel="${entry#*:}"
        [[ -s "${root}/${rel}" ]] || return 1
    done
    return 0
}

verify_models_dir_sha256() {
    local root="$1"
    local entry expected rel actual
    for entry in "${REQUIRED_MODEL_HASHES[@]}"; do
        expected="${entry%%:*}"
        rel="${entry#*:}"
        if [[ ! -f "${root}/${rel}" ]]; then
            printf 'install-linux.sh: missing model file %s/%s\n' "${root}" "${rel}" >&2
            return 1
        fi
        actual="$(sha256_of_file "${root}/${rel}")"
        if [[ "${actual}" != "${expected}" ]]; then
            printf 'install-linux.sh: SHA-256 mismatch on %s (expected %s, got %s)\n' "${rel}" "${expected}" "${actual}" >&2
            return 1
        fi
    done
    return 0
}

resolve_asset_path() {
    local flat_path="$1"
    local repo_path="$2"
    if [[ -f "${flat_path}" ]]; then
        printf '%s\n' "${flat_path}"
    elif [[ -f "${repo_path}" ]]; then
        printf '%s\n' "${repo_path}"
    else
        printf 'install-linux.sh: missing required asset (%s or %s)\n' "${flat_path}" "${repo_path}" >&2
        exit 1
    fi
}

PREBUILT_READY=0
if [[ -f "${SCRIPT_DIR}/voxflow-linux-daemon" && -f "${SCRIPT_DIR}/libvoxflow-fcitx5.so" && -f "${SCRIPT_DIR}/ibus-engine-voxflow" ]]; then
    PREBUILT_READY=1
fi

if [[ "${PREBUILT_READY}" -eq 1 && "${FORCE_BUILD}" -eq 0 ]]; then
    DAEMON_BIN="${SCRIPT_DIR}/voxflow-linux-daemon"
    FCITX5_SO="${SCRIPT_DIR}/libvoxflow-fcitx5.so"
    IBUS_BIN="${SCRIPT_DIR}/ibus-engine-voxflow"
else
    if [[ "${IN_SOURCE_REPO}" -eq 0 ]]; then
        printf 'install-linux.sh: prebuilt binaries missing next to script and no Cargo workspace found\n' >&2
        exit 1
    fi
    CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
    if [[ "${SKIP_BUILD}" -eq 0 ]]; then
        CARGO_TARGET_DIR="${CARGO_TARGET_DIR}" RUSTFLAGS="-D warnings" \
            cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" -p voxflow-linux-daemon --release

        cmake -S "${SCRIPT_DIR}/fcitx5-voxflow" -B "${SCRIPT_DIR}/fcitx5-voxflow/build" \
            -DCMAKE_BUILD_TYPE=Release
        cmake --build "${SCRIPT_DIR}/fcitx5-voxflow/build" --parallel

        cmake -S "${SCRIPT_DIR}/ibus-voxflow" -B "${SCRIPT_DIR}/ibus-voxflow/build" \
            -DCMAKE_BUILD_TYPE=Release \
            -DIBUS_LIBEXECDIR="${PREFIX}/libexec"
        cmake --build "${SCRIPT_DIR}/ibus-voxflow/build" --parallel
    fi
    DAEMON_BIN="${CARGO_TARGET_DIR}/release/voxflow-linux-daemon"
    FCITX5_SO="${SCRIPT_DIR}/fcitx5-voxflow/build/libvoxflow-fcitx5.so"
    IBUS_BIN="${SCRIPT_DIR}/ibus-voxflow/build/ibus-engine-voxflow"
fi

FCITX_ADDON_CONF="$(resolve_asset_path "${SCRIPT_DIR}/voxflow-addon.conf" "${SCRIPT_DIR}/fcitx5-voxflow/voxflow-addon.conf")"
FCITX_IM_CONF="$(resolve_asset_path "${SCRIPT_DIR}/voxflow.conf" "${SCRIPT_DIR}/fcitx5-voxflow/voxflow.conf")"
IBUS_XML_IN="$(resolve_asset_path "${SCRIPT_DIR}/voxflow.xml.in" "${SCRIPT_DIR}/ibus-voxflow/voxflow.xml.in")"
SYSTEMD_SERVICE_IN="$(resolve_asset_path "${SCRIPT_DIR}/voxflow.service" "${SCRIPT_DIR}/systemd/voxflow.service")"

install_atomic "${DAEMON_BIN}" "${PREFIX}/bin/voxflow-linux-daemon" 0755
ln -sf voxflow-linux-daemon "${PREFIX}/bin/voxflow"
install_atomic "${IBUS_BIN}" "${PREFIX}/libexec/ibus-engine-voxflow" 0755

if [[ "${MODE}" == "system" ]]; then
    MULTIARCH="$(dpkg-architecture -qDEB_HOST_MULTIARCH 2>/dev/null || uname -m)"
    if [[ -d "${PREFIX}/lib/${MULTIARCH}/fcitx5" ]]; then
        FCITX_LIB_DIR="${PREFIX}/lib/${MULTIARCH}/fcitx5"
    else
        FCITX_LIB_DIR="${PREFIX}/lib/fcitx5"
    fi
else
    FCITX_LIB_DIR="${PREFIX}/lib/fcitx5"
fi

install_atomic "${FCITX5_SO}" "${FCITX_LIB_DIR}/libvoxflow-fcitx5.so" 0755
install_atomic "${FCITX_ADDON_CONF}" "${PREFIX}/share/fcitx5/addon/voxflow.conf" 0644
install_atomic "${FCITX_IM_CONF}" "${PREFIX}/share/fcitx5/inputmethod/voxflow.conf" 0644

TMP_XML="$(mktemp)"
sed "s|@IBUS_LIBEXECDIR@|${PREFIX}/libexec|g; s|@PROJECT_VERSION@|${VERSION#v}|g" \
    "${IBUS_XML_IN}" > "${TMP_XML}"
install_atomic "${TMP_XML}" "${PREFIX}/share/ibus/component/voxflow.xml" 0644
rm -f "${TMP_XML}"

if [[ "${MODE}" == "user" && "${CUSTOM_PREFIX}" -eq 0 && -n "${XDG_DATA_HOME:-}" ]]; then
    MODELS_DST="${XDG_DATA_HOME}/voxflow/models"
else
    MODELS_DST="${PREFIX}/share/voxflow/models"
fi

release_models_sha256() {
    if [[ -n "${MODELS_RELEASE_SHA256}" || "${MODELS_RELEASE_URL}" != "${MODELS_RELEASE_URL_DEFAULT}" ]]; then
        printf '%s\n' "${MODELS_RELEASE_SHA256}"
        return 0
    fi
    curl -fsSL --retry 2 --connect-timeout 15 \
        "https://github.com/${REPO}/releases/download/${VERSION}/SHA256SUMS.txt" 2>/dev/null \
        | awk -v f="${MODELS_BUNDLE_NAME}" '$2 == f || $2 == ("*" f) {print $1; exit}' || true
}

unpack_release_models_tarball() {
    local tarball="$1"
    local stage_dir="$2"
    local expected_sha="${3:-}"
    if [[ -n "${expected_sha}" ]]; then
        local got_sha
        got_sha="$(sha256_of_file "${tarball}")"
        if [[ "${got_sha}" != "${expected_sha}" ]]; then
            printf 'install-linux.sh: release models archive SHA-256 mismatch (expected %s, got %s)\n' "${expected_sha}" "${got_sha}" >&2
            return 1
        fi
    fi
    local raw_unpack="${stage_dir}.raw"
    rm -rf "${raw_unpack}" "${stage_dir}"
    mkdir -p "${raw_unpack}"
    tar -xzf "${tarball}" -C "${raw_unpack}"
    if [[ -d "${raw_unpack}/models/silero-vad" ]]; then
        mv "${raw_unpack}/models" "${stage_dir}"
        rm -rf "${raw_unpack}"
    else
        mv "${raw_unpack}" "${stage_dir}"
    fi
    verify_models_dir_sha256 "${stage_dir}"
}

download_upstream_models_fallback() {
    local stage_dir="$1"
    local dl_tmp="${stage_dir}.dl"
    rm -rf "${stage_dir}" "${dl_tmp}"
    mkdir -p "${dl_tmp}" "${stage_dir}/silero-vad" "${stage_dir}/sense-voice-int8" "${stage_dir}/streaming-zipformer-small"

    printf 'Fetching quantized ncnn models from upstream sherpa-ncnn and HuggingFace mirrors...\n'
    curl -fL --retry 4 --retry-delay 2 --connect-timeout 20 \
        -o "${dl_tmp}/silero.tar.bz2" \
        "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/sherpa-ncnn-silero-vad.tar.bz2"
    tar -xjf "${dl_tmp}/silero.tar.bz2" --strip-components=1 -C "${stage_dir}/silero-vad"

    curl -fL --retry 4 --retry-delay 2 --connect-timeout 20 \
        -o "${dl_tmp}/sense-voice.tar.bz2" \
        "https://github.com/k2-fsa/sherpa-ncnn/releases/download/asr-models/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2"
    tar -xjf "${dl_tmp}/sense-voice.tar.bz2" --strip-components=1 --exclude='*/test_wavs*' -C "${stage_dir}/sense-voice-int8"
    rm -rf "${stage_dir}/sense-voice-int8/test_wavs"

    local zf_base="https://huggingface.co/csukuangfj/sherpa-ncnn-streaming-zipformer-small-bilingual-zh-en-2023-02-16/resolve/main"
    local zf_file
    for zf_file in \
        encoder_jit_trace-pnnx.ncnn.param \
        encoder_jit_trace-pnnx.ncnn.bin \
        decoder_jit_trace-pnnx.ncnn.param \
        decoder_jit_trace-pnnx.ncnn.bin \
        joiner_jit_trace-pnnx.ncnn.param \
        joiner_jit_trace-pnnx.ncnn.bin \
        tokens.txt; do
        curl -fL --retry 4 --retry-delay 2 --connect-timeout 20 \
            -o "${stage_dir}/streaming-zipformer-small/${zf_file}" \
            "${zf_base}/${zf_file}"
    done

    rm -rf "${dl_tmp}"
    verify_models_dir_sha256 "${stage_dir}"
}

install_models_zero_config() {
    if models_dir_complete "${MODELS_DST}"; then
        return 0
    fi

    mkdir -p "$(dirname "${MODELS_DST}")"

    if [[ "${IN_SOURCE_REPO}" -eq 1 ]] && models_dir_complete "${REPO_ROOT}/models"; then
        rm -rf "${MODELS_DST}"
        ln -s "${REPO_ROOT}/models" "${MODELS_DST}"
        return 0
    fi

    local stage_dir="${MODELS_DST}.tmp.$$"
    trap 'rm -rf "${stage_dir}" "${stage_dir}.raw" "${stage_dir}.dl" "${stage_dir}.tar.gz"' RETURN

    if models_dir_complete "${SCRIPT_DIR}/models"; then
        rm -rf "${stage_dir}"
        cp -R "${SCRIPT_DIR}/models" "${stage_dir}"
        verify_models_dir_sha256 "${stage_dir}"
    elif [[ -f "${SCRIPT_DIR}/${MODELS_BUNDLE_NAME}" ]]; then
        unpack_release_models_tarball "${SCRIPT_DIR}/${MODELS_BUNDLE_NAME}" "${stage_dir}"
    elif [[ -f "${SCRIPT_DIR}/../${MODELS_BUNDLE_NAME}" ]]; then
        unpack_release_models_tarball "${SCRIPT_DIR}/../${MODELS_BUNDLE_NAME}" "${stage_dir}"
    else
        local dl_tar="${stage_dir}.tar.gz"
        local expected_sha
        expected_sha="$(release_models_sha256)"
        printf 'Downloading VoxFlow %s quantized ncnn model bundle to %s...\n' "${VERSION}" "${MODELS_DST}"
        if curl -fL --retry 3 --retry-delay 2 --connect-timeout 20 -o "${dl_tar}" "${MODELS_RELEASE_URL}" \
            && unpack_release_models_tarball "${dl_tar}" "${stage_dir}" "${expected_sha}"; then
            rm -f "${dl_tar}"
        else
            rm -f "${dl_tar}"
            download_upstream_models_fallback "${stage_dir}"
        fi
    fi

    rm -rf "${MODELS_DST}"
    mv "${stage_dir}" "${MODELS_DST}"
}

if [[ "${SKIP_MODELS}" -eq 0 ]]; then
    install_models_zero_config
fi

install_autostart_desktop_entry() {
    local autostart_dst="$1"
    local tmp_desktop
    tmp_desktop="$(mktemp)"
    cat > "${tmp_desktop}" <<EOF
[Desktop Entry]
Type=Application
Name=VoxFlow Voice Input
Comment=Local zero-configuration voice input daemon
Exec=${PREFIX}/bin/voxflow-linux-daemon --daemon
Icon=audio-input-microphone
Terminal=false
Categories=Utility;Accessibility;
StartupNotify=false
X-GNOME-Autostart-enabled=true
EOF
    install_atomic "${tmp_desktop}" "${autostart_dst}" 0644
    rm -f "${tmp_desktop}"
}

daemon_socket_is_live() {
    "${PREFIX}/bin/voxflow-linux-daemon" --status --json 2>/dev/null \
        | grep -q '"daemon_running":[[:space:]]*true'
}

register_gnome_wayland_shortcut() {
    local desk_low="${XDG_CURRENT_DESKTOP:-}"
    desk_low="${desk_low,,}"
    if [[ "${desk_low}" != *gnome* ]] || ! command -v gsettings >/dev/null 2>&1; then
        return 0
    fi
    if ! command -v python3 >/dev/null 2>&1; then
        return 0
    fi

    VOXFLOW_GNOME_CMD="${PREFIX}/bin/voxflow-linux-daemon --toggle" python3 - <<'PY' >/dev/null 2>&1 || true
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
    subprocess.run(["gsettings", "set", schema, key, val], check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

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
    if b.strip(" '\"") .upper() == "F5":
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

if [[ "${MODE}" == "user" ]]; then
    install_autostart_desktop_entry "${XDG_CONFIG_HOME:-${HOME}/.config}/autostart/voxflow.desktop"

    UNIT_DST="${XDG_CONFIG_HOME:-${HOME}/.config}/systemd/user/voxflow.service"
    TMP_UNIT="$(mktemp)"
    sed "s|%h/.local/share/voxflow/models|${MODELS_DST}|g; s|%h/.local|${PREFIX}|g" \
        "${SYSTEMD_SERVICE_IN}" > "${TMP_UNIT}"
    install_atomic "${TMP_UNIT}" "${UNIT_DST}" 0644
    rm -f "${TMP_UNIT}"

    if [[ "${SKIP_SYSTEMD}" -eq 0 ]]; then
        dbus-update-activation-environment --systemd \
            DISPLAY WAYLAND_DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP \
            DBUS_SESSION_BUS_ADDRESS PULSE_SERVER PIPEWIRE_RUNTIME_DIR 2>/dev/null \
            || systemctl --user import-environment \
                DISPLAY WAYLAND_DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP \
                DBUS_SESSION_BUS_ADDRESS PULSE_SERVER PIPEWIRE_RUNTIME_DIR 2>/dev/null \
            || true

        if command -v systemctl >/dev/null 2>&1; then
            systemctl --user daemon-reload >/dev/null 2>&1 || true
            systemctl --user enable --now voxflow.service >/dev/null 2>&1 || true
            systemctl --user restart voxflow.service >/dev/null 2>&1 || true
        fi

        if [[ -n "${DISPLAY:-}" || -n "${WAYLAND_DISPLAY:-}" ]]; then
            for _ in 1 2 3 4 5 6 7 8; do
                if daemon_socket_is_live; then
                    break
                fi
                sleep 0.25
            done
            if ! daemon_socket_is_live; then
                VOXFLOW_MODELS_DIR="${MODELS_DST}" \
                    nohup "${PREFIX}/bin/voxflow-linux-daemon" --daemon >/dev/null 2>&1 &
            fi
        fi
    fi

    register_gnome_wayland_shortcut
elif [[ "${MODE}" == "system" ]]; then
    install_autostart_desktop_entry "/etc/xdg/autostart/voxflow.desktop"
fi

if command -v fcitx5-remote >/dev/null 2>&1; then
    (fcitx5-remote -r || true) >/dev/null 2>&1
fi
if command -v ibus >/dev/null 2>&1; then
    ibus write-cache >/dev/null 2>&1 || true
    ibus restart >/dev/null 2>&1 || true
fi

printf 'VoxFlow %s Linux suite installed into %s (models: %s)\n' "${VERSION}" "${PREFIX}" "${MODELS_DST}"
