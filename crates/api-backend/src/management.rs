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
use mttx_domain::Timestamp;
use serde::Serialize;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::android_pages::{enrollment_code, verify_browser_code};
use crate::crypto;
use crate::pki::{EXPIRED_GRACE_DAYS, certificate_identity};
use crate::state::ApiState;

pub type RespBody = UnsyncBoxBody<Bytes, std::io::Error>;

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

fn full_body(bytes: impl Into<Bytes>) -> RespBody {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed_unsync()
}

fn json_response<T: Serialize>(status: StatusCode, value: &T) -> Response<RespBody> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(full_body(body))
        .unwrap_or_else(|_| Response::new(full_body(Vec::new())))
}

fn ok<T: Serialize>(value: &T) -> Response<RespBody> {
    json_response(StatusCode::OK, value)
}

fn created<T: Serialize>(value: &T) -> Response<RespBody> {
    json_response(StatusCode::CREATED, value)
}

fn problem(status: StatusCode, code: &str, detail: impl Into<String>) -> Response<RespBody> {
    let body = serde_json::json!({
        "type": format!("about:blank#{code}"),
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "code": code,
        "detail": detail.into(),
    });
    json_response(status, &body)
}

type ApiResult = Result<Response<RespBody>, Response<RespBody>>;

fn bad_request(code: &str, detail: impl Into<String>) -> Response<RespBody> {
    problem(StatusCode::BAD_REQUEST, code, detail)
}

fn unauthorized(code: &str, detail: impl Into<String>) -> Response<RespBody> {
    problem(StatusCode::UNAUTHORIZED, code, detail)
}

fn forbidden(code: &str, detail: impl Into<String>) -> Response<RespBody> {
    problem(StatusCode::FORBIDDEN, code, detail)
}

fn not_found() -> Response<RespBody> {
    problem(StatusCode::NOT_FOUND, "not-found", "route not found")
}

fn internal_error(error: impl std::fmt::Display) -> Response<RespBody> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

fn query_value(uri: &http::Uri, name: &str) -> Option<String> {
    let query = uri.query()?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(key).as_deref() == Ok(name) {
            return percent_decode(value).ok();
        }
    }
    None
}

