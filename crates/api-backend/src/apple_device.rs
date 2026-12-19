//! Device-facing Apple MDM routes: enrollment, SCEP, check-in, DDM and assets.

use std::sync::Arc;

use apple_dm_protocol::{
    BootstrapToken, CheckinRequest, Command, CommandCommand, CommandResults,
    DeclarationItemsResponse, EMPTY_DIGEST_CHALLENGE, EnrollmentProfileParams, StatusReport,
    SynchronizationTokens, TokensResponse, enrollment_profile_plist,
};
use base64::Engine as _;
use http::{HeaderMap, Response, StatusCode};
use mttx_api::DeviceActionType;
use mttx_depot::{
    AppleAuthenticateInput, AppleCommandRecord, AppleDeviceRecord, AppleDeviceState,
    AppleTokenUpdateInput, NewAppleCommand, NewAppleScepChallenge, NewAppleUserChannel,
};
use mttx_domain::{SecretRef, TenantId, Timestamp};
use ruse::{Body, Endpoint, ErasedEndpoint, Input, Responses, status};
use serde::Deserialize;

use crate::apple_deploy::{
    active_manifest_for_device, asset_key, build_manifest, device_facts_from_auth,
    facts_from_record, facts_from_status_items, supervised_from_status_items,
};
use crate::apple_push;
use crate::crypto;
use crate::device_actions::{AppleCommandKind, action_from_record, pin_purpose};
use crate::state::ApiState;

#[derive(Deserialize, specta::Type)]
struct EnrollTokenPath {
    token: String,
}

#[derive(Deserialize, specta::Type)]
struct AssetPath {
    policy: String,
}

fn response(status: StatusCode, content_type: &str, bytes: Vec<u8>) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, content_type)
        .header(http::header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn json_response<T: serde::Serialize>(status: StatusCode, value: &T) -> Response<Body> {
    let bytes = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    response(status, "application/json", bytes)
}

fn problem(status: StatusCode, code: &str, detail: impl Into<String>) -> Response<Body> {
    let body = serde_json::json!({
        "type": format!("about:blank#{code}"),
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "code": code,
        "detail": detail.into(),
    });
    json_response(status, &body)
}

fn ok() -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

const DEVICE_INFORMATION_QUERIES: &[&str] = &[
    "IsSupervised",
    "OSVersion",
    "BuildVersion",
    "Model",
    "ProductName",
    "SerialNumber",
    "DeviceName",
];

/// Queue a DeviceInformation command unless one is already awaiting a response.
pub(crate) async fn ensure_device_information_queued(
    state: &ApiState,
    tenant: &TenantId,
    device_id: &str,
    now: Timestamp,
) -> Result<bool, String> {
    let commands = state
        .depot
        .apple_command_list(tenant, device_id)
        .await
        .map_err(|error| error.to_string())?;
    if commands.iter().any(|command| {
        AppleCommandKind::parse(&command.command_type) == Some(AppleCommandKind::DeviceInformation)
            && command.acknowledged_at.is_none()
    }) {
        return Ok(false);
    }
    state
        .depot
        .apple_command_queue(NewAppleCommand {
            id: format!("cmd_{}", ulid::Ulid::generate()),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            user_id: None,
            command_type: AppleCommandKind::DeviceInformation.as_str().to_owned(),
            payload: "{}".to_owned(),
            created_at: now,
        })
        .await
        .map_err(|error| error.to_string())?;
    Ok(true)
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

fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

struct VerifiedMdm {
    tenant: TenantId,
    issuance_id: String,
    device: Option<AppleDeviceRecord>,
}

async fn verify_mdm(
    state: &ApiState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<VerifiedMdm, Response<Body>> {
    let Some(header) = headers.get("mdm-signature") else {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "missing-signature",
            "missing Mdm-Signature header",
        ));
    };
    let encoded = header.to_str().map_err(|_| {
        problem(
            StatusCode::BAD_REQUEST,
            "invalid-signature",
            "invalid Mdm-Signature header",
        )
    })?;
    let signature = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|_| {
            problem(
                StatusCode::BAD_REQUEST,
                "invalid-signature",
                "Mdm-Signature is not valid base64",
            )
        })?;
    let certificate = apple_certs::cms_verify_detached(&signature, body).map_err(|error| {
        problem(
            StatusCode::BAD_REQUEST,
            "invalid-signature",
            error.to_string(),
        )
    })?;
    let now = Timestamp::now();
    let issuance = state
        .depot
        .apple_certificate_find_by_serial(&certificate.serial())
        .await
        .map_err(|error| {
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })?
        .ok_or_else(|| {
            problem(
                StatusCode::BAD_REQUEST,
                "unknown-certificate",
                "certificate has no issuance record",
            )
        })?;
    state
        .apple_pki
        .verify_issued_certificate(&issuance.tenant_id, certificate.to_der(), now)
        .await
        .map_err(|error| {
            problem(
                StatusCode::BAD_REQUEST,
                "invalid-certificate",
                error.to_string(),
            )
        })?;
    let device = state
        .depot
        .apple_device_get_by_certificate(&issuance.id)
        .await
        .map_err(|error| {
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })?;
    Ok(VerifiedMdm {
        tenant: issuance.tenant_id.clone(),
        issuance_id: issuance.id,
        device,
    })
}

