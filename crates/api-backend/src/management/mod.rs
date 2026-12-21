//! The Android device management listener.
//!
//! One listener terminates mTLS itself and serves public discovery and
//! enrollment plus authenticated device routes. A second listener accepts an
//! expired client certificate only for the renewal exchange, leaving every
//! normal route unable to accidentally accept one.

use std::convert::Infallible;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use android_dm_declarations::{Declaration, Manifest, ManifestSync, StatusReport, diff_manifest};
use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    ConfirmCertificateRequest, ConfirmCertificateResponse, DeviceId, EnrollmentCompleteRequest,
    EnrollmentCompleteResponse, EnrollmentSessionId, EnrollmentStartRequest,
    EnrollmentStartResponse, MDM_PREFIX, ManifestChange, RenewCertificateRequest,
    RenewCertificateResponse, SSE_HEARTBEAT, SyncRequest, SyncResponse, UnenrollReportRequest,
    UnenrollResponse, UserUnenrollRequest, WELL_KNOWN_ENROLLMENT, WakeEvent, pem_b64,
};
use bytes::Bytes;
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use mttx_depot::{
    DeviceRecord, DeviceState, DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion,
    IssuedCertificateRecord, NewEnrollmentSession,
};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::crypto;
use crate::enrollment::{enrollment_code, verify_browser_code};
use crate::pki::{EXPIRED_GRACE_DAYS, certificate_identity};
use crate::state::ApiState;

pub type RespBody = UnsyncBoxBody<Bytes, std::io::Error>;

mod device;
mod enrollment;

use device::*;
use enrollment::*;

/// Which listener accepted a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenerKind {
    Normal,
    Renewal,
}

/// Shared TLS configuration handles reloaded atomically by the worker.
#[derive(Clone)]
pub struct ManagementTls {
    pub normal: Arc<RwLock<Arc<rustls::ServerConfig>>>,
    pub renewal: Arc<RwLock<Arc<rustls::ServerConfig>>>,
}

impl ManagementTls {
    pub fn new(normal: Arc<rustls::ServerConfig>, renewal: Arc<rustls::ServerConfig>) -> Self {
        Self {
            normal: Arc::new(RwLock::new(normal)),
            renewal: Arc::new(RwLock::new(renewal)),
        }
    }

    pub fn replace(&self, normal: Arc<rustls::ServerConfig>, renewal: Arc<rustls::ServerConfig>) {
        if let Ok(mut lock) = self.normal.write() {
            *lock = normal;
        }
        if let Ok(mut lock) = self.renewal.write() {
            *lock = renewal;
        }
    }
}

