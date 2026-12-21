//! Android enrollment session routes.

use super::*;

pub(super) async fn enroll_start(state: &ApiState, body: &[u8]) -> ApiResult {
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
    if !crypto::constant_time_eq(csr.as_bytes(), request.csr_public_key_sha256.as_bytes()) {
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
            let now = state.now();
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
            let now = state.now();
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
            let authorization_url =
                format!("{}/enroll/{}", public.trim_end_matches('/'), session_id,);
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

pub(super) fn verify_csr(csr_der: &[u8]) -> Result<Option<String>, Response<RespBody>> {
    let der = csr_der.to_vec().into();
    if rcgen::CertificateSigningRequestParams::from_der(&der).is_err() {
        return Ok(None);
    }
    match crate::pki::csr_spki_pin(csr_der) {
        Ok(pin) => Ok(Some(pin)),
        Err(error) => Err(bad_request("invalid-csr", error.to_string())),
    }
}

pub(super) async fn store_csr(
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

pub(super) async fn load_csr(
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

pub(super) fn verify_pkce(session: &mttx_depot::EnrollmentSessionRecord, verifier: &str) -> bool {
    if verifier.is_empty() || verifier.len() > 256 {
        return false;
    }
    let digest = sha256_digest(verifier.as_bytes());
    crypto::constant_time_eq(
        crypto::SecretCrypto::base64url(&digest).as_bytes(),
        session.pkce_challenge.as_bytes(),
    )
}

pub(super) fn sha256_digest(data: &[u8]) -> [u8; 32] {
    use sha2::Digest as _;
    sha2::Sha256::digest(data).into()
}

pub(super) async fn enrollment_response(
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

pub(super) async fn enroll_complete(state: &ApiState, raw_id: &str, body: &[u8]) -> ApiResult {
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
    let now = state.now();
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
        EnrollmentCompleteOutcome::TokenConsumed => Err(problem(
            StatusCode::GONE,
            "enrollment-token-expired",
            "the enrollment token was already used to enroll another device",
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