pub fn routes(state: Arc<ApiState>) -> Vec<ErasedEndpoint> {
    let enroll_page =
        Endpoint::<Input<EnrollTokenPath>, ruse::Response<status::Code<200>, Body>>::get(
            "appleEnrollPage",
            "/enroll/apple/:token",
        )
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let response =
                        enroll_page_response(&state, &req.path.token, req.raw().uri.query()).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let enroll_profile =
        Endpoint::<Input<EnrollTokenPath>, ruse::Response<status::Code<200>, Body>>::get(
            "appleEnrollProfile",
            "/enroll/apple/:token/profile",
        )
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let response = enroll_profile_response(
                        &state,
                        &req.path.token,
                        req.raw().uri.query(),
                        &req.raw().headers,
                    )
                    .await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let scep_get =
        Endpoint::<Input<EnrollTokenPath>, ruse::Response<status::Code<200>, Body>>::get(
            "appleScepGet",
            "/mdm/apple/scep/:token",
        )
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let query = req.raw().uri.query().unwrap_or("");
                    let response = scep_response(&state, &req.path.token, query, &[]).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let scep_post = Endpoint::<
        Input<EnrollTokenPath, (), (), Body>,
        ruse::Response<status::Code<200>, Body>,
    >::post("appleScepPost", "/mdm/apple/scep/:token")
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let query = req.raw().uri.query().unwrap_or("").to_owned();
                let body = req.payload.collect().await.unwrap_or_default();
                let response = scep_response(&state, &req.path.token, &query, &body).await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    let mdm_get = Endpoint::<Input, ruse::Response<status::Code<200>, Body>>::get(
        "appleMdmGet",
        "/mdm/apple/mdm",
    )
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let headers = req.raw().headers.clone();
                let response = mdm_response(Arc::clone(&state), &headers, &[]).await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    let mdm_post =
        Endpoint::<Input<(), (), (), Body>, ruse::Response<status::Code<200>, Body>>::post(
            "appleMdmPost",
            "/mdm/apple/mdm",
        )
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let headers = req.raw().headers.clone();
                    let body = req.payload.collect().await.unwrap_or_default();
                    let response = mdm_response(Arc::clone(&state), &headers, &body).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let mdm_put =
        Endpoint::<Input<(), (), (), Body>, ruse::Response<status::Code<200>, Body>>::put(
            "appleMdmPut",
            "/mdm/apple/mdm",
        )
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let headers = req.raw().headers.clone();
                    let body = req.payload.collect().await.unwrap_or_default();
                    let response = mdm_response(Arc::clone(&state), &headers, &body).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let asset = Endpoint::<Input<AssetPath>, ruse::Response<status::Code<200>, Body>>::get(
        "appleAsset",
        "/mdm/apple/assets/:policy",
    )
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let headers = req.raw().headers.clone();
                let response = asset_response(&state, &headers, &req.path.policy).await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    vec![
        enroll_page,
        enroll_profile,
        scep_get,
        scep_post,
        mdm_get,
        mdm_post,
        mdm_put,
        asset,
    ]
}

async fn enrollment_for_token(
    state: &ApiState,
    token: &str,
) -> Result<mttx_depot::AppleEnrollmentRecord, Response<Body>> {
    let hash = crypto::hash_secret(token);
    let Some(enrollment) = state
        .depot
        .apple_enrollment_get_by_token(&hash)
        .await
        .map_err(|error| {
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "enrollment-not-found",
            "enrollment link not found",
        ));
    };
    if enrollment.expires_at <= Timestamp::now() {
        return Err(problem(
            StatusCode::GONE,
            "enrollment-expired",
            "enrollment link has expired",
        ));
    }
    Ok(enrollment)
}

async fn enrollment_for_scep_token(
    state: &ApiState,
    token: &str,
) -> Result<mttx_depot::AppleEnrollmentRecord, Response<Body>> {
    let hash = crypto::hash_secret(token);
    state
        .depot
        .apple_enrollment_get_by_token(&hash)
        .await
        .map_err(|error| {
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })?
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "enrollment-not-found",
                "SCEP enrollment link not found",
            )
        })
}

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name {
            return Some(percent_decode(value).unwrap_or_else(|| value.to_owned()));
        }
    }
    None
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return None;
                }
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

async fn enrollment_config(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<
    (
        mttx_config_schema::ResolvedConfig,
        mttx_domain::DeploymentVersion,
    ),
    Response<Body>,
> {
    let record = state
        .depot
        .tenant_get(tenant)
        .await
        .map_err(|error| {
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })?
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "tenant-not-found",
                "tenant not found",
            )
        })?;
    let Some(version) = record.active_deployment else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "no-deployment",
            "tenant has no active deployment",
        ));
    };
    let Some(config) = state
        .active_config(tenant, version)
        .await
        .map_err(|error| problem(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error))?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "no-deployment",
            "tenant configuration not found",
        ));
    };
    Ok((config, version))
}

async fn verify_enrollment_code(
    state: &ApiState,
    tenant: &TenantId,
    version: mttx_domain::DeploymentVersion,
    config: &mttx_config_schema::ResolvedConfig,
    code: Option<&str>,
) -> Result<bool, Response<Body>> {
    let Some(enrollment) = config
        .tenant
        .apple
        .as_ref()
        .and_then(|apple| apple.enrollment.as_ref())
    else {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "enrollment-disabled",
            "Apple enrollment is not enabled for this tenant",
        ));
    };
    let Some(expected) = &enrollment.code else {
        return Ok(true);
    };
    let Some(provided) = code else {
        return Ok(false);
    };
    let expected_value = match expected {
        mttx_config_schema::Text::Plain(value) => value.clone(),
        mttx_config_schema::Text::Secret {
            name,
            version: secret_version,
        } => {
            let reference = SecretRef {
                name: name.clone(),
                version: *secret_version,
            };
            let secrets = crate::deployment_secrets::load_secret_map(state, tenant, version)
                .await
                .map_err(|error| {
                    problem(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error)
                })?;
            secrets.get(&reference).cloned().ok_or_else(|| {
                problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "missing-secret",
                    "enrollment code secret is missing",
                )
            })?
        }
    };
    Ok(crypto::constant_time_eq(
        provided.as_bytes(),
        expected_value.as_bytes(),
    ))
}