fn percent_decode(input: &str) -> Result<String, String> {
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

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

fn decode_json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Response<RespBody>> {
    serde_json::from_slice(body).map_err(|error| bad_request("invalid-request", error.to_string()))
}

/// The authenticated identity of a device request.
struct DeviceAuth {
    device: DeviceRecord,
    certificate: IssuedCertificateRecord,
}

#[derive(Clone, Copy)]
struct AuthOptions {
    allow_pending: bool,
    allow_expired_grace: bool,
    allow_unenrolling: bool,
}

impl AuthOptions {
    fn active() -> Self {
        Self {
            allow_pending: false,
            allow_expired_grace: false,
            allow_unenrolling: true,
        }
    }

    fn renew() -> Self {
        Self {
            allow_pending: false,
            allow_expired_grace: true,
            allow_unenrolling: false,
        }
    }

    fn confirm() -> Self {
        Self {
            allow_pending: true,
            allow_expired_grace: false,
            allow_unenrolling: false,
        }
    }
}

async fn authenticate_device(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    options: AuthOptions,
) -> Result<DeviceAuth, Response<RespBody>> {
    let Some(leaf) = peer_certs.and_then(|certs| certs.first()) else {
        return Err(unauthorized(
            "client-certificate-required",
            "a client certificate is required",
        ));
    };
    let identity = certificate_identity(leaf)
        .map_err(|error| unauthorized("invalid-certificate", error.to_string()))?;
    let record = match state
        .depot
        .certificate_lookup(&identity.issuer_cn, &identity.serial)
        .await
        .map_err(internal_error)?
    {
        mttx_depot::CertificateLookup::Found(record) => record,
        mttx_depot::CertificateLookup::NotFound => {
            return Err(forbidden(
                "certificate-not-issued",
                "the client certificate is not in the issuance record",
            ));
        }
    };
    if let Some(revoked) = record.revoked_at {
        let _ = revoked;
        return Err(forbidden(
            "certificate-revoked",
            "the client certificate is revoked",
        ));
    }
    let Some(device_id) = record.device_id.clone() else {
        return Err(forbidden(
            "certificate-not-device",
            "the certificate is not a device certificate",
        ));
    };
    let Some(device) = state
        .depot
        .device_get(&record.tenant_id, &device_id)
        .await
        .map_err(internal_error)?
    else {
        return Err(forbidden("device-not-found", "the device does not exist"));
    };
    if device.state == DeviceState::Revoked || device.state == DeviceState::Unenrolled {
        return Err(forbidden(
            "device-not-active",
            "the device is no longer enrolled",
        ));
    }
    if !options.allow_unenrolling && device.state != DeviceState::Enrolled {
        return Err(forbidden(
            "device-not-active",
            "the device is not actively enrolled",
        ));
    }

    let now = Timestamp::now();
    let expired = now > record.expires_at;
    let pending_match = record.kind == mttx_depot::CertificateKind::PendingDevice
        && device.pending_certificate_id.as_ref() == Some(&record.id);
    let active_match = record.kind == mttx_depot::CertificateKind::Device
        && record.retired_at.is_none()
        && device.current_certificate_id.as_ref() == Some(&record.id);

    if pending_match && options.allow_pending {
        // Pending certificates are only accepted for the confirm exchange;
        // they must also be unexpired.
        if expired {
            return Err(forbidden(
                "certificate-expired",
                "the pending certificate has expired",
            ));
        }
    } else if active_match {
        if expired {
            if options.allow_expired_grace && now <= record.expires_at.add_days(EXPIRED_GRACE_DAYS)
            {
                // Allowed on the renewal listener only.
            } else {
                return Err(forbidden(
                    "certificate-expired",
                    "the device certificate has expired",
                ));
            }
        }
    } else if options.allow_pending
        && record.kind == mttx_depot::CertificateKind::Device
        && device.current_certificate_id.as_ref() == Some(&record.id)
        && record.retired_at.is_none()
    {
        // Idempotent confirm using the now-active certificate.
        if expired {
            return Err(forbidden(
                "certificate-expired",
                "the device certificate has expired",
            ));
        }
    } else {
        return Err(forbidden(
            "certificate-superseded",
            "this certificate is not the device's active or pending certificate",
        ));
    }

    Ok(DeviceAuth {
        device,
        certificate: record,
    })
}

async fn load_manifest(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    token: &mttx_domain::Sha256,
) -> Result<Option<Manifest>, String> {
    if let Some(manifest) = state
        .depot
        .manifest_get(tenant, token)
        .await
        .map_err(|error| error.to_string())?
    {
        return Ok(Some(manifest));
    }
    let key = format!("tenants/{tenant}/android/manifests/{}.json", token.as_hex());
    match state
        .storage
        .get(&key)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("stored manifest is invalid: {error}")),
        None => Ok(None),
    }
}

async fn load_declaration(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    reference: &android_dm_declarations::DeclarationRef,
) -> Result<Option<Declaration>, String> {
    let loaded = state
        .depot
        .declarations_get(tenant, std::slice::from_ref(reference))
        .await
        .map_err(|error| error.to_string())?;
    if let Some(declaration) = loaded.into_iter().next() {
        return Ok(Some(declaration));
    }
    let key = format!(
        "tenants/{tenant}/android/declarations/{}.json",
        reference.token.as_hex()
    );
    match state
        .storage
        .get(&key)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(bytes) => {
            let declaration: Declaration = serde_json::from_slice(&bytes)
                .map_err(|error| format!("stored declaration is invalid: {error}"))?;
            if declaration.id() == &reference.id && declaration.token() == &reference.token {
                Ok(Some(declaration))
            } else {
                Ok(None)
            }
        }
        None => Ok(None),
    }
}

