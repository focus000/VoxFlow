#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_ROOT="${CARGO_TARGET_DIR:-${ROOT_DIR}/target}"
TSF_SRC_DIR="${ROOT_DIR}/platforms/windows/voxflow-tsf-ime"
TSF_BUILD_DIR="${TARGET_ROOT}/tsf-cmake-build"
WIN_APP_MANIFEST="${ROOT_DIR}/platforms/windows/voxflow-win-app/Cargo.toml"
STATIC_LINKER="${ROOT_DIR}/platforms/windows/voxflow-win-app/toolchain/x86_64-w64-mingw32-static-gcc"
INSTALLER_PS1="${ROOT_DIR}/platforms/windows/installer/install-windows.ps1"
DIST_DIR="${ROOT_DIR}/platforms/windows/dist"

chmod +x "${STATIC_LINKER}"
mkdir -p "${TARGET_ROOT}" "${DIST_DIR}"

CMAKE_GEN_ARGS=()
if command -v ninja >/dev/null 2>&1; then
  CMAKE_GEN_ARGS=(-G Ninja)
fi

echo "[1/4] Cross-compiling crash-isolated Windows TSF COM IME DLL (voxflow_tsf.dll)..."
cmake -S "${TSF_SRC_DIR}" \
      -B "${TSF_BUILD_DIR}" \
      "${CMAKE_GEN_ARGS[@]}" \
      -DCMAKE_SYSTEM_NAME=Windows \
      -DCMAKE_SYSTEM_PROCESSOR=x86_64 \
      -DCMAKE_CXX_COMPILER=x86_64-w64-mingw32-g++-posix \
      -DCMAKE_RC_COMPILER=x86_64-w64-mingw32-windres \
      -DCMAKE_BUILD_TYPE=MinSizeRel
cmake --build "${TSF_BUILD_DIR}" -j"$(nproc)"

echo "[2/4] Cross-compiling Windows Win32 + ncnn (NCNN_SIMPLEVK=ON + SIMD) daemon (voxflow-windows.exe)..."
CARGO_TARGET_DIR="${TARGET_ROOT}" \
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="${STATIC_LINKER}" \
RUSTFLAGS="-D warnings" \
cargo build \
  --manifest-path "${WIN_APP_MANIFEST}" \
  --target x86_64-pc-windows-gnu \
  --release

BUILT_DLL="${TSF_BUILD_DIR}/voxflow_tsf.dll"
BUILT_EXE="${TARGET_ROOT}/x86_64-pc-windows-gnu/release/voxflow-windows.exe"

echo "[3/4] Atomically staging stripped PE32+ artifacts into ${DIST_DIR}..."
TMP_DLL="${DIST_DIR}/.voxflow_tsf.dll.tmp.$$"
TMP_EXE="${DIST_DIR}/.voxflow-windows.exe.tmp.$$"
TMP_PS1="${DIST_DIR}/.install-windows.ps1.tmp.$$"

cp -p "${BUILT_DLL}" "${TMP_DLL}"
x86_64-w64-mingw32-strip -p --strip-unneeded "${TMP_DLL}"
mv -f "${TMP_DLL}" "${DIST_DIR}/voxflow_tsf.dll"

cp -p "${BUILT_EXE}" "${TMP_EXE}"
x86_64-w64-mingw32-strip -p --strip-unneeded "${TMP_EXE}"
mv -f "${TMP_EXE}" "${DIST_DIR}/voxflow-windows.exe"

cp "${INSTALLER_PS1}" "${TMP_PS1}"
mv -f "${TMP_PS1}" "${DIST_DIR}/install-windows.ps1"

echo "[4/4] Auditing PE32+ headers, sizes, COM exports, embedded ncnn/SimpleVK, and DLL dependencies..."
STAGED_DLL="${DIST_DIR}/voxflow_tsf.dll"
STAGED_EXE="${DIST_DIR}/voxflow-windows.exe"