async fn enroll_page_response(
    state: &ApiState,
    token: &str,
    query: Option<&str>,
) -> Response<Body> {
    let enrollment = match enrollment_for_token(state, token).await {
        Ok(enrollment) => enrollment,
        Err(response) => return response,
    };
    let (config, version) = match enrollment_config(state, &enrollment.tenant_id).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    let provided_code = query_param(query, "code");
    let code_ok = match verify_enrollment_code(
        state,
        &enrollment.tenant_id,
        version,
        &config,
        provided_code.as_deref(),
    )
    .await
    {
        Ok(value) => value,
        Err(response) => return response,
    };
    let code_required = config
        .tenant
        .apple
        .as_ref()
        .and_then(|apple| apple.enrollment.as_ref())
        .and_then(|enrollment| enrollment.code.as_ref())
        .is_some();
    let title = html_escape(&config.tenant.name);
    let body = if code_required && !code_ok {
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title} - Apple Enrollment</title></head><body><h1>{title}</h1><p>Enter the enrollment code to download the Apple enrollment profile.</p><form method=\"get\"><label>Code <input name=\"code\" autocomplete=\"off\"></label><button type=\"submit\">Continue</button></form></body></html>"
        )
    } else {
        let code_query = provided_code
            .as_deref()
            .map(|code| format!("?code={}", percent_encode(code)))
            .unwrap_or_default();
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title} - Apple Enrollment</title></head><body><h1>{title}</h1><p>Download and install the enrollment profile on your Apple device.</p><p><a href=\"/enroll/apple/{}/profile{code_query}\">Download enrollment profile</a></p></body></html>",
            percent_encode(token),
        )
    };
    response(
        StatusCode::OK,
        "text/html; charset=utf-8",
        body.into_bytes(),
    )
}

async fn enroll_profile_response(
    state: &ApiState,
    token: &str,
    query: Option<&str>,
    headers: &HeaderMap,
) -> Response<Body> {
    let enrollment = match enrollment_for_token(state, token).await {
        Ok(enrollment) => enrollment,
        Err(response) => return response,
    };
    let (config, version) = match enrollment_config(state, &enrollment.tenant_id).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    let provided_code = query_param(query, "code");
    match verify_enrollment_code(
        state,
        &enrollment.tenant_id,
        version,
        &config,
        provided_code.as_deref(),
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            return problem(
                StatusCode::FORBIDDEN,
                "invalid-enrollment-code",
                "a valid enrollment code is required",
            );
        }
        Err(response) => return response,
    }
    let max_devices = enrollment.max_devices.or_else(|| {
        config
            .tenant
            .apple
            .as_ref()
            .and_then(|apple| apple.enrollment.as_ref())
            .and_then(|enrollment| enrollment.max_devices)
    });
    if let Some(max) = max_devices {
        let count = match state.depot.apple_device_count(&enrollment.tenant_id).await {
            Ok(count) => count,
            Err(error) => {
                return problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal-error",
                    error.to_string(),
                );
            }
        };
        if count >= max {
            return problem(
                StatusCode::FORBIDDEN,
                "device-limit-reached",
                "the tenant has reached its Apple device limit",
            );
        }
    }
    let credentials = match apple_push::active_credentials(state, &enrollment.tenant_id).await {
        Ok(Some(credentials)) => credentials,
        Ok(None) => {
            return problem(
                StatusCode::CONFLICT,
                "missing-apns",
                "Apple management requires an APNs certificate; run `mttx apple apns setup`",
            );
        }
        Err(error) => {
            return problem(StatusCode::CONFLICT, "invalid-apns", error);
        }
    };
    let tenant_record = match state.depot.tenant_get(&enrollment.tenant_id).await {
        Ok(Some(record)) => record,
        _ => {
            return problem(
                StatusCode::NOT_FOUND,
                "tenant-not-found",
                "tenant not found",
            );
        }
    };
    let challenge = crypto::SecretCrypto::base64url(&random_bytes::<24>());
    let challenge_hash = crypto::hash_secret(&challenge);
    let now = Timestamp::now();
    if let Err(error) = state
        .depot
        .apple_scep_challenge_create(NewAppleScepChallenge {
            challenge_sha256: challenge_hash,
            tenant_id: enrollment.tenant_id.clone(),
            enrollment_id: enrollment.id.clone(),
            expires_at: now.add_minutes(15),
            created_at: now,
        })
        .await
    {
        return problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            error.to_string(),
        );
    }
    let base = state.base_url(headers).trim_end_matches('/').to_owned();
    let params = EnrollmentProfileParams {
        organization: tenant_record.name,
        server_url: format!("{base}/mdm/apple/mdm"),
        topic: credentials.topic,
        scep_url: format!("{base}/mdm/apple/scep/{token}"),
        scep_challenge: challenge,
    };
    let plist = match enrollment_profile_plist(&params) {
        Ok(plist) => plist,
        Err(error) => {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error);
        }
    };
    let (_, ca_cert, ca_key) = match state.apple_pki.current_ca(&enrollment.tenant_id).await {
        Ok(ca) => ca,
        Err(error) => {
            return problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            );
        }
    };
    let signed = match apple_certs::cms_sign_inline(&plist, &ca_cert, &ca_key) {
        Ok(signed) => signed,
        Err(error) => {
            return problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            );
        }
    };
    let mut response = response(StatusCode::OK, "application/x-apple-aspen-config", signed);
    let _ = response.headers_mut().insert(
        http::header::CONTENT_DISPOSITION,
        http::HeaderValue::from_static("attachment; filename=mattrax.mobileconfig"),
    );
    response
}

