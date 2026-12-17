//! Enrollment approval screen API and browser enrollment codes.

use std::sync::Arc;

use android_dm_protocol::EnrollmentSessionId;
use mttx_api::{
    AuthDecision, DECIDE_ENROLL, Enroll, EnrollmentContext, EnrollmentDecisionResponse,
    GET_ENROLL_CONTEXT,
};
use mttx_domain::{Account, Timestamp};
use ruse::{Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{internal, problem};
use crate::auth_ui::{browser_session_any, verify_csrf};
use crate::crypto;
use crate::state::ApiState;

pub fn enrollment(state: Arc<ApiState>) -> Group<Enroll> {
    Group::<Enroll>::new()
        .annotate(OpenAPI::Description(
            "Browser approval of enrollment sessions.",
        ))
        .with(get_context(Arc::clone(&state)))
        .with(decide(state))
}

/// Deterministic browser authorization code for an enrollment session.
pub fn enrollment_code(state: &ApiState, session: &EnrollmentSessionId) -> String {
    let mac = state.crypto.hmac(
        b"mattrax android enrollment code v1",
        session.as_str().as_bytes(),
    );
    crypto::SecretCrypto::base64url(&mac[..16])
}

pub fn enrollment_code_hash(code: &str) -> [u8; 32] {
    crypto::hash_secret(code)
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

/// Validate an enrollment session's browser flow code during completion.
pub fn verify_browser_code(
    state: &ApiState,
    session: &mttx_depot::EnrollmentSessionRecord,
    code: &str,
) -> Result<(), &'static str> {
    if session.token_sha256.is_some() {
        if !constant_time_eq(
            code.as_bytes(),
            enrollment_code(state, &session.id).as_bytes(),
        ) {
            return Err("invalid authorization code");
        }
        return Ok(());
    }
    if session.approved_at.is_none() {
        return Err("enrollment has not been approved");
    }
    let expected = enrollment_code(state, &session.id);
    if !constant_time_eq(code.as_bytes(), expected.as_bytes()) {
        return Err("invalid authorization code");
    }
    if let Some(stored) = &session.code_sha256 {
        let hash = crypto::hash_secret(code);
        if !constant_time_eq(stored, &hash) {
            return Err("invalid authorization code");
        }
    }
    Ok(())
}

fn list_to_redirect(
    session: &mttx_depot::EnrollmentSessionRecord,
    code: Option<&str>,
    denied: bool,
) -> String {
    let mut url = format!(
        "mattrax://enroll/callback?v=1&session={}&state={}",
        percent_encode(session.id.as_str()),
        percent_encode(&session.state)
    );
    if denied {
        url.push_str("&error=access_denied");
    } else if let Some(code) = code {
        url.push_str("&code=");
        url.push_str(&percent_encode(code));
    }
    url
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

async fn load_session(
    state: &ApiState,
    raw_id: &str,
) -> Result<mttx_depot::EnrollmentSessionRecord, Errors<()>> {
    let id: EnrollmentSessionId = raw_id
        .parse()
        .map_err(|error: String| problem(StatusCode::BAD_REQUEST, "invalid-session", error))?;
    let Some(session) = state
        .depot
        .enrollment_session_get(&id)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "session-not-found",
            "enrollment session not found",
        ));
    };
    if session.token_sha256.is_some() {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "token-enrollment",
            "this enrollment session does not require browser approval",
        ));
    }
    if session.consumed_at.is_some() {
        return Err(problem(
            StatusCode::GONE,
            "session-consumed",
            "this enrollment session has already been completed",
        ));
    }
    if Timestamp::now() > session.expires_at {
        return Err(problem(
            StatusCode::GONE,
            "session-expired",
            "this enrollment session has expired",
        ));
    }
    Ok(session)
}

fn get_context(state: Arc<ApiState>) -> Handled<Enroll> {
    GET_ENROLL_CONTEXT.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let session = browser_session_any(&state, &headers)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    problem(
                        StatusCode::UNAUTHORIZED,
                        "not-signed-in",
                        "sign in to approve this enrollment",
                    )
                })?;
            let enrollment = load_session(&state, &req.path.session).await?;
            let tenant = state
                .depot
                .tenant_get(&enrollment.tenant_id)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "tenant-not-found",
                        "tenant not found",
                    )
                })?;
            Ok::<_, Errors<()>>(Responses::new(EnrollmentContext {
                tenant_id: enrollment.tenant_id.clone(),
                tenant_name: tenant.name,
                platform: "android".to_owned(),
                mode: enrollment.mode.as_str().to_owned(),
                key_fingerprint: enrollment.csr_public_key_sha256.clone(),
                expires_at: enrollment.expires_at,
                signed_in: Account {
                    email: session.email.clone(),
                },
                assigned_user_email: enrollment.email.clone().or_else(|| {
                    (session.principal == mttx_domain::SessionPrincipal::User)
                        .then(|| session.email.clone())
                }),
            }))
        }
    })
}

fn decide(state: Arc<ApiState>) -> Handled<Enroll> {
    DECIDE_ENROLL.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            verify_csrf::<()>(&headers)?;
            let browser = browser_session_any(&state, &headers)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    problem(
                        StatusCode::UNAUTHORIZED,
                        "not-signed-in",
                        "sign in to approve this enrollment",
                    )
                })?;
            let enrollment = load_session(&state, &req.path.session).await?;
            if req.payload.decision == AuthDecision::Deny {
                return Ok::<_, Errors<()>>(Responses::new(EnrollmentDecisionResponse {
                    redirect_to: list_to_redirect(&enrollment, None, true),
                    status: "denied".to_owned(),
                }));
            }
            let now = Timestamp::now();
            let code = enrollment_code(&state, &enrollment.id);
            let hash = enrollment_code_hash(&code);
            let Some(_) = state
                .depot
                .enrollment_session_authorize(&enrollment.id, hash, &browser.email, now)
                .await
                .map_err(internal)?
            else {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "session-handled",
                    "this enrollment session can no longer be approved",
                ));
            };
            Ok(Responses::new(EnrollmentDecisionResponse {
                redirect_to: list_to_redirect(&enrollment, Some(&code), false),
                status: "approved".to_owned(),
            }))
        }
    })
}
