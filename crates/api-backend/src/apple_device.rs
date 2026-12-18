//! Device-facing Apple MDM routes: enrollment, SCEP, check-in, DDM and assets.

use std::collections::BTreeMap;
use std::sync::Arc;

use apple_dm_protocol::{
    BootstrapToken, CheckinRequest, Command, CommandCommand, CommandResults,
    DeclarationItemsResponse, EMPTY_DIGEST_CHALLENGE, EnrollmentProfileParams, StatusReport,
    SynchronizationTokens, TokensResponse, enrollment_profile_plist,
};
use base64::Engine as _;
use http::{HeaderMap, Response, StatusCode};
use mttx_api::{DeviceActionType, Problem};
use mttx_config_schema::{ResolvedConfig, Text};
use mttx_depot::{
    AppleAuthenticateInput, AppleCommandRecord, AppleDeviceRecord, AppleDeviceState,
    AppleTokenUpdateInput, NewAppleCommand, NewAppleScepChallenge, NewAppleUserChannel,
};
use mttx_domain::{DeploymentVersion, SecretRef, Sha256, TenantId, Timestamp};
use ruse::{Body, Endpoint, ErasedEndpoint, Input, Responses, status};
use serde::{Deserialize, Serialize};

use crate::apple_deploy::{
    active_manifest_for_device, asset_key, build_manifest, device_facts_from_auth,
    facts_from_record, facts_from_status_items, supervised_from_status_items,
};
use crate::apple_push;
use crate::crypto;
use crate::device_actions::{
    AppleCommandKind, action_from_record, apple_reenroll_state, parse_action_kind, pin_purpose,
};
use crate::http_util::{
    finish, json_response, ok_empty, percent_decode, percent_encode, text_response, with_state,
};
use crate::state::ApiState;

#[derive(Deserialize, specta::Type)]
struct EnrollTokenPath {
    token: String,
}

#[derive(Deserialize, specta::Type)]
struct AssetPath {
    policy: String,
}

type ApiResult = Result<Response<Body>, Response<Body>>;

fn problem(status: StatusCode, code: &str, detail: impl Into<String>) -> Response<Body> {
    json_response(status, &Problem::new(status, code, detail))
}

fn bad_request(code: &str, detail: impl Into<String>) -> Response<Body> {
    problem(StatusCode::BAD_REQUEST, code, detail)
}
fn forbidden(code: &str, detail: impl Into<String>) -> Response<Body> {
    problem(StatusCode::FORBIDDEN, code, detail)
}
fn conflict(code: &str, detail: impl Into<String>) -> Response<Body> {
    problem(StatusCode::CONFLICT, code, detail)
}
fn gone(code: &str, detail: impl Into<String>) -> Response<Body> {
    problem(StatusCode::GONE, code, detail)
}
fn not_found(code: &str, detail: impl Into<String>) -> Response<Body> {
    problem(StatusCode::NOT_FOUND, code, detail)
}
fn internal(error: impl std::fmt::Display) -> Response<Body> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

fn unknown_device() -> Response<Body> {
    bad_request("unknown-device", "device is not enrolled")
}

fn require_device(device: Option<AppleDeviceRecord>) -> Result<AppleDeviceRecord, Response<Body>> {
    device.ok_or_else(unknown_device)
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
        return Err(bad_request(
            "missing-signature",
            "missing Mdm-Signature header",
        ));
    };
    let encoded = header
        .to_str()
        .map_err(|_| bad_request("invalid-signature", "invalid Mdm-Signature header"))?;
    let signature = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|_| bad_request("invalid-signature", "Mdm-Signature is not valid base64"))?;
    let certificate = apple_certs::cms_verify_detached(&signature, body)
        .map_err(|error| bad_request("invalid-signature", error.to_string()))?;
    let now = Timestamp::now();
    let issuance = state
        .depot
        .apple_certificate_find_by_serial(&certificate.serial())
        .await
        .map_err(internal)?
        .ok_or_else(|| bad_request("unknown-certificate", "certificate has no issuance record"))?;
    state
        .apple_pki
        .verify_issued_certificate(&issuance.tenant_id, certificate.to_der(), now)
        .await
        .map_err(|error| bad_request("invalid-certificate", error.to_string()))?;
    let device = state
        .depot
        .apple_device_get_by_certificate(&issuance.id)
        .await
        .map_err(internal)?;
    Ok(VerifiedMdm {
        tenant: issuance.tenant_id.clone(),
        issuance_id: issuance.id,
        device,
    })
}