fn random_bytes<const N: usize>() -> [u8; N] {
    use rand::Rng as _;
    let mut bytes = [0u8; N];
    rand::rng().fill_bytes(&mut bytes);
    bytes
}

async fn scep_response(state: &ApiState, token: &str, query: &str, body: &[u8]) -> Response<Body> {
    let enrollment = match enrollment_for_scep_token(state, token).await {
        Ok(enrollment) => enrollment,
        Err(response) => return response,
    };
    let operation = match scep::parse_operation(query, body) {
        Ok(operation) => operation,
        Err(error) => return problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string()),
    };
    let (ca_record, ca_cert, ca_key) = match state.apple_pki.current_ca(&enrollment.tenant_id).await
    {
        Ok(ca) => ca,
        Err(error) => {
            return problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            );
        }
    };
    let _ = ca_record;
    match operation {
        scep::Operation::GetCACert => {
            let (content_type, bytes) = scep::cacert_response(&ca_cert);
            response(StatusCode::OK, content_type, bytes)
        }
        scep::Operation::GetCACaps => {
            response(StatusCode::OK, "text/plain", scep::cacaps().to_vec())
        }
        scep::Operation::GetNextCACert => {
            let (content_type, bytes) = scep::next_cacert_response(&ca_cert);
            response(StatusCode::OK, content_type, bytes)
        }
        scep::Operation::PkiOperation { body } => {
            let request = match scep::parse_request(&body) {
                Ok(request) => request,
                Err(error) => {
                    return problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string());
                }
            };
            let csr = match scep::decrypt_csr(&request, &ca_cert, &ca_key) {
                Ok(csr) => csr,
                Err(error) => {
                    return problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string());
                }
            };
            let now = Timestamp::now();
            let authorized = match request.message_type {
                scep::MessageType::PKCSReq => {
                    if let Some(challenge) = scep::csr_challenge_password(&csr) {
                        if challenge.is_empty() {
                            false
                        } else {
                            let hash = crypto::hash_secret(&challenge);
                            match state.depot.apple_scep_challenge_consume(&hash, now).await {
                                Ok(Some(record)) => {
                                    record.tenant_id == enrollment.tenant_id
                                        && record.enrollment_id == enrollment.id
                                        && record.consumed_at.is_some()
                                }
                                _ => false,
                            }
                        }
                    } else {
                        false
                    }
                }
                scep::MessageType::RenewalReq => state
                    .apple_pki
                    .verify_issued_certificate(
                        &enrollment.tenant_id,
                        request.signer_certificate.to_der(),
                        now,
                    )
                    .await
                    .is_ok(),
                _ => false,
            };
            if !authorized {
                let failure_response = scep::build_cert_rep_failure(
                    &ca_cert,
                    &ca_key,
                    &request.signer_certificate,
                    &request.transaction_id,
                    &request.sender_nonce,
                    "2",
                );
                return match failure_response {
                    Ok(bytes) => response(StatusCode::OK, "application/x-pki-message", bytes),
                    Err(error) => {
                        problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string())
                    }
                };
            }
            let issued = match state
                .apple_pki
                .issue_certificate(&enrollment.tenant_id, &csr)
                .await
            {
                Ok(issued) => issued,
                Err(error) => {
                    return problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    );
                }
            };
            let chain =
                match apple_certs::Certificate::parse_pem_chain(&issued.certificate_chain_pem) {
                    Ok(chain) if !chain.is_empty() => chain,
                    _ => {
                        return problem(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "internal-error",
                            "issued certificate chain is empty",
                        );
                    }
                };
            match scep::build_cert_rep_success(
                &ca_cert,
                &ca_key,
                &chain[0],
                &request.signer_certificate,
                &request.transaction_id,
                &request.sender_nonce,
            ) {
                Ok(bytes) => response(StatusCode::OK, "application/x-pki-message", bytes),
                Err(error) => problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal-error",
                    error.to_string(),
                ),
            }
        }
    }
}

async fn mdm_response(state: Arc<ApiState>, headers: &HeaderMap, body: &[u8]) -> Response<Body> {
    let verified = match verify_mdm(&state, headers, body).await {
        Ok(verified) => verified,
        Err(response) => return response,
    };
    if let Some(device) = &verified.device {
        let now = Timestamp::now();
        let _ = state
            .depot
            .device_action_complete_pending(
                &verified.tenant,
                &device.id,
                mttx_depot::DevicePlatform::Apple,
                "sync",
                now,
            )
            .await;
        if device.state == AppleDeviceState::Enrolled && device.supervised.is_none() {
            let _ =
                ensure_device_information_queued(&state, &verified.tenant, &device.id, now).await;
        }
    }
    let is_checkin = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/x-apple-aspen-mdm-checkin"));
    if is_checkin {
        let request = match plist::from_bytes::<CheckinRequest>(body) {
            Ok(request) => request,
            Err(error) => {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "invalid-checkin",
                    format!("could not decode check-in request: {error}"),
                );
            }
        };
        return handle_checkin(state, verified, request).await;
    }
    let report = match plist::from_bytes::<CommandResults>(body) {
        Ok(report) => report,
        Err(error) => {
            return problem(
                StatusCode::BAD_REQUEST,
                "invalid-command-result",
                format!("could not decode command result: {error}"),
            );
        }
    };
    handle_command_results(state, verified, report).await
}