async fn desired_manifest(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
) -> Result<Manifest, String> {
    let Some(tenant_record) = state
        .depot
        .tenant_get(tenant)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Err("tenant not found".to_owned());
    };
    let Some(version) = tenant_record.active_deployment else {
        return Ok(Manifest::new(Vec::new()));
    };
    let Some(token) = state
        .depot
        .deployment_manifest_get(tenant, version)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(Manifest::new(Vec::new()));
    };
    load_manifest(state, tenant, &token)
        .await?
        .ok_or_else(|| "active deployment manifest is missing".to_owned())
}

async fn local_discovery_document(
    state: &ApiState,
    domain: &str,
) -> Result<android_dm_protocol::DiscoveryDocument, Response<RespBody>> {
    let Some(domain) = crate::android_deploy::valid_discovery_domain(domain) else {
        return Err(bad_request(
            "invalid-domain",
            "domain must be a valid host name",
        ));
    };
    let Some(tenant) = state
        .depot
        .tenant_find_by_domain(&domain)
        .await
        .map_err(internal_error)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "tenant-not-found",
            "no tenant is configured for this domain",
        ));
    };
    let root = state.pki.ensure_root().await.map_err(internal_error)?;
    Ok(android_dm_protocol::DiscoveryDocument {
        tenant_id: tenant.id.clone(),
        tenant_name: tenant.name,
        domain,
        server_url: state.mdm.server_url.clone(),
        renewal_url: state.mdm.renewal_url.clone(),
        root_ca_pem: root.cert_pem,
        root_ca_spki_sha256: root.spki_pin,
        supported_modes: vec![ManagementMode::DeviceOwner, ManagementMode::WorkProfile],
        enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", state.mdm.server_url),
    })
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

// ---------------------------------------------------------------------------
// Enrollment
// ---------------------------------------------------------------------------