pub fn routes(state: Arc<ApiState>) -> Vec<ErasedEndpoint> {
    type Raw = ruse::Response<status::Code<200>, Body>;
    let enroll_page =
        Endpoint::<Input<EnrollTokenPath>, Raw>::get("appleEnrollPage", "/enroll/apple/:token")
            .handle(with_state!(Arc::clone(&state), |state, req| {
                Ok::<_, ruse::Errors<()>>(Responses::raw(finish(
                    enroll_page_response(&state, &req.path.token, req.raw().uri.query()).await,
                )))
            }));
    let enroll_profile = Endpoint::<Input<EnrollTokenPath>, Raw>::get(
        "appleEnrollProfile",
        "/enroll/apple/:token/profile",
    )
    .handle(with_state!(Arc::clone(&state), |state, req| {
        Ok::<_, ruse::Errors<()>>(Responses::raw(finish(
            enroll_profile_response(
                &state,
                &req.path.token,
                req.raw().uri.query(),
                &req.raw().headers,
            )
            .await,
        )))
    }));
    let scep_get =
        Endpoint::<Input<EnrollTokenPath>, Raw>::get("appleScepGet", "/mdm/apple/scep/:token")
            .handle(with_state!(Arc::clone(&state), |state, req| {
                let query = req.raw().uri.query().unwrap_or("");
                Ok::<_, ruse::Errors<()>>(Responses::raw(finish(
                    scep_response(&state, &req.path.token, query, &[]).await,
                )))
            }));
    let scep_post = Endpoint::<Input<EnrollTokenPath, (), (), Body>, Raw>::post(
        "appleScepPost",
        "/mdm/apple/scep/:token",
    )
    .handle(with_state!(Arc::clone(&state), |state, req| {
        let query = req.raw().uri.query().unwrap_or("").to_owned();
        let body = req.payload.collect().await.unwrap_or_default();
        Ok::<_, ruse::Errors<()>>(Responses::raw(finish(
            scep_response(&state, &req.path.token, &query, &body).await,
        )))
    }));
    let mdm_get = Endpoint::<Input, Raw>::get("appleMdmGet", "/mdm/apple/mdm").handle(with_state!(
        Arc::clone(&state),
        |state, req| {
            let headers = req.raw().headers.clone();
            Ok::<_, ruse::Errors<()>>(Responses::raw(finish(
                mdm_response(state, &headers, &[]).await,
            )))
        }
    ));
    let mdm_post = Endpoint::<Input<(), (), (), Body>, Raw>::post("appleMdmPost", "/mdm/apple/mdm")
        .handle(with_state!(Arc::clone(&state), |state, req| {
            let headers = req.raw().headers.clone();
            let body = req.payload.collect().await.unwrap_or_default();
            Ok::<_, ruse::Errors<()>>(Responses::raw(finish(
                mdm_response(state, &headers, &body).await,
            )))
        }));
    let mdm_put = Endpoint::<Input<(), (), (), Body>, Raw>::put("appleMdmPut", "/mdm/apple/mdm")
        .handle(with_state!(Arc::clone(&state), |state, req| {
            let headers = req.raw().headers.clone();
            let body = req.payload.collect().await.unwrap_or_default();
            Ok::<_, ruse::Errors<()>>(Responses::raw(finish(
                mdm_response(state, &headers, &body).await,
            )))
        }));
    let asset = Endpoint::<Input<AssetPath>, Raw>::get("appleAsset", "/mdm/apple/assets/:policy")
        .handle(with_state!(state, |state, req| {
            let headers = req.raw().headers.clone();
            Ok::<_, ruse::Errors<()>>(Responses::raw(finish(
                asset_response(&state, &headers, &req.path.policy).await,
            )))
        }));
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
    let Some(enrollment) = state
        .depot
        .apple_enrollment_get_by_token(&crypto::hash_secret(token))
        .await
        .map_err(internal)?
    else {
        return Err(not_found(
            "enrollment-not-found",
            "enrollment link not found",
        ));
    };
    if enrollment.expires_at <= Timestamp::now() {
        return Err(gone("enrollment-expired", "enrollment link has expired"));
    }
    Ok(enrollment)
}

