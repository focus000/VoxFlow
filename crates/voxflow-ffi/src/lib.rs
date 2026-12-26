//! Exported C99 FFI surface (`libvoxflow_ffi`) for native Linux, Windows, macOS, and iOS shells.

use voxflow_core::VoxSessionState;
use voxflow_types::VoxError;

/// Returns the VoxFlow C99 ABI major version (`1`).
#[no_mangle]
pub extern "C" fn vf_ffi_abi_version() -> u32 {
    let _idle = VoxSessionState::Idle;
    1
}

/// Maps a [`VoxError`] to its negative C99 FFI status code.
pub const fn ffi_error_code(err: &VoxError) -> i32 {
    err.to_ffi_code()
}
