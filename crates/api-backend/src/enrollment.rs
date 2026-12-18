//! Enrollment approval screen API and browser enrollment codes.

use std::collections::BTreeMap;
use std::sync::Arc;

use android_dm_policy::ManagementMode;
use android_dm_protocol::EnrollmentSessionId;
use mttx_api::{
    AndroidEnrollmentDetails, AppleEnrollmentDetails, AuthDecision, CREATE_ENROLLMENT,
    DECIDE_ENROLL, DecisionStatus, DevicePlatform, Enroll, Enrollment, EnrollmentContext,
    EnrollmentCreated, EnrollmentDecisionResponse, EnrollmentsCreate, GET_ENROLL_CONTEXT,
};
use mttx_config_schema::AndroidEnrollmentMode;
use mttx_depot::{EnrollmentSessionRecord, NewAppleEnrollment, NewEnrollmentToken, SessionRecord};
use mttx_domain::{Account, Timestamp};
use ruse::{Errors, Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::android_admin::mode_to_wire;
use crate::auth::{
    TenantScopeLayer, bad_request, conflict, gone, internal, not_found, percent_encode,
    tenant_not_found, unauthorized_code,
};
use crate::auth_ui::{browser_session_any, verify_csrf};
use crate::crypto;
use crate::http_util::with_state;
use crate::state::ApiState;

pub fn enrollment(state: Arc<ApiState>) -> Group<Enroll> {
    Group::<Enroll>::new()
        // Internal to the enrollment approval screen, not part of the public API.
        .annotate_endpoints(OpenAPI::Exclude(true))
        .annotate(OpenAPI::Description("Enroll devices into a tenant."))
        .with(get_context(Arc::clone(&state)))
        .with(decide(state))
}

pub fn admin_enrollment(state: Arc<ApiState>) -> Group<Enrollment> {
    Group::<Enrollment>::new()
        .annotate(OpenAPI::Description("Enroll devices into a tenant."))
        .with(create_enrollment(state))
}

fn create_enrollment(state: Arc<ApiState>) -> Handled<Enrollment> {
    let layer = TenantScopeLayer::<EnrollmentsCreate>::new(&state);
    CREATE_ENROLLMENT.handle_with(
        (layer,),
        with_state!(state, |state, req| {
            let tenant = req.path.tenant.clone();
            if state
                .depot
                .tenant_get(&tenant)
                .await
                .map_err(internal)?
                .is_none()
            {
                return Err(tenant_not_found());
            }
            let Some((config, _)) = state
                .active_config_and_version(&tenant)
                .await
                .map_err(internal)?
            else {
                return Err(conflict(
                    "enrollment-disabled",
                    "enrollment needs an active deployment with enrollment configured",
                ));
            };
            let expires_in = req.payload.expires_in_seconds;
            let created = match req.payload.platform {
                DevicePlatform::Android => {
                    let Some(enrollment) = config
                        .tenant
                        .android
                        .as_ref()
                        .and_then(|a| a.enrollment.as_ref())
                    else {
                        return Err(conflict(
                            "android-enrollment-disabled",
                            "Android enrollment is not enabled in the active deployment",
                        ));
                    };
                    let mode = match enrollment.mode {
                        AndroidEnrollmentMode::DeviceOwner => ManagementMode::DeviceOwner,
                        AndroidEnrollmentMode::WorkProfile => ManagementMode::WorkProfile,
                    };
                    let ttl = enrollment
                        .token_ttl_minutes
                        .map(i64::from)
                        .unwrap_or(state.mdm.enrollment_ttl_minutes);
                    let now = Timestamp::now();
                    let expires_at = now.add_minutes(ttl_minutes(expires_in, ttl));
                    let token = format!("mtenr_{}", crypto::generate_secret());
                    state
                        .depot
                        .enrollment_token_create(NewEnrollmentToken {
                            token_sha256: crypto::hash_secret(&token),
                            tenant_id: tenant.clone(),
                            mode: Some(mode),
                            expires_at,
                            created_at: now,
                        })
                        .await
                        .map_err(internal)?;
                    let root = state.pki.ensure_root().await.map_err(internal)?;
                    let server_url = state.mdm.server_url.clone();
                    let mode_text = mode.as_str();
                    let enroll_uri = format!(
                        "mattrax://enroll?v=1&server={}&ca={}&token={}&mode={}",
                        percent_encode(&server_url),
                        percent_encode(&root.spki_pin),
                        percent_encode(&token),
                        mode_text
                    );
                    let provisioning_extras = BTreeMap::from([
                        ("server".to_owned(), server_url.clone()),
                        ("ca".to_owned(), root.spki_pin.clone()),
                        ("token".to_owned(), token.clone()),
                        ("mode".to_owned(), mode_text.to_owned()),
                    ]);
                    EnrollmentCreated {
                        platform: DevicePlatform::Android,
                        token,
                        expires_at,
                        url: enroll_uri,
                        android: Some(AndroidEnrollmentDetails {
                            mode: mode_to_wire(mode),
                            server_url,
                            ca_pin: root.spki_pin,
                            provisioning_extras,
                        }),
                        apple: None,
                    }
                }
                DevicePlatform::Apple => {
                    let Some(enrollment) = config
                        .tenant
                        .apple
                        .as_ref()
                        .and_then(|a| a.enrollment.as_ref())
                    else {
                        return Err(conflict(
                            "apple-enrollment-disabled",
                            "Apple enrollment is not enabled in the active deployment",
                        ));
                    };
                    let now = Timestamp::now();
                    let expires_at = now.add_minutes(ttl_minutes(expires_in, 60));
                    let token = format!("aple_{}", crypto::generate_secret());
                    let id = format!("aen_{}", ulid::Ulid::generate());
                    state
                        .depot
                        .apple_enrollment_create(NewAppleEnrollment {
                            id,
                            tenant_id: tenant.clone(),
                            token_sha256: crypto::hash_secret(&token),
                            expires_at,
                            max_devices: enrollment.max_devices,
                            created_at: now,
                        })
                        .await
                        .map_err(internal)?;
                    let base = state.base_url(&req.raw().headers);
                    EnrollmentCreated {
                        platform: DevicePlatform::Apple,
                        token: token.clone(),
                        expires_at,
                        url: format!("{base}/enroll/apple/{token}"),
                        android: None,
                        apple: Some(AppleEnrollmentDetails {
                            profile_url: format!("{base}/enroll/apple/{token}/profile"),
                            code_required: enrollment.code.is_some(),
                            max_devices: enrollment.max_devices,
                        }),
                    }
                }
            };
            Ok(Responses::new(created))
        }),
    )
}

fn ttl_minutes(expires_in_seconds: Option<u32>, default_minutes: i64) -> i64 {
    expires_in_seconds
        .map(|seconds| i64::from(seconds).div_euclid(60).clamp(1, 1440))
        .unwrap_or(default_minutes.clamp(1, 1440))
}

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

pub fn verify_browser_code(
    state: &ApiState,
    session: &EnrollmentSessionRecord,
    code: &str,
) -> Result<(), &'static str> {
    if session.token_sha256.is_none() && session.approved_at.is_none() {
        return Err("enrollment has not been approved");
    }
    let expected = enrollment_code(state, &session.id);
    if !crypto::constant_time_eq(code.as_bytes(), expected.as_bytes()) {
        return Err("invalid authorization code");
    }
    if let Some(stored) = &session.code_sha256 {
        let hash = crypto::hash_secret(code);
        if !crypto::constant_time_eq(stored, &hash) {
            return Err("invalid authorization code");
        }
    }
    Ok(())
}

