//! Apple enrollment, profile delivery and SCEP routes.

use super::*;

pub(super) async fn enrollment_for_token(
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
    if enrollment.expires_at <= state.now() {
        return Err(problem(
            StatusCode::GONE,
            "enrollment-expired",
            "enrollment link has expired",
        ));
    }
    Ok(enrollment)
}

pub(super) async fn enrollment_for_scep_token(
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

pub(super) fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name {
            return Some(percent_decode(value, true).unwrap_or_else(|_| value.to_owned()));
        }
    }
    None
}

pub(super) async fn enrollment_config(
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

pub(super) async fn verify_enrollment_code(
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

pub(super) async fn enroll_page_response(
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

pub(super) fn tenant_max_devices(config: &mttx_config_schema::ResolvedConfig) -> Option<u32> {
    config
        .tenant
        .apple
        .as_ref()
        .and_then(|apple| apple.enrollment.as_ref())
        .and_then(|enrollment| enrollment.max_devices)
}

async fn device_limit_reached(
    state: &ApiState,
    enrollment: &mttx_depot::AppleEnrollmentRecord,
    config: &mttx_config_schema::ResolvedConfig,
) -> Result<bool, Response<Body>> {
    if let Some(max) = tenant_max_devices(config) {
        let count = state
            .depot
            .apple_device_count(&enrollment.tenant_id)
            .await
            .map_err(internal_error)?;
        if count >= max {
            return Ok(true);
        }
    }
    if let Some(max) = enrollment.max_devices {
        let count = state
            .depot
            .apple_enrollment_device_count(&enrollment.tenant_id, &enrollment.id)
            .await
            .map_err(internal_error)?;
        if count >= max {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Check the link and the enrollment code.
async fn authorize_enrollment(
    state: &ApiState,
    token: &str,
    query: Option<&str>,
) -> Result<
    (
        mttx_depot::AppleEnrollmentRecord,
        mttx_config_schema::ResolvedConfig,
    ),
    Response<Body>,
> {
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
        return Err(problem(
            StatusCode::FORBIDDEN,
            "invalid-enrollment-code",
            "a valid enrollment code is required",
        ));
    }
    Ok((enrollment, config))
}

async fn apns_topic(state: &ApiState, tenant: &TenantId) -> Result<String, Response<Body>> {
    match apple_push::active_credentials(state, tenant).await {
        Ok(Some(credentials)) => Ok(credentials.topic),
        Ok(None) => Err(problem(
            StatusCode::CONFLICT,
            "missing-apns",
            "Apple management requires an APNs certificate; run `mttx apple apns setup`",
        )),
        Err(error) => Err(problem(StatusCode::CONFLICT, "invalid-apns", error)),
    }
}

async fn tenant_name(state: &ApiState, tenant: &TenantId) -> Result<String, Response<Body>> {
    match state.depot.tenant_get(tenant).await {
        Ok(Some(record)) => Ok(record.name),
        _ => Err(problem(
            StatusCode::NOT_FOUND,
            "tenant-not-found",
            "tenant not found",
        )),
    }
}

async fn signed_profile(state: &ApiState, tenant: &TenantId, plist: &[u8]) -> Response<Body> {
    let (_, ca_cert, ca_key) = match state.apple_pki.current_ca(tenant).await {
        Ok(ca) => ca,
        Err(error) => return internal_error(error),
    };
    let signed = match apple_certs::cms_sign_inline(plist, &ca_cert, &ca_key) {
        Ok(signed) => signed,
        Err(error) => return internal_error(error),
    };
    let mut response = response(StatusCode::OK, "application/x-apple-aspen-config", signed);
    let _ = response.headers_mut().insert(
        http::header::CONTENT_DISPOSITION,
        http::HeaderValue::from_static("attachment; filename=mattrax.mobileconfig"),
    );
    response
}

const PROFILE_SERVICE_CHALLENGE_PURPOSE: &[u8] = b"mattrax apple profile service challenge v1";

fn profile_service_challenge(
    state: &ApiState,
    enrollment_id: &str,
    expires_at: Timestamp,
) -> String {
    let expires = expires_at.unix_timestamp();
    let mac = state.crypto.hmac(
        PROFILE_SERVICE_CHALLENGE_PURPOSE,
        format!("{enrollment_id}:{expires}").as_bytes(),
    );
    format!("{expires}.{}", crypto::SecretCrypto::base64url(&mac))
}

fn profile_service_challenge_valid(
    state: &ApiState,
    enrollment_id: &str,
    challenge: &str,
    now: Timestamp,
) -> bool {
    let Some((expires, mac)) = challenge.split_once('.') else {
        return false;
    };
    let Ok(expires_at) = expires.parse::<i64>() else {
        return false;
    };
    let Ok(mac) = crypto::SecretCrypto::base64url_decode(mac) else {
        return false;
    };
    expires_at > now.unix_timestamp()
        && state.crypto.hmac_verify(
            PROFILE_SERVICE_CHALLENGE_PURPOSE,
            format!("{enrollment_id}:{expires}").as_bytes(),
            &mac,
        )
}

/// The enrollment link's profile: a Profile Service payload that asks the
/// device to post its attributes, signed with its Apple device identity.
pub(super) async fn enroll_profile_response(
    state: &ApiState,
    token: &str,
    query: Option<&str>,
    headers: &HeaderMap,
) -> Response<Body> {
    let (enrollment, _) = match authorize_enrollment(state, token, query).await {
        Ok(authorized) => authorized,
        Err(response) => return response,
    };
    if let Err(response) = apns_topic(state, &enrollment.tenant_id).await {
        return response;
    }
    let organization = match tenant_name(state, &enrollment.tenant_id).await {
        Ok(name) => name,
        Err(response) => return response,
    };
    let code_query = query_param(query, "code")
        .map(|code| format!("?code={}", percent_encode(&code)))
        .unwrap_or_default();
    let base = state.base_url(headers).trim_end_matches('/').to_owned();
    let params = ProfileServiceParams {
        organization,
        url: format!(
            "{base}/enroll/apple/{}/profile{code_query}",
            percent_encode(token)
        ),
        challenge: profile_service_challenge(state, &enrollment.id, state.now().add_minutes(15)),
    };
    match profile_service_plist(&params) {
        Ok(plist) => signed_profile(state, &enrollment.tenant_id, &plist).await,
        Err(error) => internal_error(error),
    }
}

/// The enrollment profile for a device that posted attributes signed with its
/// Apple device identity. Its SCEP challenge only issues a certificate bound
/// to that device's UDID and serial number.
pub(super) async fn enroll_device_response(
    state: &ApiState,
    token: &str,
    query: Option<&str>,
    headers: &HeaderMap,
    body: &[u8],
) -> Response<Body> {
    let (enrollment, config) = match authorize_enrollment(state, token, query).await {
        Ok(authorized) => authorized,
        Err(response) => return response,
    };
    let content = match state.apple_pki.verify_device_attributes(body) {
        Ok(content) => content,
        Err(error) => {
            return problem(
                StatusCode::FORBIDDEN,
                "invalid-device-attributes",
                error.to_string(),
            );
        }
    };
    let attributes = match plist::from_bytes::<ProfileServiceAttributes>(&content) {
        Ok(attributes) => attributes,
        Err(error) => {
            return problem(
                StatusCode::BAD_REQUEST,
                "invalid-device-attributes",
                format!("could not decode device attributes: {error}"),
            );
        }
    };
    let now = state.now();
    if !attributes.challenge.as_deref().is_some_and(|challenge| {
        profile_service_challenge_valid(state, &enrollment.id, challenge, now)
    }) {
        return problem(
            StatusCode::FORBIDDEN,
            "invalid-device-attributes",
            "the device attributes are not for this enrollment link or have expired",
        );
    }
    let (Some(udid), Some(serial_number)) = (
        attributes.udid.filter(|udid| !udid.is_empty()),
        attributes.serial.filter(|serial| !serial.is_empty()),
    ) else {
        return problem(
            StatusCode::BAD_REQUEST,
            "invalid-device-attributes",
            "the device attributes have no UDID or serial number",
        );
    };
    let known = match state
        .depot
        .apple_device_get_by_udid(&enrollment.tenant_id, &udid)
        .await
    {
        Ok(device) => device.is_some(),
        Err(error) => return internal_error(error),
    };
    if !known {
        match device_limit_reached(state, &enrollment, &config).await {
            Ok(false) => {}
            Ok(true) => {
                return problem(
                    StatusCode::FORBIDDEN,
                    "device-limit-reached",
                    "the enrollment link or tenant has reached its Apple device limit",
                );
            }
            Err(response) => return response,
        }
    }
    let topic = match apns_topic(state, &enrollment.tenant_id).await {
        Ok(topic) => topic,
        Err(response) => return response,
    };
    let organization = match tenant_name(state, &enrollment.tenant_id).await {
        Ok(name) => name,
        Err(response) => return response,
    };
    let challenge = crypto::SecretCrypto::base64url(&crypto::random_bytes::<24>());
    if let Err(error) = state
        .depot
        .apple_scep_challenge_create(NewAppleScepChallenge {
            challenge_sha256: crypto::hash_secret(&challenge),
            tenant_id: enrollment.tenant_id.clone(),
            enrollment_id: enrollment.id.clone(),
            udid,
            serial_number,
            expires_at: now.add_minutes(15),
            created_at: now,
        })
        .await
    {
        return internal_error(error);
    }
    let base = state.base_url(headers).trim_end_matches('/').to_owned();
    let params = EnrollmentProfileParams {
        organization,
        server_url: format!("{base}/mdm/apple/mdm"),
        topic,
        scep_url: format!("{base}/mdm/apple/scep/{token}"),
        scep_challenge: challenge,
    };
    match enrollment_profile_plist(&params) {
        Ok(plist) => signed_profile(state, &enrollment.tenant_id, &plist).await,
        Err(error) => internal_error(error),
    }
}

pub(super) async fn scep_response(
    state: &ApiState,
    token: &str,
    query: &str,
    body: &[u8],
) -> Response<Body> {
    let enrollment = match enrollment_for_scep_token(state, token).await {
        Ok(enrollment) => enrollment,
        Err(response) => return response,
    };
    let operation = match scep::parse_operation(query, body) {
        Ok(operation) => operation,
        Err(error) => return problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string()),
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
            let now = state.now();
            let binding = match request.message_type {
                scep::MessageType::PKCSReq => {
                    match scep::csr_challenge_password(&csr)
                        .filter(|challenge| !challenge.is_empty())
                    {
                        Some(challenge) => {
                            let hash = crypto::hash_secret(&challenge);
                            match state.depot.apple_scep_challenge_consume(&hash, now).await {
                                Ok(Some(record))
                                    if record.tenant_id == enrollment.tenant_id
                                        && record.enrollment_id == enrollment.id
                                        && record.consumed_at.is_some() =>
                                {
                                    Some(AppleCertificateBinding {
                                        enrollment_id: record.enrollment_id,
                                        udid: record.udid,
                                        serial_number: record.serial_number,
                                    })
                                }
                                _ => None,
                            }
                        }
                        None => None,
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
                    .ok()
                    .map(|record| record.binding),
                _ => None,
            };
            let Some(binding) = binding else {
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
            };
            let issued = match state
                .apple_pki
                .issue_certificate(&enrollment.tenant_id, &csr, binding)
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