async fn handle_checkin(
    state: Arc<ApiState>,
    verified: VerifiedMdm,
    request: CheckinRequest,
) -> Response<Body> {
    let tenant = verified.tenant.clone();
    let now = Timestamp::now();
    match request {
        CheckinRequest::Authenticate(message) => {
            let Some(udid) = message.udid.clone() else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "missing-udid",
                    "Authenticate is missing UDID",
                );
            };
            let new_device_id = format!("apd_{}", ulid::Ulid::generate());
            let device = match state
                .depot
                .apple_device_authenticate(AppleAuthenticateInput {
                    tenant_id: tenant.clone(),
                    new_device_id,
                    udid: udid.clone(),
                    certificate_id: verified.issuance_id.clone(),
                    enrollment_id: message.enrollment_id.clone(),
                    device_name: message.device_name.clone(),
                    model: message.model.clone().or(message.model_name.clone()),
                    model_identifier: message.model.clone(),
                    product_name: message.product_name.clone(),
                    os_version: message.os_version.clone(),
                    build_version: message.build_version.clone(),
                    serial_number: message.serial_number.clone(),
                    now,
                })
                .await
            {
                Ok(device) => device,
                Err(error) => {
                    return problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    );
                }
            };
            if let Err(error) = state
                .depot
                .apple_certificate_bind_device(&tenant, &verified.issuance_id, &device.id)
                .await
            {
                return problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal-error",
                    error.to_string(),
                );
            }
            let facts = device_facts_from_auth(
                message.product_name.as_deref(),
                message.os_version.as_deref(),
                message.model.as_deref().or(message.model_name.as_deref()),
                message.serial_number.as_deref(),
                &udid,
            );
            let _ = state
                .depot
                .apple_device_set_facts(
                    &tenant,
                    &device.id,
                    &serde_json::to_string(&facts).unwrap_or_default(),
                    device.manifest_token.as_ref(),
                    now,
                )
                .await;
            ok()
        }
        CheckinRequest::UserAuthenticate(message) => {
            if verified.device.is_none() {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            }
            if message.digest_response.is_empty() {
                response(
                    StatusCode::OK,
                    "application/xml",
                    EMPTY_DIGEST_CHALLENGE.as_bytes().to_vec(),
                )
            } else {
                ok()
            }
        }
        CheckinRequest::CheckOut(_) => {
            if let Some(device) = verified.device {
                match state
                    .depot
                    .apple_device_checkout(&tenant, &device.id, now)
                    .await
                {
                    Ok(_) => {
                        let _ = state
                            .depot
                            .apple_certificate_revoke_for_device(&tenant, &device.id, now)
                            .await;
                        ok()
                    }
                    Err(error) => problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    ),
                }
            } else {
                problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                )
            }
        }
        CheckinRequest::GetToken(_) => problem(
            StatusCode::BAD_REQUEST,
            "get-token-unsupported",
            "GetToken is not supported by this MDM server",
        ),
        CheckinRequest::TokenUpdate(message) => {
            let Some(device) = verified.device else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            };
            let token = message.token.as_ref().to_vec();
            if let Some(user_id) = message.user_id.clone() {
                match state
                    .depot
                    .apple_user_channel_upsert(NewAppleUserChannel {
                        tenant_id: tenant.clone(),
                        device_id: device.id.clone(),
                        user_id: user_id.clone(),
                        enrollment_id: message
                            .enrollment_id
                            .clone()
                            .or(message.enrollment_user_id.clone()),
                        user_short_name: message.user_short_name.clone(),
                        user_long_name: message.user_long_name.clone(),
                        topic: Some(message.topic.clone()),
                        push_token: Some(token.clone()),
                        push_magic: Some(message.push_magic.clone()),
                        configured: message
                            .awaiting_configuration
                            .map(|value| !value)
                            .unwrap_or(true),
                        now,
                    })
                    .await
                {
                    Ok(channel) => {
                        let state = Arc::clone(&state);
                        let tenant = tenant.clone();
                        tokio::spawn(async move {
                            apple_push::push_user_channel(
                                &state,
                                &tenant,
                                &channel.device_id,
                                &channel.user_id,
                                channel.push_token.as_deref(),
                                channel.push_magic.as_deref(),
                            )
                            .await;
                        });
                        ok()
                    }
                    Err(error) => problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    ),
                }
            } else {
                match state
                    .depot
                    .apple_device_token_update(
                        &tenant,
                        &device.id,
                        AppleTokenUpdateInput {
                            topic: message.topic.clone(),
                            token: token.clone(),
                            push_magic: message.push_magic.clone(),
                            unlock_token: message
                                .unlock_token
                                .as_ref()
                                .map(|data| data.as_ref().to_vec()),
                            awaiting_configuration: message.awaiting_configuration,
                            now,
                        },
                    )
                    .await
                {
                    Ok(Some(updated)) => {
                        if let Err(error) =
                            ensure_device_information_queued(&state, &tenant, &updated.id, now)
                                .await
                        {
                            eprintln!("apple device information queue: {error}");
                        }
                        let state = Arc::clone(&state);
                        let tenant = tenant.clone();
                        tokio::spawn(async move {
                            let _ = apple_push::push_device(&state, &tenant, &updated).await;
                        });
                        ok()
                    }
                    Ok(None) => problem(
                        StatusCode::BAD_REQUEST,
                        "unknown-device",
                        "device is not enrolled",
                    ),
                    Err(error) => problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    ),
                }
            }
        }
        CheckinRequest::DeclarativeManagement(message) => {
            let Some(device) = verified.device else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            };
            declarative_management(&state, &tenant, &device, message, now).await
        }
        CheckinRequest::GetBootstrapToken(_) => {
            let Some(device) = verified.device else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            };
            match device.bootstrap_token {
                Some(bytes) => {
                    let token = BootstrapToken {
                        bootstrap_token: plist::Data::new(bytes),
                    };
                    let mut out = Vec::new();
                    match plist::to_writer_xml(&mut out, &token) {
                        Ok(()) => response(StatusCode::OK, "application/xml", out),
                        Err(error) => problem(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "internal-error",
                            error.to_string(),
                        ),
                    }
                }
                None => ok(),
            }
        }
        CheckinRequest::SetBootstrapToken(message) => {
            let Some(device) = verified.device else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            };
            let token = message
                .bootstrap_token
                .as_ref()
                .map(|data| data.as_ref().to_vec());
            match state
                .depot
                .apple_device_set_bootstrap_token(&tenant, &device.id, token, now)
                .await
            {
                Ok(_) => ok(),
                Err(error) => problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal-error",
                    error.to_string(),
                ),
            }
        }
        CheckinRequest::Unknown(_) => problem(
            StatusCode::BAD_REQUEST,
            "unknown-checkin",
            "unknown check-in message type",
        ),
    }
}