async fn enroll_start(state: &ApiState, body: &[u8]) -> ApiResult {
    let request: EnrollmentStartRequest = decode_json(body)?;
    if request.csr_der_b64.len() > 32 * 1024
        || request.pkce_challenge.is_empty()
        || request.pkce_challenge.len() > 256
        || request.state.is_empty()
        || request.state.len() > 256
    {
        return Err(bad_request(
            "invalid-request",
            "enrollment session parameters are invalid",
        ));
    }
    let csr_der =
        pem_b64::decode(&request.csr_der_b64).map_err(|error| bad_request("invalid-csr", error))?;
    let Some(csr) = verify_csr(&csr_der)? else {
        return Err(bad_request("invalid-csr", "the CSR could not be parsed"));
    };
    if !constant_time_eq(csr.as_bytes(), request.csr_public_key_sha256.as_bytes()) {
        return Err(bad_request(
            "csr-key-mismatch",
            "the CSR public key does not match the declared hash",
        ));
    }
    match (request.token.as_deref(), request.email.as_ref()) {
        (Some(token), None) => {
            let token_hash = crypto::hash_secret(token);
            // Idempotent repeat with the same token and key returns the same
            // session and derived code.
            if let Some(existing) = state
                .depot
                .enrollment_session_find_by_token_key(&token_hash, &csr)
                .await
                .map_err(internal_error)?
            {
                if existing.mode != request.mode {
                    return Err(bad_request(
                        "mode-mismatch",
                        "the enrollment token does not allow this mode",
                    ));
                }
                let code = enrollment_code(state, &existing.id);
                return Ok(created(&EnrollmentStartResponse {
                    session_id: existing.id,
                    state: existing.state,
                    expires_at: existing.expires_at,
                    authorization_url: None,
                    code: Some(code),
                }));
            }
            let Some(token_record) = state
                .depot
                .enrollment_token_get(&token_hash)
                .await
                .map_err(internal_error)?
            else {
                return Err(unauthorized(
                    "invalid-enrollment-token",
                    "the enrollment token is invalid",
                ));
            };
            let now = Timestamp::now();
            if token_record.consumed_at.is_some() || now > token_record.expires_at {
                return Err(problem(
                    StatusCode::GONE,
                    "enrollment-token-expired",
                    "the enrollment token has expired or was already used",
                ));
            }
            if let Some(allowed) = token_record.mode
                && allowed != request.mode
            {
                return Err(bad_request(
                    "mode-mismatch",
                    "the enrollment token does not allow this mode",
                ));
            }
            if state
                .depot
                .tenant_get(&token_record.tenant_id)
                .await
                .map_err(internal_error)?
                .is_none()
            {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "tenant-not-found",
                    "tenant not found",
                ));
            }
            let session_id = EnrollmentSessionId::generate();
            let expires_at = now.add_minutes(state.mdm.enrollment_ttl_minutes.clamp(1, 60));
            store_csr(state, &token_record.tenant_id, &session_id, &csr_der).await?;
            state
                .depot
                .enrollment_session_create(NewEnrollmentSession {
                    id: session_id.clone(),
                    tenant_id: token_record.tenant_id,
                    mode: request.mode,
                    csr_public_key_sha256: csr,
                    pkce_challenge: request.pkce_challenge,
                    state: request.state.clone(),
                    token_sha256: Some(token_hash),
                    email: None,
                    expires_at,
                    created_at: now,
                })
                .await
                .map_err(internal_error)?;
            let code = enrollment_code(state, &session_id);
            Ok(created(&EnrollmentStartResponse {
                session_id,
                state: request.state,
                expires_at,
                authorization_url: None,
                code: Some(code),
            }))
        }
        (None, Some(email)) => {
            let Some((_, domain)) = email.as_str().split_once('@') else {
                return Err(bad_request("invalid-email", "email address is invalid"));
            };
            let Some(domain) = crate::android_deploy::valid_discovery_domain(domain) else {
                return Err(bad_request("invalid-email", "email domain is invalid"));
            };
            let Some(tenant) = state
                .depot
                .tenant_find_by_domain(&domain)
                .await
                .map_err(internal_error)?
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "tenant-not-found",
                    "no tenant is configured for this email domain",
                ));
            };
            let now = Timestamp::now();
            let session_id = EnrollmentSessionId::generate();
            let expires_at = now.add_minutes(state.mdm.enrollment_ttl_minutes.clamp(1, 60));
            store_csr(state, &tenant.id, &session_id, &csr_der).await?;
            state
                .depot
                .enrollment_session_create(NewEnrollmentSession {
                    id: session_id.clone(),
                    tenant_id: tenant.id.clone(),
                    mode: request.mode,
                    csr_public_key_sha256: csr,
                    pkce_challenge: request.pkce_challenge,
                    state: request.state.clone(),
                    token_sha256: None,
                    email: Some(email.clone()),
                    expires_at,
                    created_at: now,
                })
                .await
                .map_err(internal_error)?;
            let public = state
                .public_url
                .clone()
                .unwrap_or_else(|| state.mdm.server_url.clone());
            let authorization_url = format!(
                "{}/api/v1/android/enroll/authorize?session={}&state={}",
                public.trim_end_matches('/'),
                session_id,
                percent_encode(&request.state),
            );
            Ok(created(&EnrollmentStartResponse {
                session_id,
                state: request.state,
                expires_at,
                authorization_url: Some(authorization_url),
                code: None,
            }))
        }
        _ => Err(bad_request(
            "invalid-request",
            "exactly one of token or email must be provided",
        )),
    }
}