async fn enrollment_for_scep_token(
    state: &ApiState,
    token: &str,
) -> Result<mttx_depot::AppleEnrollmentRecord, Response<Body>> {
    state
        .depot
        .apple_enrollment_get_by_token(&crypto::hash_secret(token))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("enrollment-not-found", "SCEP enrollment link not found"))
}

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name {
            return Some(percent_decode(value, true).unwrap_or_else(|_| value.to_owned()));
        }
    }
    None
}

async fn enrollment_config(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<(ResolvedConfig, DeploymentVersion), Response<Body>> {
    let record = state
        .depot
        .tenant_get(tenant)
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("tenant-not-found", "tenant not found"))?;
    let Some(version) = record.active_deployment else {
        return Err(not_found(
            "no-deployment",
            "tenant has no active deployment",
        ));
    };
    let Some(config) = state
        .active_config(tenant, version)
        .await
        .map_err(internal)?
    else {
        return Err(not_found("no-deployment", "tenant configuration not found"));
    };
    Ok((config, version))
}

fn apple_enrollment(config: &ResolvedConfig) -> Option<&mttx_config_schema::AppleEnrollment> {
    config
        .tenant
        .apple
        .as_ref()
        .and_then(|apple| apple.enrollment.as_ref())
}

async fn verify_enrollment_code(
    state: &ApiState,
    tenant: &TenantId,
    version: DeploymentVersion,
    config: &ResolvedConfig,
    code: Option<&str>,
) -> Result<bool, Response<Body>> {
    let Some(enrollment) = apple_enrollment(config) else {
        return Err(forbidden(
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
        Text::Plain(value) => value.clone(),
        Text::Secret {
            name,
            version: secret_version,
        } => {
            let reference = SecretRef {
                name: name.clone(),
                version: *secret_version,
            };
            let secrets = crate::deployment_secrets::load_secret_map(state, tenant, version)
                .await
                .map_err(internal)?;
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

async fn enroll_page_response(state: &ApiState, token: &str, query: Option<&str>) -> ApiResult {
    let enrollment = enrollment_for_token(state, token).await?;
    let (config, version) = enrollment_config(state, &enrollment.tenant_id).await?;
    let provided_code = query_param(query, "code");
    let code_ok = verify_enrollment_code(
        state,
        &enrollment.tenant_id,
        version,
        &config,
        provided_code.as_deref(),
    )
    .await?;
    let code_required = apple_enrollment(&config)
        .and_then(|enrollment| enrollment.code.as_ref())
        .is_some();
    let title = html_escape(&config.tenant.name);
    let head = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{title} - Apple Enrollment</title></head><body><h1>{title}</h1>"
    );
    let body = if code_required && !code_ok {
        format!(
            "{head}<p>Enter the enrollment code to download the Apple enrollment profile.</p><form method=\"get\"><label>Code <input name=\"code\" autocomplete=\"off\"></label><button type=\"submit\">Continue</button></form></body></html>"
        )
    } else {
        let code_query = provided_code
            .as_deref()
            .map(|code| format!("?code={}", percent_encode(code)))
            .unwrap_or_default();
        format!(
            "{head}<p>Download and install the enrollment profile on your Apple device.</p><p><a href=\"/enroll/apple/{}/profile{code_query}\">Download enrollment profile</a></p></body></html>",
            percent_encode(token)
        )
    };
    Ok(text_response(
        StatusCode::OK,
        "text/html; charset=utf-8",
        body.into_bytes(),
    ))
}

async fn enroll_profile_response(
    state: &ApiState,
    token: &str,
    query: Option<&str>,
    headers: &HeaderMap,
) -> ApiResult {
    let enrollment = enrollment_for_token(state, token).await?;
    let (config, version) = enrollment_config(state, &enrollment.tenant_id).await?;
    let provided_code = query_param(query, "code");
    if !verify_enrollment_code(
        state,
        &enrollment.tenant_id,
        version,
        &config,
        provided_code.as_deref(),
    )
    .await?
    {
        return Err(forbidden(
            "invalid-enrollment-code",
            "a valid enrollment code is required",
        ));
    }
    let max_devices = enrollment
        .max_devices
        .or_else(|| apple_enrollment(&config).and_then(|enrollment| enrollment.max_devices));
    if let Some(max) = max_devices {
        let count = state
            .depot
            .apple_device_count(&enrollment.tenant_id)
            .await
            .map_err(internal)?;
        if count >= max {
            return Err(forbidden(
                "device-limit-reached",
                "the tenant has reached its Apple device limit",
            ));
        }
    }
    let Some(credentials) = apple_push::active_credentials(state, &enrollment.tenant_id)
        .await
        .map_err(|error| conflict("invalid-apns", error))?
    else {
        return Err(conflict(
            "missing-apns",
            "Apple management requires an APNs certificate; run `mttx apple apns setup`",
        ));
    };
    let Some(tenant_record) = state
        .depot
        .tenant_get(&enrollment.tenant_id)
        .await
        .ok()
        .flatten()
    else {
        return Err(not_found("tenant-not-found", "tenant not found"));
    };
    let challenge = crypto::SecretCrypto::base64url(&crypto::random_bytes::<24>());
    let now = Timestamp::now();
    state
        .depot
        .apple_scep_challenge_create(NewAppleScepChallenge {
            challenge_sha256: crypto::hash_secret(&challenge),
            tenant_id: enrollment.tenant_id.clone(),
            enrollment_id: enrollment.id.clone(),
            expires_at: now.add_minutes(15),
            created_at: now,
        })
        .await
        .map_err(internal)?;
    let base = state.base_url(headers).trim_end_matches('/').to_owned();
    let params = EnrollmentProfileParams {
        organization: tenant_record.name,
        server_url: format!("{base}/mdm/apple/mdm"),
        topic: credentials.topic,
        scep_url: format!("{base}/mdm/apple/scep/{token}"),
        scep_challenge: challenge,
    };
    let plist = enrollment_profile_plist(&params).map_err(internal)?;
    let (_, ca_cert, ca_key) = state
        .apple_pki
        .current_ca(&enrollment.tenant_id)
        .await
        .map_err(internal)?;
    let signed = apple_certs::cms_sign_inline(&plist, &ca_cert, &ca_key).map_err(internal)?;
    let mut response = text_response(StatusCode::OK, "application/x-apple-aspen-config", signed);
    let _ = response.headers_mut().insert(
        http::header::CONTENT_DISPOSITION,
        http::HeaderValue::from_static("attachment; filename=mattrax.mobileconfig"),
    );
    Ok(response)
}

async fn scep_response(state: &ApiState, token: &str, query: &str, body: &[u8]) -> ApiResult {
    let enrollment = enrollment_for_scep_token(state, token).await?;
    let operation = scep::parse_operation(query, body)
        .map_err(|error| bad_request("invalid-scep", error.to_string()))?;
    let (_, ca_cert, ca_key) = state
        .apple_pki
        .current_ca(&enrollment.tenant_id)
        .await
        .map_err(internal)?;
    match operation {
        scep::Operation::GetCACert => {
            let (content_type, bytes) = scep::cacert_response(&ca_cert);
            Ok(text_response(StatusCode::OK, content_type, bytes))
        }
        scep::Operation::GetCACaps => Ok(text_response(
            StatusCode::OK,
            "text/plain",
            scep::cacaps().to_vec(),
        )),
        scep::Operation::GetNextCACert => {
            let (content_type, bytes) = scep::next_cacert_response(&ca_cert);
            Ok(text_response(StatusCode::OK, content_type, bytes))
        }
        scep::Operation::PkiOperation { body } => {
            let request = scep::parse_request(&body)
                .map_err(|error| bad_request("invalid-scep", error.to_string()))?;
            let csr = scep::decrypt_csr(&request, &ca_cert, &ca_key)
                .map_err(|error| bad_request("invalid-scep", error.to_string()))?;
            let now = Timestamp::now();
            let authorized = match request.message_type {
                scep::MessageType::PKCSReq => match scep::csr_challenge_password(&csr) {
                    Some(challenge) if !challenge.is_empty() => {
                        match state
                            .depot
                            .apple_scep_challenge_consume(&crypto::hash_secret(&challenge), now)
                            .await
                        {
                            Ok(Some(record)) => {
                                record.tenant_id == enrollment.tenant_id
                                    && record.enrollment_id == enrollment.id
                                    && record.consumed_at.is_some()
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                },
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
                let failure = scep::build_cert_rep_failure(
                    &ca_cert,
                    &ca_key,
                    &request.signer_certificate,
                    &request.transaction_id,
                    &request.sender_nonce,
                    "2",
                );
                return match failure {
                    Ok(bytes) => Ok(text_response(
                        StatusCode::OK,
                        "application/x-pki-message",
                        bytes,
                    )),
                    Err(error) => Err(bad_request("invalid-scep", error.to_string())),
                };
            }
            let issued = state
                .apple_pki
                .issue_certificate(&enrollment.tenant_id, &csr)
                .await
                .map_err(internal)?;
            let chain =
                match apple_certs::Certificate::parse_pem_chain(&issued.certificate_chain_pem) {
                    Ok(chain) if !chain.is_empty() => chain,
                    _ => {
                        return Err(problem(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "internal-error",
                            "issued certificate chain is empty",
                        ));
                    }
                };
            scep::build_cert_rep_success(
                &ca_cert,
                &ca_key,
                &chain[0],
                &request.signer_certificate,
                &request.transaction_id,
                &request.sender_nonce,
            )
            .map(|bytes| text_response(StatusCode::OK, "application/x-pki-message", bytes))
            .map_err(internal)
        }
    }
}

async fn mdm_response(state: Arc<ApiState>, headers: &HeaderMap, body: &[u8]) -> ApiResult {
    let verified = verify_mdm(&state, headers, body).await?;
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
        let request = plist::from_bytes::<CheckinRequest>(body).map_err(|error| {
            bad_request(
                "invalid-checkin",
                format!("could not decode check-in request: {error}"),
            )
        })?;
        return handle_checkin(state, verified, request).await;
    }
    let report = plist::from_bytes::<CommandResults>(body).map_err(|error| {
        bad_request(
            "invalid-command-result",
            format!("could not decode command result: {error}"),
        )
    })?;
    handle_command_results(state, verified, report).await
}

async fn handle_checkin(
    state: Arc<ApiState>,
    verified: VerifiedMdm,
    request: CheckinRequest,
) -> ApiResult {
    let tenant = verified.tenant.clone();
    let now = Timestamp::now();
    match request {
        CheckinRequest::Authenticate(message) => {
            let Some(udid) = message.udid.clone() else {
                return Err(bad_request("missing-udid", "Authenticate is missing UDID"));
            };
            let device = state
                .depot
                .apple_device_authenticate(AppleAuthenticateInput {
                    tenant_id: tenant.clone(),
                    new_device_id: format!("apd_{}", ulid::Ulid::generate()),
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
                .map_err(internal)?;
            state
                .depot
                .apple_certificate_bind_device(&tenant, &verified.issuance_id, &device.id)
                .await
                .map_err(internal)?;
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
            Ok(ok_empty())
        }
        CheckinRequest::UserAuthenticate(message) => {
            require_device(verified.device)?;
            if message.digest_response.is_empty() {
                Ok(text_response(
                    StatusCode::OK,
                    "application/xml",
                    EMPTY_DIGEST_CHALLENGE.as_bytes().to_vec(),
                ))
            } else {
                Ok(ok_empty())
            }
        }
        CheckinRequest::CheckOut(_) => {
            let device = require_device(verified.device)?;
            state
                .depot
                .apple_device_checkout(&tenant, &device.id, now)
                .await
                .map_err(internal)?;
            let _ = state
                .depot
                .apple_certificate_revoke_for_device(&tenant, &device.id, now)
                .await;
            Ok(ok_empty())
        }
        CheckinRequest::GetToken(_) => Err(bad_request(
            "get-token-unsupported",
            "GetToken is not supported by this MDM server",
        )),
        CheckinRequest::TokenUpdate(message) => {
            let device = require_device(verified.device)?;
            let token = message.token.as_ref().to_vec();
            if let Some(user_id) = message.user_id.clone() {
                let channel = state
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
                    .map_err(internal)?;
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
                return Ok(ok_empty());
            }
            match state
                .depot
                .apple_device_token_update(
                    &tenant,
                    &device.id,
                    AppleTokenUpdateInput {
                        topic: message.topic.clone(),
                        token,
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
                .map_err(internal)?
            {
                Some(updated) => {
                    if let Err(error) =
                        ensure_device_information_queued(&state, &tenant, &updated.id, now).await
                    {
                        eprintln!("apple device information queue: {error}");
                    }
                    let state = Arc::clone(&state);
                    let tenant = tenant.clone();
                    tokio::spawn(async move {
                        let _ = apple_push::push_device(&state, &tenant, &updated).await;
                    });
                    Ok(ok_empty())
                }
                None => Err(unknown_device()),
            }
        }
        CheckinRequest::DeclarativeManagement(message) => {
            let device = require_device(verified.device)?;
            declarative_management(&state, &tenant, &device, message, now).await
        }
        CheckinRequest::GetBootstrapToken(_) => {
            let device = require_device(verified.device)?;
            match device.bootstrap_token {
                Some(bytes) => {
                    let token = BootstrapToken {
                        bootstrap_token: plist::Data::new(bytes),
                    };
                    let mut out = Vec::new();
                    plist::to_writer_xml(&mut out, &token).map_err(internal)?;
                    Ok(text_response(StatusCode::OK, "application/xml", out))
                }
                None => Ok(ok_empty()),
            }
        }
        CheckinRequest::SetBootstrapToken(message) => {
            let device = require_device(verified.device)?;
            let token = message
                .bootstrap_token
                .as_ref()
                .map(|data| data.as_ref().to_vec());
            state
                .depot
                .apple_device_set_bootstrap_token(&tenant, &device.id, token, now)
                .await
                .map_err(internal)?;
            Ok(ok_empty())
        }
        CheckinRequest::Unknown(_) => Err(bad_request(
            "unknown-checkin",
            "unknown check-in message type",
        )),
    }
}

async fn fallback_manifest(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
) -> crate::apple_deploy::BuiltManifest {
    let tenant_name = state
        .depot
        .tenant_get(tenant)
        .await
        .ok()
        .flatten()
        .map(|tenant| tenant.name)
        .unwrap_or_default();
    let facts = facts_from_record(device);
    build_manifest(
        &Default::default(),
        &facts,
        &tenant_name,
        &state.public_url.clone().unwrap_or_default(),
    )
}

async fn declarative_management(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    message: apple_dm_protocol::CheckinRequestDeclarativeManagement,
    now: Timestamp,
) -> ApiResult {
    let endpoint = message.endpoint.as_str();
    if message.user_id.is_some() {
        return match endpoint {
            "status" => Ok(ok_empty()),
            "tokens" => Ok(json_response(
                StatusCode::OK,
                &TokensResponse {
                    sync_tokens: SynchronizationTokens {
                        declarations_token: "unmanageduser".to_owned(),
                        timestamp: now.to_string(),
                    },
                },
            )),
            "declaration-items" => Ok(json_response(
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
            )),
            _ => Err(not_found(
                "not-found",
                "unknown declarative management endpoint",
            )),
        };
    }
    let manifest = match active_manifest_for_device(state, tenant, device).await {
        Ok(Some(manifest)) => manifest,
        Ok(None) => fallback_manifest(state, tenant, device).await,
        Err(error) => return Err(internal(error)),
    };
    match endpoint {
        "tokens" => {
            if let Ok(token) = Sha256::from_hex(&manifest.token) {
                let _ = state
                    .depot
                    .apple_device_set_manifest(tenant, &device.id, &token, now)
                    .await;
            }
            Ok(json_response(
                StatusCode::OK,
                &TokensResponse {
                    sync_tokens: SynchronizationTokens {
                        declarations_token: manifest.token.clone(),
                        timestamp: now.to_string(),
                    },
                },
            ))
        }
        "declaration-items" => {
            if let Ok(token) = Sha256::from_hex(&manifest.token) {
                let _ = state
                    .depot
                    .apple_device_set_manifest(tenant, &device.id, &token, now)
                    .await;
            }
            Ok(json_response(StatusCode::OK, &manifest.declaration_items()))
        }
        "status" => {
            let Some(data) = message.data else {
                return Err(bad_request("missing-data", "status report has no data"));
            };
            let report: StatusReport = serde_json::from_slice(data.as_ref()).map_err(|error| {
                bad_request(
                    "invalid-status",
                    format!("could not parse status report: {error}"),
                )
            })?;
            let existing = facts_from_record(device);
            let facts = facts_from_status_items(&existing, &report.status_items);
            state
                .depot
                .apple_device_set_facts(
                    tenant,
                    &device.id,
                    &serde_json::to_string(&facts).unwrap_or_default(),
                    device.manifest_token.as_ref(),
                    now,
                )
                .await
                .map_err(internal)?;
            if let Some(supervised) = supervised_from_status_items(&report.status_items) {
                let _ = state
                    .depot
                    .apple_device_set_supervised(tenant, &device.id, supervised, now)
                    .await;
            }
            Ok(ok_empty())
        }
        endpoint if endpoint.starts_with("declaration/") => {
            let rest = endpoint.strip_prefix("declaration/").unwrap_or_default();
            let Some((kind, identifier)) = rest.split_once('/') else {
                return Err(not_found("not-found", "invalid declaration path"));
            };
            match manifest.declaration(kind, identifier) {
                Some(declaration) => Ok(json_response(StatusCode::OK, &declaration)),
                None => Err(not_found("not-found", "declaration not found")),
            }
        }
        _ => Err(not_found(
            "not-found",
            "unknown declarative management endpoint",
        )),
    }
}

async fn handle_command_results(
    state: Arc<ApiState>,
    verified: VerifiedMdm,
    report: CommandResults,
) -> ApiResult {
    let tenant = verified.tenant.clone();
    let device = require_device(verified.device)?;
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
    let mut deferred_command_uuid = None;
    if let Some(command_uuid) = report.command_uuid.clone() {
        let result = serde_json::to_string(&report.error_chain).unwrap_or_default();
        let _ = state
            .depot
            .apple_command_complete(&tenant, &command_uuid, status, Some(&result), now)
            .await;
        if not_now {
            deferred_command_uuid = Some(command_uuid.clone());
        }
        let mut terminating = false;
        if let Ok(Some(action)) = state
            .depot
            .device_action_get(&tenant, &device.id, &command_uuid)
            .await
        {
            terminating = matches!(
                parse_action_kind(&action.action_type),
                Some(mttx_api::DeviceActionKind::Unenroll | mttx_api::DeviceActionKind::Wipe)
            );
        } else if let Ok(commands) = state.depot.apple_command_list(&tenant, &device.id).await
            && let Some(command) = commands
                .into_iter()
                .find(|command| command.id == command_uuid)
        {
            terminating = matches!(
                AppleCommandKind::parse(&command.command_type),
                Some(AppleCommandKind::Unenroll | AppleCommandKind::Wipe)
            );
        }
        if status.eq_ignore_ascii_case("Acknowledged") {
            if terminating {
                let _ = state
                    .depot
                    .apple_device_set_state(&tenant, &device.id, AppleDeviceState::Unenrolled, now)
                    .await;
            }
        } else if !not_now && terminating && device.state == AppleDeviceState::Unenrolling {
            let next = apple_reenroll_state(device.enrolled_at);
            let _ = state
                .depot
                .apple_device_set_state(&tenant, &device.id, next, now)
                .await;
        }
    }
    // A NotNow command is requeued for a later check-in, not sent again in this response.
    if !status.eq_ignore_ascii_case("Idle") || deferred_command_uuid.is_some() {
        return Ok(ok_empty());
    }
    if let Ok(Some(command)) = state
        .depot
        .apple_command_next(&tenant, &device.id, now)
        .await
    {
        let (request_type, data, extra) =
            build_apple_command(&state, &tenant, &device, &command, now).await;
        return Ok(plist_response(&Command {
            command_uuid: command.id,
            command: CommandCommand {
                request_type,
                data,
                extra,
            },
        }));
    }
    // No queued command: prompt the device to sync declarations.
    let manifest = match active_manifest_for_device(&state, &tenant, &device).await {
        Ok(Some(manifest)) => manifest,
        _ => fallback_manifest(&state, &tenant, &device).await,
    };
    let payload = serde_json::json!({
        "SyncTokens": { "DeclarationsToken": manifest.token, "Timestamp": now.to_string() }
    });
    Ok(plist_response(&Command {
        command_uuid: format!("cmd_{}", ulid::Ulid::generate()),
        command: CommandCommand {
            request_type: "DeclarativeManagement".to_owned(),
            data: Some(plist::Data::new(
                serde_json::to_vec(&payload).unwrap_or_default(),
            )),
            extra: BTreeMap::new(),
        },
    }))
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

fn insert_string(extra: &mut BTreeMap<String, plist::Value>, key: &str, value: Option<String>) {
    if let Some(value) = value {
        extra.insert(key.to_owned(), plist::Value::String(value));
    }
}

fn insert_pin(extra: &mut BTreeMap<String, plist::Value>, pin: Option<String>) {
    insert_string(extra, "PIN", pin);
}

async fn build_apple_command(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    command: &AppleCommandRecord,
    now: Timestamp,
) -> (String, Option<plist::Data>, BTreeMap<String, plist::Value>) {
    let mut extra = BTreeMap::new();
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
            insert_pin(&mut extra, pin);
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
                insert_string(&mut extra, "Message", message);
                insert_string(&mut extra, "PhoneNumber", phone_number);
            }
            insert_pin(&mut extra, pin);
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
                insert_string(&mut extra, "Message", message);
                insert_string(&mut extra, "PhoneNumber", phone_number);
                insert_string(&mut extra, "Footnote", footnote);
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
                "SyncTokens": { "DeclarationsToken": tokens, "Timestamp": now.to_string() }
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

fn plist_response<T: Serialize>(value: &T) -> Response<Body> {
    let mut out = Vec::new();
    match plist::to_writer_xml(&mut out, value) {
        Ok(()) => text_response(StatusCode::OK, "application/xml", out),
        Err(error) => internal(error),
    }
}

async fn asset_response(state: &ApiState, headers: &HeaderMap, policy: &str) -> ApiResult {
    let verified = verify_mdm(state, headers, &[]).await?;
    let device = require_device(verified.device)?;
    let manifest = match active_manifest_for_device(state, &verified.tenant, &device).await {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Err(not_found("not-found", "asset not found")),
        Err(error) => return Err(internal(error)),
    };
    let Some(asset) = manifest.asset_by_identifier(policy) else {
        return Err(not_found("not-found", "asset not found"));
    };
    let Some(bytes) = state
        .storage
        .get(&asset_key(&verified.tenant, &asset.sha256))
        .await
        .ok()
        .flatten()
    else {
        return Err(not_found("not-found", "asset bytes are missing"));
    };
    Ok(text_response(StatusCode::OK, &asset.content_type, bytes))
}
