//! Android device management routes served on the main HTTP port.
//!
//! Device routes authenticate with an application-layer encrypted envelope
//! signed by the device's P-256 key. No mTLS listener is used.

use mttx_authz::Authority;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use android_dm_declarations::{Declaration, Manifest, StatusReport, diff_manifest};
use android_dm_protocol::{
    EncryptedRequest, MDM_PREFIX, ROUTE_ENROLL_SESSIONS, ROUTE_EVENTS, ROUTE_SYNC,
    ROUTE_UNENROLL_REPORT, ROUTE_UNENROLL_REQUEST, SSE_HEARTBEAT, SyncRequest, SyncResponse,
    UnenrollNotice, UnenrollResponse, WELL_KNOWN_ENROLLMENT, WakeEvent, envelope, pem_b64,
};
use bytes::Bytes;
use http::{Response, StatusCode};
use mttx_depot::{DeviceState, DeviceSyncUpdate};
use ruse::Body;
use serde::Serialize;

use crate::http::origin::client_origin;
use crate::http_util::json_response;
use crate::http_util::problem_body;
use crate::state::ApiState;

pub type RespBody = Body;

mod device;
mod enrollment;

use device::*;
use enrollment::*;

pub(super) fn ok<T: Serialize>(value: &T) -> Response<RespBody> {
    json_response(StatusCode::OK, value)
}

pub(super) fn problem(
    status: StatusCode,
    code: &str,
    detail: impl Into<String>,
) -> Response<RespBody> {
    let body = problem_body(status, code, &detail.into());
    json_response(status, &body)
}

pub(super) type ApiResult = Result<Response<RespBody>, Response<RespBody>>;

pub(super) fn bad_request(code: &str, detail: impl Into<String>) -> Response<RespBody> {
    problem(StatusCode::BAD_REQUEST, code, detail)
}

pub(super) fn unauthorized(code: &str, detail: impl Into<String>) -> Response<RespBody> {
    problem(StatusCode::UNAUTHORIZED, code, detail)
}

pub(super) fn forbidden(code: &str, detail: impl Into<String>) -> Response<RespBody> {
    problem(StatusCode::FORBIDDEN, code, detail)
}

pub(super) fn not_found() -> Response<RespBody> {
    problem(StatusCode::NOT_FOUND, "not-found", "route not found")
}

pub(super) fn internal_error(error: impl std::fmt::Display) -> Response<RespBody> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

pub(super) fn decode_json<T: serde::de::DeserializeOwned>(
    body: &[u8],
) -> Result<T, Response<RespBody>> {
    serde_json::from_slice(body).map_err(|error| bad_request("invalid-request", error.to_string()))
}

pub async fn handle_request(
    state: &ApiState,
    method: &http::Method,
    uri: &http::Uri,
    headers: &http::HeaderMap,
    peer: Option<IpAddr>,
    body: Bytes,
    authority: Authority,
) -> Response<RespBody> {
    let method = method.as_str();
    let path = uri.path();
    if method == "GET" && path == WELL_KNOWN_ENROLLMENT {
        return match discovery(state, uri.query().unwrap_or("")).await {
            Ok(response) | Err(response) => response,
        };
    }
    let Some(route) = path.strip_prefix(MDM_PREFIX) else {
        return not_found();
    };
    let origin = client_origin(peer, headers, &state.server.origin);
    let session_complete = route
        .strip_prefix(ROUTE_ENROLL_SESSIONS)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.strip_suffix("/complete"));
    if let (Some(id), "POST") = (session_complete, method) {
        return match enroll_complete(state, id, &body, origin, authority.clone()).await {
            Ok(response) | Err(response) => response,
        };
    }
    match (method, route) {
        ("POST", ROUTE_ENROLL_SESSIONS) => match enroll_start(state, &body).await {
            Ok(response) | Err(response) => response,
        },
        ("POST", ROUTE_SYNC) => {
            sync_device(state, method, path, &body, origin, authority.clone()).await
        }
        ("POST", ROUTE_UNENROLL_REQUEST) => {
            unenroll_notice(
                state,
                method,
                path,
                &body,
                "unenroll_request",
                origin,
                authority.clone(),
            )
            .await
        }
        ("POST", ROUTE_UNENROLL_REPORT) => {
            unenroll_notice(
                state,
                method,
                path,
                &body,
                "unenroll_report",
                origin,
                authority.clone(),
            )
            .await
        }
        ("GET", ROUTE_EVENTS) => {
            events(state, method, path, headers, origin, authority.clone()).await
        }
        _ => not_found(),
    }
}
