//! Android enrollment session routes.

use super::*;

async fn server_key(state: &ApiState) -> Result<(String, String), Response<RespBody>> {
    let info = state.management_key.info().await.map_err(internal_error)?;
    Ok((info.key_id, info.public_key_spki_b64))
}

fn verify_proof(
    public_key_spki_b64: &str,
    transcript: &[u8],
    proof_b64: &str,
) -> Result<(), Response<RespBody>> {
    let proof = pem_b64::decode(proof_b64).map_err(|error| bad_request("invalid-proof", error))?;
    envelope::verify_signature(public_key_spki_b64, transcript, &proof)
        .map_err(|error| bad_request("invalid-proof", error.to_string()))
}

pub(super) async fn enroll_start(state: &ApiState, body: &[u8]) -> ApiResult {
    let request: EnrollmentStartRequest = decode_json(body)?;
    if request.device_public_key_spki_b64.len() > 1024
        || request.proof.len() > 1024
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
    envelope::decode_public_key_spki_b64(&request.device_public_key_spki_b64)
        .map_err(|error| bad_request("invalid-device-key", error.to_string()))?;
    let transcript = envelope::enrollment_start_transcript(
        request.mode,
        &request.device_public_key_spki_b64,
        &request.pkce_challenge,
        &request.state,
        request.token.as_deref(),
        request.email.as_ref().map(|email| email.as_str()),
    );
    verify_proof(
        &request.device_public_key_spki_b64,
        &transcript,
        &request.proof,
    )?;
    let (server_key_id, server_public_key_spki_b64) = server_key(state).await?;
    match (request.token.as_deref(), request.email.as_ref()) {
        (Some(token), None) => {
            let token_hash = crypto::hash_secret(token);
            // Idempotent repeat with the same token and key returns the same
            // session and derived code.
            if let Some(existing) = state
                .depot
                .enrollment_session_find_by_token_key(
                    &token_hash,
                    &request.device_public_key_spki_b64,
                )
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
                    server_key_id,
                    server_public_key_spki_b64,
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
            state
                .depot
                .enrollment_session_create(NewEnrollmentSession {
                    id: session_id.clone(),
                    tenant_id: token_record.tenant_id,
                    mode: request.mode,
                    device_public_key_spki: request.device_public_key_spki_b64,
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
                server_key_id,
                server_public_key_spki_b64,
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
            state
                .depot
                .enrollment_session_create(NewEnrollmentSession {
                    id: session_id.clone(),
                    tenant_id: tenant.id.clone(),
                    mode: request.mode,
                    device_public_key_spki: request.device_public_key_spki_b64,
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
                "{}/enroll/{}?login_hint={}",
                public.trim_end_matches('/'),
                session_id,
                mttx_domain::percent_encode(email.as_str()),
            );
            Ok(created(&EnrollmentStartResponse {
                session_id,
                state: request.state,
                expires_at,
                authorization_url: Some(authorization_url),
                code: None,
                server_key_id,
                server_public_key_spki_b64,
            }))
        }
        _ => Err(bad_request(
            "invalid-request",
            "exactly one of token or email must be provided",
        )),
    }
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
) -> Result<EnrollmentCompleteResponse, Response<RespBody>> {
    let (server_key_id, server_public_key_spki_b64) = server_key(state).await?;
    Ok(EnrollmentCompleteResponse {
        device_id: device.id.clone(),
        tenant_id: device.tenant_id.clone(),
        mode: device.mode,
        server_url: state.mdm.server_url.clone(),
        server_key_id,
        server_public_key_spki_b64,
        enrolled_at: device.enrolled_at,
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
    let transcript = envelope::enrollment_complete_transcript(
        &session_id,
        &request.code,
        &request.pkce_verifier,
    );
    verify_proof(&session.device_public_key_spki, &transcript, &request.proof)?;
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
        return Ok(ok(&enrollment_response(state, &device).await?));
    }
    if now > session.expires_at {
        return Err(problem(
            StatusCode::GONE,
            "session-expired",
            "the enrollment session has expired",
        ));
    }
    let device_id = session.device_id.clone().unwrap_or_else(DeviceId::generate);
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
            device_public_key_spki: session.device_public_key_spki.clone(),
            approved_by: session.approver.clone(),
            token_sha256,
            now,
        })
        .await
        .map_err(internal_error)?;
    match outcome {
        EnrollmentCompleteOutcome::Enrolled { device }
        | EnrollmentCompleteOutcome::AlreadyEnrolled { device } => {
            Ok(ok(&enrollment_response(state, &device).await?))
        }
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
            "device-key-mismatch",
            "the completing key does not match the enrolled device key",
        )),
        EnrollmentCompleteOutcome::ModeMismatch => Err(bad_request(
            "mode-mismatch",
            "the enrollment mode does not match the session",
        )),
    }
}
