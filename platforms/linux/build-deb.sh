#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
VERSION="${VOXFLOW_VERSION:-v$(sed -n 's/^version = "\(.*\)"/\1/p' "${REPO_ROOT}/Cargo.toml" | head -n 1)}"
OUT_DIR="${VOXFLOW_LINUX_DIST_DIR:-/tmp/vf-ci-dist}"
DAEMON_BIN="${REPO_ROOT}/target/release/voxflow-linux-daemon"
FCITX5_SO="${SCRIPT_DIR}/fcitx5-voxflow/build/libvoxflow-fcitx5.so"
IBUS_BIN="${SCRIPT_DIR}/ibus-voxflow/build/ibus-engine-voxflow"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            VERSION="$2"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="$2"
            shift 2
            ;;
        --daemon-bin)
            DAEMON_BIN="$2"
            shift 2
            ;;
        --fcitx5-so)
            FCITX5_SO="$2"
            shift 2
            ;;
        --ibus-bin)
            IBUS_BIN="$2"
            shift 2
            ;;
        *)
            printf 'build-deb.sh: unknown option %s\n' "$1" >&2
            exit 2
            ;;
    esac
done

CLEAN_VERSION="${VERSION#v}"
DEB_NAME="voxflow_${CLEAN_VERSION}_amd64.deb"
mkdir -p "${OUT_DIR}"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vf-deb.XXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

PKG_ROOT="${WORK_DIR}/voxflow_${CLEAN_VERSION}_amd64"
mkdir -p \
    "${PKG_ROOT}/DEBIAN" \
    "${PKG_ROOT}/etc/xdg/autostart" \
    "${PKG_ROOT}/usr/bin" \
    "${PKG_ROOT}/usr/libexec" \
    "${PKG_ROOT}/usr/lib/x86_64-linux-gnu/fcitx5" \
    "${PKG_ROOT}/usr/share/fcitx5/addon" \
    "${PKG_ROOT}/usr/share/fcitx5/inputmethod" \
    "${PKG_ROOT}/usr/share/ibus/component" \
    "${PKG_ROOT}/usr/lib/systemd/user" \
    "${PKG_ROOT}/usr/share/voxflow" \
    "${PKG_ROOT}/usr/share/doc/voxflow"

cp -f "${DAEMON_BIN}" "${PKG_ROOT}/usr/bin/voxflow-linux-daemon"
strip --strip-unneeded "${PKG_ROOT}/usr/bin/voxflow-linux-daemon"
chmod 0755 "${PKG_ROOT}/usr/bin/voxflow-linux-daemon"
ln -sf voxflow-linux-daemon "${PKG_ROOT}/usr/bin/voxflow"

cp -f "${FCITX5_SO}" "${PKG_ROOT}/usr/lib/x86_64-linux-gnu/fcitx5/libvoxflow-fcitx5.so"
strip --strip-unneeded "${PKG_ROOT}/usr/lib/x86_64-linux-gnu/fcitx5/libvoxflow-fcitx5.so"
chmod 0755 "${PKG_ROOT}/usr/lib/x86_64-linux-gnu/fcitx5/libvoxflow-fcitx5.so"

cp -f "${SCRIPT_DIR}/fcitx5-voxflow/voxflow-addon.conf" "${PKG_ROOT}/usr/share/fcitx5/addon/voxflow.conf"
cp -f "${SCRIPT_DIR}/fcitx5-voxflow/voxflow.conf" "${PKG_ROOT}/usr/share/fcitx5/inputmethod/voxflow.conf"
chmod 0644 "${PKG_ROOT}/usr/share/fcitx5/addon/voxflow.conf" "${PKG_ROOT}/usr/share/fcitx5/inputmethod/voxflow.conf"

cp -f "${IBUS_BIN}" "${PKG_ROOT}/usr/libexec/ibus-engine-voxflow"
strip --strip-unneeded "${PKG_ROOT}/usr/libexec/ibus-engine-voxflow"
chmod 0755 "${PKG_ROOT}/usr/libexec/ibus-engine-voxflow"

