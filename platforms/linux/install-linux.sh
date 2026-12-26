#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

MODE="user"
PREFIX="${HOME}/.local"
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
SKIP_BUILD=0
SKIP_SYSTEMD=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --user)
            MODE="user"
            PREFIX="${HOME}/.local"
            shift
            ;;
        --system)
            MODE="system"
            PREFIX="/usr"
            shift
            ;;
        --prefix)
            PREFIX="$2"
            shift 2
            ;;
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        --skip-systemd)
            SKIP_SYSTEMD=1
            shift
            ;;
        --help|-h)
            printf 'Usage: %s [--user | --system | --prefix <dir>] [--skip-build] [--skip-systemd]\n' "$0"
            exit 0
            ;;
        *)
            printf 'install-linux.sh: unknown option %s\n' "$1" >&2
            exit 2
            ;;
    esac
done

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

install_atomic "${DAEMON_BIN}" "${PREFIX}/bin/voxflow-linux-daemon" 0755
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
install_atomic "${SCRIPT_DIR}/fcitx5-voxflow/voxflow-addon.conf" "${PREFIX}/share/fcitx5/addon/voxflow.conf" 0644
install_atomic "${SCRIPT_DIR}/fcitx5-voxflow/voxflow.conf" "${PREFIX}/share/fcitx5/inputmethod/voxflow.conf" 0644

TMP_XML="$(mktemp)"
sed "s|@IBUS_LIBEXECDIR@|${PREFIX}/libexec|g; s|@PROJECT_VERSION@|0.1.0|g" \
    "${SCRIPT_DIR}/ibus-voxflow/voxflow.xml.in" > "${TMP_XML}"
install_atomic "${TMP_XML}" "${PREFIX}/share/ibus/component/voxflow.xml" 0644
rm -f "${TMP_XML}"

if [[ -d "${REPO_ROOT}/models" ]]; then
    mkdir -p "${PREFIX}/share/voxflow"
    if [[ ! -e "${PREFIX}/share/voxflow/models" ]]; then
        ln -s "${REPO_ROOT}/models" "${PREFIX}/share/voxflow/models"
    fi
fi

if [[ "${MODE}" == "user" ]]; then
    UNIT_DST="${XDG_CONFIG_HOME:-${HOME}/.config}/systemd/user/voxflow.service"
    TMP_UNIT="$(mktemp)"
    sed "s|%h/.local|${PREFIX}|g" "${SCRIPT_DIR}/systemd/voxflow.service" > "${TMP_UNIT}"
    install_atomic "${TMP_UNIT}" "${UNIT_DST}" 0644
    rm -f "${TMP_UNIT}"

    if [[ "${SKIP_SYSTEMD}" -eq 0 ]] && command -v systemctl >/dev/null 2>&1; then
        systemctl --user daemon-reload >/dev/null 2>&1 || true
        systemctl --user enable --now voxflow.service >/dev/null 2>&1 || true
    fi
fi

if command -v fcitx5-remote >/dev/null 2>&1; then
    fcitx5-remote -r >/dev/null 2>&1 || true
fi
if command -v ibus >/dev/null 2>&1; then
    ibus write-cache >/dev/null 2>&1 || true
    ibus restart >/dev/null 2>&1 || true
fi

printf 'VoxFlow Linux suite installed into %s\n' "${PREFIX}"