fn verify_csr(csr_der: &[u8]) -> Result<Option<String>, Response<RespBody>> {
    let der = csr_der.to_vec().into();
    if rcgen::CertificateSigningRequestParams::from_der(&der).is_err() {
        return Ok(None);
    }
    match crate::pki::csr_spki_pin(csr_der) {
        Ok(pin) => Ok(Some(pin)),
        Err(error) => Err(bad_request("invalid-csr", error.to_string())),
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

async fn store_csr(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    session: &EnrollmentSessionId,
    csr_der: &[u8],
) -> Result<(), Response<RespBody>> {
    let key = format!("tenants/{tenant}/android/enrollments/{session}.csr");
    state
        .storage
        .put(&key, csr_der)
        .await
        .map_err(internal_error)
}

async fn load_csr(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    session: &EnrollmentSessionId,
) -> Result<Vec<u8>, Response<RespBody>> {
    let key = format!("tenants/{tenant}/android/enrollments/{session}.csr");
    state
        .storage
        .get(&key)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| internal_error("the enrollment session CSR is missing"))
}

fn verify_pkce(session: &mttx_depot::EnrollmentSessionRecord, verifier: &str) -> bool {
    if verifier.is_empty() || verifier.len() > 256 {
        return false;
    }
    let digest = sha256_digest(verifier.as_bytes());
    constant_time_eq(
        crypto::SecretCrypto::base64url(&digest).as_bytes(),
        session.pkce_challenge.as_bytes(),
    )
}

fn sha256_digest(data: &[u8]) -> [u8; 32] {
    use sha2::Digest as _;
    sha2::Sha256::digest(data).into()
}

async fn enrollment_response(
    state: &ApiState,
    device: &DeviceRecord,
    certificate: &IssuedCertificateRecord,
) -> Result<EnrollmentCompleteResponse, Response<RespBody>> {
    let root = state.pki.ensure_root().await.map_err(internal_error)?;
    Ok(EnrollmentCompleteResponse {
        device_id: device.id.clone(),
        tenant_id: device.tenant_id.clone(),
        mode: device.mode,
        certificate_id: certificate.id.clone(),
        certificate_chain_pem: certificate.certificate_chain_pem.clone(),
        root_ca_pem: root.cert_pem,
        server_url: state.mdm.server_url.clone(),
        renewal_url: state.mdm.renewal_url.clone(),
        issued_at: certificate.issued_at,
        expires_at: certificate.expires_at,
    })
}

async fn enroll_complete(state: &ApiState, raw_id: &str, body: &[u8]) -> ApiResult {
    let session_id: EnrollmentSessionId = raw_id
        .parse()
        .map_err(|error| bad_request("invalid-session", error))?;
    let request: EnrollmentCompleteRequest = decode_json(body)?;
    let Some(session) = state
        .depot
        .enrollment_session_get(&session_id)
        .await
        .map_err(internal_error)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "session-not-found",
            "enrollment session not found",
        ));
    };
    if !verify_pkce(&session, &request.pkce_verifier) {
        return Err(bad_request(
            "invalid-grant",
            "the PKCE verifier is incorrect",
        ));
    }
    if let Err(reason) = verify_browser_code(state, &session, &request.code) {
        let status = if reason.contains("approved") {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::BAD_REQUEST
        };
        return Err(problem(status, "invalid-grant", reason));
    }
    let now = Timestamp::now();
    if session.consumed_at.is_some() {
        let Some(device_id) = session.device_id.clone() else {
            return Err(problem(
                StatusCode::CONFLICT,
                "session-consumed",
                "enrollment session was already consumed",
            ));
        };
        let Some(device) = state
            .depot
            .device_get(&session.tenant_id, &device_id)
            .await
            .map_err(internal_error)?
        else {
            return Err(problem(
                StatusCode::CONFLICT,
                "session-consumed",
                "enrollment session was already consumed",
            ));
        };
        let Some(certificate) = session
            .certificate_id
            .as_ref()
            .map(|id| async { state.depot.certificate_get(&session.tenant_id, id).await })
        else {
            return Err(problem(
                StatusCode::CONFLICT,
                "session-consumed",
                "enrollment session was already consumed",
            ));
        };
        let Some(certificate) = certificate.await.map_err(internal_error)? else {
            return Err(problem(
                StatusCode::CONFLICT,
                "session-consumed",
                "enrollment session was already consumed",
            ));
        };
        return Ok(ok(&enrollment_response(state, &device, &certificate).await?));
    }
    if now > session.expires_at {
        return Err(problem(
            StatusCode::GONE,
            "session-expired",
            "the enrollment session has expired",
        ));
    }
    let csr_der = load_csr(state, &session.tenant_id, &session.id).await?;
    let device_id = session.device_id.clone().unwrap_or_else(DeviceId::generate);
    let certificate = state
        .pki
        .issue_device_certificate(&session.tenant_id, &device_id, &csr_der, false)
        .await
        .map_err(internal_error)?;
    let token_sha256 = match &session.token_sha256 {
        Some(bytes) => Some(
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| internal_error("stored token hash has the wrong length"))?,
        ),
        None => None,
    };
    let outcome = state
        .depot
        .enrollment_complete(EnrollmentCompletion {
            session_id,
            device_id,
            mode: session.mode,
            csr_public_key_sha256: session.csr_public_key_sha256.clone(),
            certificate,
            approved_by: session.approver.clone(),
            token_sha256,
            now,
        })
        .await
        .map_err(internal_error)?;
    match outcome {
        EnrollmentCompleteOutcome::Enrolled {
            device,
            certificate,
        }
        | EnrollmentCompleteOutcome::AlreadyEnrolled {
            device,
            certificate,
        } => Ok(ok(&enrollment_response(state, &device, &certificate).await?)),
        EnrollmentCompleteOutcome::SessionNotFound => Err(problem(
            StatusCode::NOT_FOUND,
            "session-not-found",
            "enrollment session not found",
        )),
        EnrollmentCompleteOutcome::SessionExpired => Err(problem(
            StatusCode::GONE,
            "session-expired",
            "the enrollment session has expired",
        )),
        EnrollmentCompleteOutcome::SessionConsumed => Err(problem(
            StatusCode::CONFLICT,
            "session-consumed",
            "the enrollment session was already consumed by another key",
        )),
        EnrollmentCompleteOutcome::CsrMismatch => Err(bad_request(
            "csr-key-mismatch",
            "the completing key does not match the enrolled CSR",
        )),
        EnrollmentCompleteOutcome::ModeMismatch => Err(bad_request(
            "mode-mismatch",
            "the enrollment mode does not match the session",
        )),
    }
}

