#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
UNAME_S="$(uname -s)"

DARWIN_LDFLAGS=()
EXTRA_LINK_LIBS=(-lm)
if [[ "${UNAME_S}" == "Darwin" ]]; then
    BUILD_OUT="${VOXFLOW_IOS_BUILD_DIR:-${SCRIPT_DIR}/build}"
    DARWIN_LDFLAGS=(-framework CoreFoundation)
    EXTRA_LINK_LIBS=(-lc++ -lm)
else
    BUILD_OUT="${VOXFLOW_IOS_BUILD_DIR:-/tmp/voxflow-ios-build}"
    EXTRA_LINK_LIBS=(-lstdc++ -lgomp -ldl -lm)
fi
mkdir -p "${BUILD_OUT}"

if [[ "${UNAME_S}" == "Darwin" ]]; then
    export MACOSX_DEPLOYMENT_TARGET="15.0"
    mkdir -p "${BUILD_OUT}/rust-ffi"
    IPHONEOS_DEPLOYMENT_TARGET="18.0" RUSTFLAGS="-D warnings" cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" -p voxflow-ffi --release --target aarch64-apple-ios
    cp "${REPO_ROOT}/target/aarch64-apple-ios/release/libvoxflow_ffi.a" "${BUILD_OUT}/rust-ffi/libvoxflow_ffi.a.tmp"
    mv "${BUILD_OUT}/rust-ffi/libvoxflow_ffi.a.tmp" "${BUILD_OUT}/rust-ffi/libvoxflow_ffi.a"

    if command -v xcodegen >/dev/null 2>&1; then
        (cd "${SCRIPT_DIR}" && xcodegen generate)
    fi
fi

gcc -std=c11 -O3 -Wall -Wextra -Werror -pthread \
    "${SCRIPT_DIR}/Tests/verify_ios_shm_ipc.c" \
    "${SCRIPT_DIR}/Sources/VoxFlowSharedIPC/voxflow_ios_shm.c" \
    ${DARWIN_LDFLAGS[@]+"${DARWIN_LDFLAGS[@]}"} \
    -lm -o "${BUILD_OUT}/verify_ios_shm_ipc"

"${BUILD_OUT}/verify_ios_shm_ipc"

FFI_STATIC_LIB=""
for candidate in \
    "${CARGO_TARGET_DIR:-${REPO_ROOT}/target}/release/libvoxflow_ffi.a" \
    "${REPO_ROOT}/target/release/libvoxflow_ffi.a"; do
    if [[ -f "${candidate}" ]]; then
        FFI_STATIC_LIB="${candidate}"
        break
    fi
done

if [[ -n "${FFI_STATIC_LIB}" ]]; then
    gcc -std=c11 -O3 -Wall -Wextra -Werror -pthread -DVOXFLOW_LINK_FFI \
        "${SCRIPT_DIR}/Tests/verify_ios_shm_ipc.c" \
        "${SCRIPT_DIR}/Sources/VoxFlowSharedIPC/voxflow_ios_shm.c" \
        "${FFI_STATIC_LIB}" \
        ${DARWIN_LDFLAGS[@]+"${DARWIN_LDFLAGS[@]}"} \
        "${EXTRA_LINK_LIBS[@]}" -o "${BUILD_OUT}/verify_ios_shm_ipc_ffi"
    "${BUILD_OUT}/verify_ios_shm_ipc_ffi"
fi

if command -v clang >/dev/null 2>&1; then
    clang -std=c11 -O3 -Wall -Wextra -Werror -fmodules \
        -fmodule-map-file="${REPO_ROOT}/include/module.modulemap" \
        -fmodule-map-file="${SCRIPT_DIR}/Sources/VoxFlowSharedIPC/include/module.modulemap" \
        -pthread \
        "${SCRIPT_DIR}/Tests/verify_ios_shm_ipc.c" \
        "${SCRIPT_DIR}/Sources/VoxFlowSharedIPC/voxflow_ios_shm.c" \
        ${DARWIN_LDFLAGS[@]+"${DARWIN_LDFLAGS[@]}"} \
        -lm -o "${BUILD_OUT}/verify_ios_shm_ipc_clang"
    "${BUILD_OUT}/verify_ios_shm_ipc_clang"
fi

python3 "${SCRIPT_DIR}/Tests/audit_ios_quality.py"
