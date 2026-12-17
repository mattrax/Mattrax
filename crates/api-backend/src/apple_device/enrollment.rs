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
            return Some(percent_decode(value).unwrap_or_else(|| value.to_owned()));
        }
    }
    None
}

pub(super) fn percent_decode(input: &str) -> Option<String> {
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

pub(super) async fn enroll_profile_response(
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
    let credentials =
        match apple_push::credentials_from_config(state, &enrollment.tenant_id, version, &config)
            .await
        {
            Ok(Some(credentials)) => credentials,
            Ok(None) => {
                return problem(
                    StatusCode::CONFLICT,
                    "missing-apns",
                    "Apple management requires a valid APNs certificate in the active deployment",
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
    let challenge = crypto::SecretCrypto::base64url(&crypto::random_bytes::<24>());
    let challenge_hash = crypto::hash_secret(&challenge);
    let now = state.now();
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
            let now = state.now();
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
                scep::MessageType::RenewalReq => {
                    match state
                        .apple_pki
                        .verify_issued_certificate(
                            &enrollment.tenant_id,
                            request.signer_certificate.to_der(),
                            now,
                        )
                        .await
                    {
                        Ok(_) => true,
                        Err(_) => false,
                    }
                }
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