// ---------------------------------------------------------------------------
// Sync
// ---------------------------------------------------------------------------

async fn sync_device(state: &ApiState, peer_certs: Option<&[Vec<u8>]>, body: &[u8]) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::active()).await?;
    let request: SyncRequest = decode_json(body)?;
    let tenant = auth.device.tenant_id.clone();
    let desired = desired_manifest(state, &tenant)
        .await
        .map_err(internal_error)?;

    let old_manifest = match &request.manifest_token {
        Some(token) => load_manifest(state, &tenant, token)
            .await
            .map_err(internal_error)?,
        None => None,
    };
    let full_resync = request.manifest_token.is_some() && old_manifest.is_none();

    let mut available = std::collections::BTreeMap::new();
    for reference in &desired.declarations {
        let Some(declaration) = load_declaration(state, &tenant, reference)
            .await
            .map_err(internal_error)?
        else {
            return Err(internal_error(format!(
                "declaration {} at token {} is missing",
                reference.id, reference.token
            )));
        };
        available.insert((reference.id.clone(), reference.token.clone()), declaration);
    }

    let manifest_change = match diff_manifest(old_manifest.as_ref(), &desired, &available) {
        ManifestSync::Unchanged { token } => ManifestChange::Unchanged { token },
        ManifestSync::Changed {
            manifest,
            declarations,
        } => ManifestChange::Changed {
            manifest,
            declarations,
        },
    };

    let status_token = request
        .statuses
        .as_ref()
        .map(|statuses| StatusReport::new(statuses.clone()).token);
    let now = Timestamp::now();
    let update = DeviceSyncUpdate {
        tenant_id: tenant.clone(),
        device_id: auth.device.id.clone(),
        manifest_token: request.manifest_token.clone(),
        status_token: status_token.clone(),
        statuses: request.statuses.clone(),
        facts: request.facts.clone(),
        command_acks: request.command_acks.clone(),
        last_error: None,
        now,
    };
    let Some(outcome) = state
        .depot
        .device_sync(update)
        .await
        .map_err(internal_error)?
    else {
        return Err(forbidden("device-not-found", "the device does not exist"));
    };
    let request_status = if request.statuses.is_some() {
        false
    } else {
        match (&request.status_token, &outcome.stored_status_token) {
            (Some(reported), Some(stored)) => reported != stored,
            _ => true,
        }
    };
    let status_ack = outcome
        .stored_status_token
        .clone()
        .unwrap_or_else(|| StatusReport::empty().token);
    Ok(ok(&SyncResponse {
        server_time: now,
        manifest: manifest_change,
        status_ack,
        request_status,
        device_settings: android_dm_protocol::DeviceSettings {
            user_unenroll_allowed: outcome.device.user_unenroll_allowed,
        },
        commands: outcome.commands,
        full_resync,
    }))
}

