//! Android enrollment session routes.
//!
//! Part 05 rebuilds these on the bound device key. Until then they refuse, so
//! the module compiles against the current android-dm protocol.

use super::*;

pub(super) async fn enroll_start(_state: &ApiState, _body: &[u8]) -> ApiResult {
    Err(problem(
        StatusCode::NOT_IMPLEMENTED,
        "android-enrollment-pending",
        "Android enrollment is being rebuilt on the bound device key",
    ))
}

pub(super) async fn enroll_complete(_state: &ApiState, _raw_id: &str, _body: &[u8]) -> ApiResult {
    Err(problem(
        StatusCode::NOT_IMPLEMENTED,
        "android-enrollment-pending",
        "Android enrollment is being rebuilt on the bound device key",
    ))
}