async fn declarative_management(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    message: apple_dm_protocol::CheckinRequestDeclarativeManagement,
    now: Timestamp,
) -> Response<Body> {
    let endpoint = message.endpoint.as_str();
    if message.user_id.is_some() {
        return match endpoint {
            "status" => ok(),
            "tokens" => json_response(
                StatusCode::OK,
                &TokensResponse {
                    sync_tokens: SynchronizationTokens {
                        declarations_token: "unmanageduser".to_owned(),
                        timestamp: now.to_string(),
                    },
                },
            ),
            "declaration-items" => json_response(
                StatusCode::OK,
                &DeclarationItemsResponse {
                    declarations_token: "unmanageduser".to_owned(),
                    declarations: apple_dm_protocol::ManifestDeclarationItems {
                        activations: Vec::new(),
                        assets: Vec::new(),
                        configurations: Vec::new(),
                        management: Vec::new(),
                    },
                },
            ),
            _ => problem(
                StatusCode::NOT_FOUND,
                "not-found",
                "unknown declarative management endpoint",
            ),
        };
    }
    let manifest = match active_manifest_for_device(state, tenant, device).await {
        Ok(Some(manifest)) => manifest,
        Ok(None) => {
            let tenant_name = state
                .depot
                .tenant_get(tenant)
                .await
                .ok()
                .flatten()
                .map(|tenant| tenant.name)
                .unwrap_or_default();
            let facts = facts_from_record(device);
            let origin = state.public_url.clone().unwrap_or_default();
            build_manifest(&Default::default(), &facts, &tenant_name, &origin)
        }
        Err(error) => {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error);
        }
    };
    match endpoint {
        "tokens" => {
            if let Ok(token) = mttx_domain::Sha256::from_hex(&manifest.token) {
                let _ = state
                    .depot
                    .apple_device_set_manifest(tenant, &device.id, &token, now)
                    .await;
            }
            json_response(
                StatusCode::OK,
                &TokensResponse {
                    sync_tokens: SynchronizationTokens {
                        declarations_token: manifest.token.clone(),
                        timestamp: now.to_string(),
                    },
                },
            )
        }
        "declaration-items" => {
            if let Ok(token) = mttx_domain::Sha256::from_hex(&manifest.token) {
                let _ = state
                    .depot
                    .apple_device_set_manifest(tenant, &device.id, &token, now)
                    .await;
            }
            json_response(StatusCode::OK, &manifest.declaration_items())
        }
        "status" => {
            let Some(data) = message.data else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "missing-data",
                    "status report has no data",
                );
            };
            let report: StatusReport = match serde_json::from_slice(data.as_ref()) {
                Ok(report) => report,
                Err(error) => {
                    return problem(
                        StatusCode::BAD_REQUEST,
                        "invalid-status",
                        format!("could not parse status report: {error}"),
                    );
                }
            };
            let existing = facts_from_record(device);
            let facts = facts_from_status_items(&existing, &report.status_items);
            let supervised = supervised_from_status_items(&report.status_items);
            match state
                .depot
                .apple_device_set_facts(
                    tenant,
                    &device.id,
                    &serde_json::to_string(&facts).unwrap_or_default(),
                    device.manifest_token.as_ref(),
                    now,
                )
                .await
            {
                Ok(_) => {
                    if let Some(supervised) = supervised {
                        let _ = state
                            .depot
                            .apple_device_set_supervised(tenant, &device.id, supervised, now)
                            .await;
                    }
                    ok()
                }
                Err(error) => problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal-error",
                    error.to_string(),
                ),
            }
        }
        endpoint if endpoint.starts_with("declaration/") => {
            let rest = endpoint.strip_prefix("declaration/").unwrap_or_default();
            let Some((kind, identifier)) = rest.split_once('/') else {
                return problem(
                    StatusCode::NOT_FOUND,
                    "not-found",
                    "invalid declaration path",
                );
            };
            match manifest.declaration(kind, identifier) {
                Some(declaration) => json_response(StatusCode::OK, &declaration),
                None => problem(StatusCode::NOT_FOUND, "not-found", "declaration not found"),
            }
        }
        _ => problem(
            StatusCode::NOT_FOUND,
            "not-found",
            "unknown declarative management endpoint",
        ),
    }
}

