//! Low-level C99 FFI bindings to `cpp/voxflow_ncnn_bridge` (`Tencent/ncnn` + `sherpa-ncnn`).

use voxflow_types::VoxError;

/// Status code returned across the C99 `voxflow_ncnn_bridge` boundary (`0` = OK).
pub const VF_NCNN_STATUS_OK: i32 = 0;

/// Converts a `VoxError` into its negative C99 status code.
pub const fn error_to_status(err: &VoxError) -> i32 {
    err.to_ffi_code()
}