pub(super) fn full_body(bytes: impl Into<Bytes>) -> RespBody {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed_unsync()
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

/// Handle one HTTP request on a management listener.
pub async fn handle_request(
    state: &ApiState,
    kind: ListenerKind,
    peer_certs: Option<&[Vec<u8>]>,
    method: &http::Method,
    uri: &http::Uri,
    headers: &http::HeaderMap,
    body: Bytes,
) -> Response<RespBody> {
    let path = uri.path();
    match (kind, method.as_str(), path) {
        (ListenerKind::Normal, "GET", WELL_KNOWN_ENROLLMENT) => {
            let Some(domain) = query_value(uri, "domain") else {
                return bad_request("missing-domain", "the domain query parameter is required");
            };
            match local_discovery_document(state, &domain).await {
                Ok(document) => ok(&document),
                Err(response) => response,
            }
        }
        (ListenerKind::Normal, "POST", path) if path == format!("{MDM_PREFIX}/enroll/sessions") => {
            match enroll_start(state, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        (ListenerKind::Normal, "POST", path)
            if path.starts_with(&format!("{MDM_PREFIX}/enroll/sessions/"))
                && path.ends_with("/complete") =>
        {
            let id = &path
                [format!("{MDM_PREFIX}/enroll/sessions/").len()..path.len() - "/complete".len()];
            match enroll_complete(state, id, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        (ListenerKind::Renewal, "POST", path)
            if path == format!("{MDM_PREFIX}/certificates/renew") =>
        {
            match renew_certificate(state, peer_certs, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        (ListenerKind::Renewal, _, _) => not_found(),
        (ListenerKind::Normal, "POST", path) if path == format!("{MDM_PREFIX}/sync") => {
            match sync_device(state, peer_certs, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        (ListenerKind::Normal, "POST", path)
            if path == format!("{MDM_PREFIX}/certificates/confirm") =>
        {
            match confirm_certificate(state, peer_certs, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        (ListenerKind::Normal, "POST", path)
            if path == format!("{MDM_PREFIX}/unenroll/request") =>
        {
            match user_unenroll_request(state, peer_certs, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        (ListenerKind::Normal, "POST", path) if path == format!("{MDM_PREFIX}/unenroll/report") => {
            match unenroll_report(state, peer_certs, &body).await {
                Ok(response) | Err(response) => response,
            }
        }
        (ListenerKind::Normal, "GET", path) if path == format!("{MDM_PREFIX}/events") => {
            match events(state, peer_certs, headers).await {
                Ok(response) | Err(response) => response,
            }
        }
        _ => not_found(),
    }
}

pub(super) struct SharedState {
    depot: Arc<dyn mttx_depot::Depot>,
}

pub async fn build_tls(state: &ApiState) -> Result<ManagementTls, String> {
    let (normal, renewal) = state
        .pki
        .server_tls_configs()
        .await
        .map_err(|error| error.to_string())?;
    Ok(ManagementTls::new(normal, renewal))
}

pub async fn reload_tls(state: &ApiState, tls: &ManagementTls) -> Result<(), String> {
    let (normal, renewal) = state
        .pki
        .server_tls_configs()
        .await
        .map_err(|error| error.to_string())?;
    tls.replace(normal, renewal);
    Ok(())
}

/// Bind and serve both management listeners until cancellation.
pub async fn serve(state: Arc<ApiState>, tls: ManagementTls) -> Result<(), String> {
    let normal_listener = TcpListener::bind(&state.mdm.listen)
        .await
        .map_err(|error| format!("could not listen on '{}': {error}", state.mdm.listen))?;
    let renewal_listener = TcpListener::bind(&state.mdm.renewal_listen)
        .await
        .map_err(|error| {
            format!(
                "could not listen on '{}': {error}",
                state.mdm.renewal_listen
            )
        })?;
    println!(
        "Android management listener at {} (renewal at {})",
        state.mdm.server_url, state.mdm.renewal_url
    );
    tokio::try_join!(
        accept_loop(
            Arc::clone(&state),
            normal_listener,
            tls.normal.clone(),
            ListenerKind::Normal
        ),
        accept_loop(
            state,
            renewal_listener,
            tls.renewal.clone(),
            ListenerKind::Renewal
        ),
    )?;
    Ok(())
}

pub(super) async fn accept_loop(
    state: Arc<ApiState>,
    listener: TcpListener,
    tls: Arc<RwLock<Arc<rustls::ServerConfig>>>,
    kind: ListenerKind,
) -> Result<(), String> {
    loop {
        let (stream, _peer) = listener
            .accept()
            .await
            .map_err(|error| format!("management accept failed: {error}"))?;
        let state = Arc::clone(&state);
        let config = tls
            .read()
            .map(|lock| Arc::clone(&lock))
            .map_err(|_| "TLS configuration lock poisoned".to_owned())?;
        tokio::spawn(async move {
            let acceptor = TlsAcceptor::from(config);
            let Ok(tls_stream) = acceptor.accept(stream).await else {
                return;
            };
            let peer_certs: Option<Vec<Vec<u8>>> = tls_stream
                .get_ref()
                .1
                .peer_certificates()
                .map(|certs| certs.iter().map(|cert| cert.as_ref().to_vec()).collect());
            let service = service_fn(move |req: Request<Incoming>| {
                let state = Arc::clone(&state);
                let peer_certs = peer_certs.clone();
                async move {
                    let (parts, body) = req.into_parts();
                    let bytes = match body.collect().await {
                        Ok(collected) => collected.to_bytes(),
                        Err(error) => {
                            return Ok::<_, Infallible>(problem(
                                StatusCode::BAD_REQUEST,
                                "invalid-body",
                                error.to_string(),
                            ));
                        }
                    };
                    let response = handle_request(
                        &state,
                        kind,
                        peer_certs.as_deref(),
                        &parts.method,
                        &parts.uri,
                        &parts.headers,
                        bytes,
                    )
                    .await;
                    Ok::<_, Infallible>(response)
                }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(tls_stream), service)
                .await;
        });
    }
}