async fn handle_command_results(
    state: Arc<ApiState>,
    verified: VerifiedMdm,
    report: CommandResults,
) -> Response<Body> {
    let tenant = verified.tenant.clone();
    let Some(device) = verified.device else {
        return problem(
            StatusCode::BAD_REQUEST,
            "unknown-device",
            "device is not enrolled",
        );
    };
    let now = Timestamp::now();
    if let Some(supervised) = report
        .query_responses
        .as_ref()
        .and_then(|responses| responses.get("IsSupervised"))
        .and_then(|value| value.as_boolean())
    {
        let _ = state
            .depot
            .apple_device_set_supervised(&tenant, &device.id, supervised, now)
            .await;
    }
    let status = report.status.as_str();
    let not_now = status.eq_ignore_ascii_case("NotNow");
    if let Some(command_uuid) = report.command_uuid.as_deref() {
        // Only accept a result for a command this device was actually sent.
        // Command UUIDs are not secret, so without this check one device could
        // complete or fail another device's command, such as a pending wipe.
        let command = match state.depot.apple_command_list(&tenant, &device.id).await {
            Ok(commands) => commands
                .into_iter()
                .find(|command| command.id == command_uuid && command.delivered_at.is_some()),
            Err(error) => {
                return problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal-error",
                    error.to_string(),
                );
            }
        };
        if let Some(command) = command {
            let result = (!report.error_chain.is_empty())
                .then(|| serde_json::to_string(&report.error_chain).unwrap_or_default());
            let _ = state
                .depot
                .apple_command_complete(&tenant, &command.id, status, result.as_deref(), now)
                .await;
            let terminating = matches!(
                AppleCommandKind::parse(&command.command_type),
                Some(AppleCommandKind::Unenroll | AppleCommandKind::Wipe)
            );
            if status.eq_ignore_ascii_case("Acknowledged") {
                if terminating {
                    let _ = state
                        .depot
                        .apple_device_set_state(
                            &tenant,
                            &device.id,
                            AppleDeviceState::Unenrolled,
                            now,
                        )
                        .await;
                }
            } else if !not_now && terminating && device.state == AppleDeviceState::Unenrolling {
                let next_state = if device.enrolled_at.is_some() {
                    AppleDeviceState::Enrolled
                } else {
                    AppleDeviceState::Enrolling
                };
                let _ = state
                    .depot
                    .apple_device_set_state(&tenant, &device.id, next_state, now)
                    .await;
            }
        }
    }
    // The device is busy, so answer NotNow with an empty response; the
    // command is requeued for a later check-in.
    if not_now {
        return ok();
    }
    let idle = status.eq_ignore_ascii_case("Idle");
    if let Ok(Some(command)) = state
        .depot
        .apple_command_next(&tenant, &device.id, now)
        .await
    {
        let (request_type, data, extra) =
            build_apple_command(&state, &tenant, &device, &command, now).await;
        let output = Command {
            command_uuid: command.id,
            command: CommandCommand {
                request_type,
                data,
                extra,
            },
        };
        return plist_response(&output);
    }
    // A result with nothing left to send ends the session. Answering it with
    // another declaration sync would loop forever.
    if !idle {
        return ok();
    }
    // No queued command: prompt the device to sync declarations.
    let manifest = match active_manifest_for_device(&state, &tenant, &device).await {
        Ok(Some(manifest)) => manifest,
        _ => {
            let tenant_name = state
                .depot
                .tenant_get(&tenant)
                .await
                .ok()
                .flatten()
                .map(|tenant| tenant.name)
                .unwrap_or_default();
            let facts = facts_from_record(&device);
            let origin = state.public_url.clone().unwrap_or_default();
            build_manifest(&Default::default(), &facts, &tenant_name, &origin)
        }
    };
    let payload = serde_json::json!({
        "SyncTokens": {
            "DeclarationsToken": manifest.token,
            "Timestamp": now.to_string(),
        }
    });
    let output = Command {
        command_uuid: format!("cmd_{}", ulid::Ulid::generate()),
        command: CommandCommand {
            request_type: "DeclarativeManagement".to_owned(),
            data: Some(plist::Data::new(
                serde_json::to_vec(&payload).unwrap_or_default(),
            )),
            extra: std::collections::BTreeMap::new(),
        },
    };
    plist_response(&output)
}

fn default_action_type(kind: AppleCommandKind) -> Option<DeviceActionType> {
    Some(match kind {
        AppleCommandKind::Unenroll => DeviceActionType::Unenroll,
        AppleCommandKind::Wipe => DeviceActionType::Wipe,
        AppleCommandKind::Restart => DeviceActionType::Restart,
        AppleCommandKind::Shutdown => DeviceActionType::Shutdown,
        AppleCommandKind::Lock => DeviceActionType::Lock {
            message: None,
            phone_number: None,
        },
        AppleCommandKind::ClearPasscode => DeviceActionType::ClearPasscode,
        AppleCommandKind::EnableLostMode => DeviceActionType::EnableLostMode {
            message: None,
            phone_number: None,
            footnote: None,
        },
        AppleCommandKind::DisableLostMode => DeviceActionType::DisableLostMode,
        AppleCommandKind::PlayLostModeSound => DeviceActionType::PlayLostModeSound,
        AppleCommandKind::Refresh | AppleCommandKind::DeviceInformation => return None,
    })
}

async fn apple_command_action(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    command: &AppleCommandRecord,
    kind: AppleCommandKind,
) -> (DeviceActionType, Option<String>) {
    if let Ok(Some(action)) = state
        .depot
        .device_action_get(tenant, &device.id, &command.id)
        .await
    {
        let action_type = action_from_record(&action)
            .unwrap_or_else(|_| default_action_type(kind).unwrap_or(DeviceActionType::Unenroll));
        let pin = action.encrypted_secret.as_ref().and_then(|secret| {
            state
                .crypto
                .decrypt_bytes(&pin_purpose(&action.id), secret)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
        });
        return (action_type, pin);
    }
    (
        default_action_type(kind).unwrap_or(DeviceActionType::Unenroll),
        None,
    )
}