DLL_FILE_INFO="$(file -b "${STAGED_DLL}")"
EXE_FILE_INFO="$(file -b "${STAGED_EXE}")"
echo "  voxflow_tsf.dll     -> ${DLL_FILE_INFO}"
echo "  voxflow-windows.exe -> ${EXE_FILE_INFO}"

[[ "${DLL_FILE_INFO}" == *"PE32+ executable (DLL)"*"x86-64"* ]] || {
  echo "FAIL: voxflow_tsf.dll is not an x86-64 PE32+ DLL" >&2
  exit 1
}
[[ "${EXE_FILE_INFO}" == *"PE32+ executable"*"x86-64"* ]] || {
  echo "FAIL: voxflow-windows.exe is not an x86-64 PE32+ executable" >&2
  exit 1
}

DLL_BYTES="$(stat -c '%s' "${STAGED_DLL}")"
EXE_BYTES="$(stat -c '%s' "${STAGED_EXE}")"
echo "  voxflow_tsf.dll size     = ${DLL_BYTES} bytes (limit: 409600 bytes)"
echo "  voxflow-windows.exe size = ${EXE_BYTES} bytes"

if (( DLL_BYTES >= 409600 )); then
  echo "FAIL: voxflow_tsf.dll (${DLL_BYTES} bytes) exceeds 400 KiB crash-isolation ceiling" >&2
  exit 1
fi

DLL_OBJDUMP="$(x86_64-w64-mingw32-objdump -p "${STAGED_DLL}")"
for sym in DllGetClassObject DllCanUnloadNow DllRegisterServer DllUnregisterServer; do
  if ! grep -qE "\[[[:space:]]*[0-9]+\][[:space:]]+${sym}([[:space:]]|$)" <<<"${DLL_OBJDUMP}"; then
    echo "FAIL: voxflow_tsf.dll missing mandatory COM export ${sym}" >&2
    exit 1
  fi
done

audit_system_only_dlls() {
  local bin_path="$1"
  local dump
  dump="$(x86_64-w64-mingw32-objdump -p "${bin_path}" | awk '/DLL Name:/ {print $3}')"
  echo "  $(basename "${bin_path}") imports:"
  while IFS= read -r dll; do
    [[ -z "${dll}" ]] && continue
    echo "    - ${dll}"
    local lower="${dll,,}"
    case "${lower}" in
      advapi32.dll|bcrypt.dll|bcryptprimitives.dll|dwmapi.dll|gdi32.dll|imm32.dll|kernel32.dll|msvcrt.dll|ntdll.dll|ole32.dll|oleaut32.dll|secur32.dll|shell32.dll|shlwapi.dll|synchronization.dll|user32.dll|userenv.dll|winmm.dll|ws2_32.dll|api-ms-win-*.dll)
        ;;
      *)
        echo "FAIL: $(basename "${bin_path}") links non-system external DLL: ${dll}" >&2
        exit 1
        ;;
    esac
  done <<<"${dump}"
}

audit_system_only_dlls "${STAGED_DLL}"
audit_system_only_dlls "${STAGED_EXE}"

python3 "${ROOT_DIR}/scripts/audit-pe-relocs.py" "${STAGED_DLL}" "${STAGED_EXE}"

if (( "$(strings -a "${STAGED_DLL}" | grep -ci "vulkan-1.dll" || true)" > 0 )); then
  echo "FAIL: voxflow_tsf.dll must never embed Vulkan drivers or neural runtime" >&2
  exit 1
fi

if (( "$(strings -a "${STAGED_EXE}" | grep -ci "vulkan-1.dll" || true)" == 0 )); then
  echo "FAIL: voxflow-windows.exe missing embedded ncnn SimpleVK dynamic vulkan-1.dll loader" >&2
  exit 1
fi

echo "SUCCESS: Windows PE32+ artifacts verified in ${DIST_DIR}"