// ---------------------------------------------------------------------------
// Certificates
// ---------------------------------------------------------------------------

async fn renew_certificate(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::renew()).await?;
    if let Err(retry) = state.limits.check(
        &format!("cert-renew:{}", auth.device.id),
        5,
        crate::state::RATE_WINDOW,
    ) {
        let mut response = problem(
            StatusCode::TOO_MANY_REQUESTS,
            "too-many-requests",
            "renewal is rate limited; retry later",
        );
        if let Ok(value) = retry.to_string().parse() {
            response
                .headers_mut()
                .insert(http::header::RETRY_AFTER, value);
        }
        return Err(response);
    }
    let request: RenewCertificateRequest = decode_json(body)?;
    let csr_der =
        pem_b64::decode(&request.csr_der_b64).map_err(|error| bad_request("invalid-csr", error))?;
    let Some(csr_pin) = verify_csr(&csr_der)? else {
        return Err(bad_request("invalid-csr", "the CSR could not be parsed"));
    };
    if !constant_time_eq(csr_pin.as_bytes(), request.csr_public_key_sha256.as_bytes()) {
        return Err(bad_request(
            "csr-key-mismatch",
            "the CSR public key does not match the declared hash",
        ));
    }
    let now = Timestamp::now();
    let certificate = state
        .pki
        .issue_device_certificate(&auth.device.tenant_id, &auth.device.id, &csr_der, true)
        .await
        .map_err(internal_error)?;
    let certificate_id = certificate.id.clone();
    let outcome = state
        .depot
        .certificate_set_pending(&auth.device.tenant_id, &auth.device.id, certificate, now)
        .await
        .map_err(internal_error)?;
    match outcome {
        mttx_depot::CertificatePending::Set(certificate) => Ok(ok(&RenewCertificateResponse {
            certificate_id,
            certificate_chain_pem: certificate.certificate_chain_pem,
            issued_at: certificate.issued_at,
            expires_at: certificate.expires_at,
        })),
        mttx_depot::CertificatePending::NotFound => Err(problem(
            StatusCode::NOT_FOUND,
            "device-not-found",
            "device not found",
        )),
        mttx_depot::CertificatePending::InvalidState => Err(problem(
            StatusCode::CONFLICT,
            "invalid-device-state",
            "the device cannot renew a certificate in its current state",
        )),
    }
}

async fn confirm_certificate(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::confirm()).await?;
    let request: ConfirmCertificateRequest = decode_json(body)?;
    if request.certificate_id != auth.certificate.id {
        return Err(bad_request(
            "certificate-mismatch",
            "the confirmed certificate does not match the presented certificate",
        ));
    }
    let now = Timestamp::now();
    let outcome = state
        .depot
        .certificate_activate(
            &auth.device.tenant_id,
            &auth.device.id,
            &request.certificate_id,
            now,
        )
        .await
        .map_err(internal_error)?;
    match outcome {
        mttx_depot::CertificateActivate::Activated(certificate)
        | mttx_depot::CertificateActivate::AlreadyActive(certificate) => {
            Ok(ok(&ConfirmCertificateResponse {
                certificate_id: certificate.id,
                activated_at: certificate.activated_at.unwrap_or(now),
            }))
        }
        mttx_depot::CertificateActivate::NotFound => Err(problem(
            StatusCode::NOT_FOUND,
            "certificate-not-found",
            "certificate not found",
        )),
        mttx_depot::CertificateActivate::InvalidState => Err(problem(
            StatusCode::CONFLICT,
            "invalid-certificate-state",
            "the certificate cannot be activated",
        )),
    }
}