fn callback_url(session: &EnrollmentSessionRecord, code: Option<&str>, denied: bool) -> String {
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

async fn load_session(
    state: &ApiState,
    raw_id: &str,
) -> Result<EnrollmentSessionRecord, Errors<()>> {
    let id: EnrollmentSessionId = raw_id
        .parse()
        .map_err(|error: String| bad_request("invalid-session", error))?;
    let Some(session) = state
        .depot
        .enrollment_session_get(&id)
        .await
        .map_err(internal)?
    else {
        return Err(not_found(
            "session-not-found",
            "enrollment session not found",
        ));
    };
    if session.token_sha256.is_some() {
        return Err(bad_request(
            "token-enrollment",
            "this enrollment session does not require browser approval",
        ));
    }
    if session.consumed_at.is_some() {
        return Err(gone(
            "session-consumed",
            "this enrollment session has already been completed",
        ));
    }
    if Timestamp::now() > session.expires_at {
        return Err(gone(
            "session-expired",
            "this enrollment session has expired",
        ));
    }
    Ok(session)
}

async fn browser_session(
    state: &ApiState,
    headers: &http::HeaderMap,
) -> Result<SessionRecord, Errors<()>> {
    browser_session_any(state, headers)
        .await
        .map_err(internal)?
        .ok_or_else(|| unauthorized_code("not-signed-in", "sign in to approve this enrollment"))
}

fn get_context(state: Arc<ApiState>) -> Handled<Enroll> {
    GET_ENROLL_CONTEXT.handle(with_state!(state, |state, req| {
        let headers = req.raw().headers.clone();
        let session = browser_session(&state, &headers).await?;
        let enrollment = load_session(&state, &req.path.session).await?;
        let tenant = state
            .depot
            .tenant_get(&enrollment.tenant_id)
            .await
            .map_err(internal)?
            .ok_or_else(tenant_not_found)?;
        Ok(Responses::new(EnrollmentContext {
            tenant_id: enrollment.tenant_id.clone(),
            tenant_name: tenant.name,
            platform: DevicePlatform::Android,
            mode: mode_to_wire(enrollment.mode),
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
    }))
}

fn decide(state: Arc<ApiState>) -> Handled<Enroll> {
    DECIDE_ENROLL.handle(with_state!(state, |state, req| {
        let headers = req.raw().headers.clone();
        verify_csrf::<()>(&headers)?;
        let browser = browser_session(&state, &headers).await?;
        let enrollment = load_session(&state, &req.path.session).await?;
        if req.payload.decision == AuthDecision::Deny {
            return Ok(Responses::new(EnrollmentDecisionResponse {
                redirect_to: callback_url(&enrollment, None, true),
                status: DecisionStatus::Denied,
            }));
        }
        let code = enrollment_code(&state, &enrollment.id);
        let hash = enrollment_code_hash(&code);
        if state
            .depot
            .enrollment_session_authorize(&enrollment.id, hash, &browser.email, Timestamp::now())
            .await
            .map_err(internal)?
            .is_none()
        {
            return Err(conflict(
                "session-handled",
                "this enrollment session can no longer be approved",
            ));
        }
        Ok(Responses::new(EnrollmentDecisionResponse {
            redirect_to: callback_url(&enrollment, Some(&code), false),
            status: DecisionStatus::Approved,
        }))
    }))
}
