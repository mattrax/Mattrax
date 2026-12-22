//! Android device management routes served on the main HTTP port.
//!
//! Device routes authenticate with an application-layer encrypted envelope
//! signed by the device's P-256 key. No mTLS listener is used.

use std::sync::Arc;
use std::time::Duration;

use android_dm_declarations::{Declaration, Manifest, ManifestSync, StatusReport, diff_manifest};
use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    DeviceId, EncryptedRequest, EnrollmentCompleteRequest, EnrollmentCompleteResponse,
    EnrollmentSessionId, EnrollmentStartRequest, EnrollmentStartResponse, MDM_PREFIX,
    ManifestChange, SSE_HEARTBEAT, SyncRequest, SyncResponse, UnenrollReportRequest,
    UnenrollResponse, UserUnenrollRequest, WELL_KNOWN_ENROLLMENT, WakeEvent, envelope, pem_b64,
};
use bytes::Bytes;
use http::{Response, StatusCode};
use mttx_depot::{
    DeviceRecord, DeviceState, DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion,
    NewEnrollmentSession,
};
use ruse::Body;
use serde::Serialize;

use crate::crypto;
use crate::enrollment::{enrollment_code, verify_browser_code};
use crate::state::ApiState;

pub type RespBody = Body;

mod device;
mod enrollment;

use device::*;
use enrollment::*;

pub(super) fn full_body(bytes: impl Into<Bytes>) -> RespBody {
    Body::from(bytes.into())
}

pub(super) fn json_response<T: Serialize>(status: StatusCode, value: &T) -> Response<RespBody> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(full_body(body))
        .unwrap_or_else(|_| Response::new(full_body(Vec::new())))
}

pub(super) fn ok<T: Serialize>(value: &T) -> Response<RespBody> {
    json_response(StatusCode::OK, value)
}

pub(super) fn created<T: Serialize>(value: &T) -> Response<RespBody> {
    json_response(StatusCode::CREATED, value)
}

pub(super) fn problem(
    status: StatusCode,
    code: &str,
    detail: impl Into<String>,
) -> Response<RespBody> {
    let body = serde_json::json!({
        "type": format!("about:blank#{code}"),
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "code": code,
        "detail": detail.into(),
    });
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

pub(super) fn query_value(uri: &http::Uri, name: &str) -> Option<String> {
    let query = uri.query()?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(key).as_deref() == Ok(name) {
            return percent_decode(value).ok();
        }
    }
    None
}

pub(super) fn percent_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err("bad percent encoding".to_owned());
                }
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3])
                    .map_err(|_| "bad percent encoding".to_owned())?;
                out.push(
                    u8::from_str_radix(hex, 16).map_err(|_| "bad percent encoding".to_owned())?,
                );
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "not UTF-8".to_owned())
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
    body: Bytes,
) -> Response<RespBody> {
    let path = uri.path();
    match (method.as_str(), path) {
        ("GET", WELL_KNOWN_ENROLLMENT) => {
            let Some(domain) = query_value(uri, "domain") else {
                return bad_request("missing-domain", "the domain query parameter is required");
            };
            match local_discovery_document(state, &domain).await {
                Ok(document) => ok(&document),
                Err(response) => response,
            }
        }
        ("POST", path) if path == format!("{MDM_PREFIX}/enroll/sessions") => {
            match enroll_start(state, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        ("POST", path)
            if path.starts_with(&format!("{MDM_PREFIX}/enroll/sessions/"))
                && path.ends_with("/complete") =>
        {
            let id = &path
                [format!("{MDM_PREFIX}/enroll/sessions/").len()..path.len() - "/complete".len()];
            match enroll_complete(state, id, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        ("POST", path) if path == format!("{MDM_PREFIX}/sync") => {
            sync_device(state, method.as_str(), path, &body).await
        }
        ("POST", path) if path == format!("{MDM_PREFIX}/unenroll/request") => {
            user_unenroll_request(state, method.as_str(), path, &body).await
        }
        ("POST", path) if path == format!("{MDM_PREFIX}/unenroll/report") => {
            unenroll_report(state, method.as_str(), path, &body).await
        }
        ("GET", path) if path == format!("{MDM_PREFIX}/events") => {
            events(state, method.as_str(), path, headers).await
        }
        _ => not_found(),
    }
}