async fn build_apple_command(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    command: &AppleCommandRecord,
    now: Timestamp,
) -> (
    String,
    Option<plist::Data>,
    std::collections::BTreeMap<String, plist::Value>,
) {
    let mut extra = std::collections::BTreeMap::new();
    let Some(kind) = AppleCommandKind::parse(&command.command_type) else {
        return (
            command.command_type.clone(),
            Some(plist::Data::new(command.payload.as_bytes().to_vec())),
            extra,
        );
    };
    match kind {
        AppleCommandKind::Unenroll => {
            extra.insert(
                "Identifier".to_owned(),
                plist::Value::String("app.mattrax.profile".to_owned()),
            );
            ("RemoveProfile".to_owned(), None, extra)
        }
        AppleCommandKind::Wipe => {
            let (_, pin) = apple_command_action(state, tenant, device, command, kind).await;
            if let Some(pin) = pin {
                extra.insert("PIN".to_owned(), plist::Value::String(pin));
            }
            ("EraseDevice".to_owned(), None, extra)
        }
        AppleCommandKind::Restart => ("RestartDevice".to_owned(), None, extra),
        AppleCommandKind::Shutdown => ("ShutDownDevice".to_owned(), None, extra),
        AppleCommandKind::Lock => {
            let (action_type, pin) =
                apple_command_action(state, tenant, device, command, kind).await;
            if let DeviceActionType::Lock {
                message,
                phone_number,
            } = action_type
            {
                if let Some(message) = message {
                    extra.insert("Message".to_owned(), plist::Value::String(message));
                }
                if let Some(phone_number) = phone_number {
                    extra.insert("PhoneNumber".to_owned(), plist::Value::String(phone_number));
                }
            }
            if let Some(pin) = pin {
                extra.insert("PIN".to_owned(), plist::Value::String(pin));
            }
            ("DeviceLock".to_owned(), None, extra)
        }
        AppleCommandKind::ClearPasscode => {
            extra.insert(
                "UnlockToken".to_owned(),
                plist::Value::Data(device.unlock_token.clone().unwrap_or_default()),
            );
            ("ClearPasscode".to_owned(), None, extra)
        }
        AppleCommandKind::EnableLostMode => {
            let (action_type, _) = apple_command_action(state, tenant, device, command, kind).await;
            if let DeviceActionType::EnableLostMode {
                message,
                phone_number,
                footnote,
            } = action_type
            {
                if let Some(message) = message {
                    extra.insert("Message".to_owned(), plist::Value::String(message));
                }
                if let Some(phone_number) = phone_number {
                    extra.insert("PhoneNumber".to_owned(), plist::Value::String(phone_number));
                }
                if let Some(footnote) = footnote {
                    extra.insert("Footnote".to_owned(), plist::Value::String(footnote));
                }
            }
            ("EnableLostMode".to_owned(), None, extra)
        }
        AppleCommandKind::DisableLostMode => ("DisableLostMode".to_owned(), None, extra),
        AppleCommandKind::PlayLostModeSound => ("PlayLostModeSound".to_owned(), None, extra),
        AppleCommandKind::DeviceInformation => {
            extra.insert(
                "Queries".to_owned(),
                plist::Value::Array(
                    DEVICE_INFORMATION_QUERIES
                        .iter()
                        .map(|query| plist::Value::String((*query).to_owned()))
                        .collect(),
                ),
            );
            ("DeviceInformation".to_owned(), None, extra)
        }
        AppleCommandKind::Refresh => {
            let tokens = match active_manifest_for_device(state, tenant, device).await {
                Ok(Some(manifest)) => manifest.token,
                _ => String::new(),
            };
            let payload = serde_json::json!({
                "SyncTokens": {
                    "DeclarationsToken": tokens,
                    "Timestamp": now.to_string(),
                }
            });
            (
                "DeclarativeManagement".to_owned(),
                Some(plist::Data::new(
                    serde_json::to_vec(&payload).unwrap_or_default(),
                )),
                extra,
            )
        }
    }
}

fn plist_response<T: serde::Serialize>(value: &T) -> Response<Body> {
    let mut out = Vec::new();
    match plist::to_writer_xml(&mut out, value) {
        Ok(()) => response(StatusCode::OK, "application/xml", out),
        Err(error) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            error.to_string(),
        ),
    }
}

async fn asset_response(state: &ApiState, headers: &HeaderMap, policy: &str) -> Response<Body> {
    let verified = match verify_mdm(state, headers, &[]).await {
        Ok(verified) => verified,
        Err(response) => return response,
    };
    let Some(device) = verified.device else {
        return problem(
            StatusCode::BAD_REQUEST,
            "unknown-device",
            "device is not enrolled",
        );
    };
    let manifest = match active_manifest_for_device(state, &verified.tenant, &device).await {
        Ok(Some(manifest)) => manifest,
        Ok(None) => {
            return problem(StatusCode::NOT_FOUND, "not-found", "asset not found");
        }
        Err(error) => {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error);
        }
    };
    let Some(asset) = manifest.asset_by_identifier(policy) else {
        return problem(StatusCode::NOT_FOUND, "not-found", "asset not found");
    };
    let Some(bytes) = state
        .storage
        .get(&asset_key(&verified.tenant, &asset.sha256))
        .await
        .ok()
        .flatten()
    else {
        return problem(
            StatusCode::NOT_FOUND,
            "not-found",
            "asset bytes are missing",
        );
    };
    response(StatusCode::OK, &asset.content_type, bytes)
}