sed "s|@IBUS_LIBEXECDIR@|/usr/libexec|g; s|@PROJECT_VERSION@|${CLEAN_VERSION}|g" \
    "${SCRIPT_DIR}/ibus-voxflow/voxflow.xml.in" > "${PKG_ROOT}/usr/share/ibus/component/voxflow.xml"
chmod 0644 "${PKG_ROOT}/usr/share/ibus/component/voxflow.xml"

cat > "${PKG_ROOT}/etc/xdg/autostart/voxflow.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=VoxFlow Voice Input
Comment=Local zero-configuration voice input daemon
Exec=/usr/bin/voxflow-linux-daemon --daemon
Icon=audio-input-microphone
Terminal=false
Categories=Utility;Accessibility;
StartupNotify=false
X-GNOME-Autostart-enabled=true
EOF
chmod 0644 "${PKG_ROOT}/etc/xdg/autostart/voxflow.desktop"

cat > "${PKG_ROOT}/DEBIAN/conffiles" <<'EOF'
/etc/xdg/autostart/voxflow.desktop
EOF
chmod 0644 "${PKG_ROOT}/DEBIAN/conffiles"

cat > "${PKG_ROOT}/usr/lib/systemd/user/voxflow.service" <<'EOF'
[Unit]
Description=VoxFlow Zero-Config Local Voice Input Method Daemon
Documentation=https://github.com/focus000/VoxFlow
After=graphical-session.target pipewire.service pulseaudio.service
PartOf=graphical-session.target

[Service]
Type=simple
ExecStart=/usr/bin/voxflow-linux-daemon --daemon
Restart=on-failure
RestartSec=1s
Environment=GOMP_SPINCOUNT=300000
NoNewPrivileges=yes
PrivateTmp=no

[Install]
WantedBy=graphical-session.target default.target
EOF
chmod 0644 "${PKG_ROOT}/usr/lib/systemd/user/voxflow.service"

cp -f "${SCRIPT_DIR}/install-linux.sh" "${PKG_ROOT}/usr/share/voxflow/install-linux.sh"
chmod 0755 "${PKG_ROOT}/usr/share/voxflow/install-linux.sh"

cat > "${PKG_ROOT}/usr/share/doc/voxflow/copyright" <<EOF
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: voxflow
Source: https://github.com/focus000/VoxFlow

Files: *
Copyright: 2026 VoxFlow Contributors
License: MIT or Apache-2.0
EOF
chmod 0644 "${PKG_ROOT}/usr/share/doc/voxflow/copyright"

INSTALLED_KB="$(du -sk "${PKG_ROOT}/usr" "${PKG_ROOT}/etc" | awk '{sum += $1} END {print sum}')"

cat > "${PKG_ROOT}/DEBIAN/control" <<EOF
Package: voxflow
Version: ${CLEAN_VERSION}
Section: utils
Priority: optional
Architecture: amd64
Maintainer: VoxFlow Contributors <noreply@github.com>
Installed-Size: ${INSTALLED_KB}
Depends: libc6 (>= 2.38), libstdc++6 (>= 13), libgomp1, libasound2t64 | libasound2, libgtk-3-0t64 | libgtk-3-0, libx11-6, libxtst6, libxfixes3, libxext6
Recommends: fcitx5 | ibus, libvulkan1, libgtk-layer-shell0, libasound2-plugins, xclip, wl-clipboard
Homepage: https://github.com/focus000/VoxFlow
Description: Local zero-configuration voice input method for Fcitx5 and IBus
 VoxFlow streams inline speech preedit and commits context-formatted text
 locally using Tencent ncnn (Vulkan 1.3 and AVX-512/AVX2 SIMD) with zero
 cloud calls.
EOF
chmod 0644 "${PKG_ROOT}/DEBIAN/control"

cat > "${PKG_ROOT}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e

if [ "$1" = "configure" ]; then
    if command -v ibus >/dev/null 2>&1; then
        ibus write-cache >/dev/null 2>&1 || true
    fi
fi

exit 0
EOF
chmod 0755 "${PKG_ROOT}/DEBIAN/postinst"

dpkg-deb --root-owner-group -Zxz --build "${PKG_ROOT}" "${OUT_DIR}/${DEB_NAME}"
printf 'Built Debian package: %s\n' "${OUT_DIR}/${DEB_NAME}"