// ---------------------------------------------------------------------------
// Unenroll
// ---------------------------------------------------------------------------

async fn user_unenroll_request(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::active()).await?;
    if !auth.device.user_unenroll_allowed {
        return Err(forbidden(
            "user-unenroll-disabled",
            "an administrator has disabled user-initiated unenroll for this device",
        ));
    }
    let request: UserUnenrollRequest = if body.is_empty() {
        UserUnenrollRequest { reason: None }
    } else {
        decode_json(body)?
    };
    let now = Timestamp::now();
    let Some(device) = state
        .depot
        .device_user_unenroll(
            &auth.device.tenant_id,
            &auth.device.id,
            request.reason.as_deref(),
            now,
        )
        .await
        .map_err(internal_error)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "device-not-found",
            "device not found",
        ));
    };
    Ok(ok(&UnenrollResponse {
        state: device.state.as_str().to_owned(),
    }))
}

async fn unenroll_report(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::active()).await?;
    let request: UnenrollReportRequest = if body.is_empty() {
        UnenrollReportRequest { reason: None }
    } else {
        decode_json(body)?
    };
    let now = Timestamp::now();
    let Some(device) = state
        .depot
        .device_report_unenrolled(
            &auth.device.tenant_id,
            &auth.device.id,
            request.reason.as_deref(),
            now,
        )
        .await
        .map_err(internal_error)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "device-not-found",
            "device not found",
        ));
    };
    Ok(ok(&UnenrollResponse {
        state: device.state.as_str().to_owned(),
    }))
}

// ---------------------------------------------------------------------------
// SSE wake channel
// ---------------------------------------------------------------------------

async fn events(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    _headers: &http::HeaderMap,
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::active()).await?;
    let state = Arc::new(SharedState {
        depot: Arc::clone(&state.depot),
    });
    let device = auth.device.id.clone();
    let initial = state.depot.wake_latest_id().await.map_err(internal_error)?;
    let stream_state = (state, device, initial, tokio::time::Instant::now());
    let stream = futures_util::stream::unfold(
        stream_state,
        |(state, device, last_id, heartbeat)| async move {
            loop {
                let rows = match state.depot.wake_list_after(&device, last_id, 50).await {
                    Ok(rows) => rows,
                    Err(_) => Vec::new(),
                };
                if !rows.is_empty() {
                    let mut frames = Vec::new();
                    let mut next_id = last_id;
                    for row in rows {
                        next_id = row.id;
                        let event = WakeEvent {
                            id: row.id.to_string(),
                            reason: row.reason,
                            occurred_at: row.created_at,
                        };
                        frames.push(event.to_sse_frame());
                    }
                    return Some((
                        Ok::<_, std::io::Error>(Frame::data(Bytes::from(frames.concat()))),
                        (state, device, next_id, tokio::time::Instant::now()),
                    ));
                }
                if heartbeat.elapsed() >= Duration::from_secs(15) {
                    return Some((
                        Ok(Frame::data(Bytes::from_static(SSE_HEARTBEAT.as_bytes()))),
                        (state, device, last_id, tokio::time::Instant::now()),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        },
    );
    let body = StreamBody::new(stream).boxed_unsync();
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(http::header::CONTENT_TYPE, "text/event-stream")
        .header(http::header::CACHE_CONTROL, "no-cache")
        .header(http::header::CONNECTION, "keep-alive")
        .body(body)
        .unwrap_or_else(|_| Response::new(full_body(Vec::new()))))
}

// Small helper because ApiState is not Clone; the SSE stream needs shared
// ownership of the fields it touches.
struct SharedState {
    depot: Arc<dyn mttx_depot::Depot>,
}

// ---------------------------------------------------------------------------
// TLS serving
// ---------------------------------------------------------------------------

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

async fn accept_loop(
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
