//! Enrollment approval screen API and browser enrollment codes.

use std::sync::Arc;

use std::collections::BTreeMap;

use android_dm_policy::ManagementMode;
use android_dm_protocol::EnrollmentSessionId;
use mttx_api::{
    AndroidEnrollmentDetails, AppleEnrollmentDetails, AuthDecision, CREATE_ENROLLMENT,
    DECIDE_ENROLL, DecisionStatus, DevicePlatform, Enroll, Enrollment, EnrollmentContext,
    EnrollmentCreated, EnrollmentDecisionResponse, EnrollmentsCreate, GET_ENROLL_CONTEXT,
};
use mttx_config_schema::AndroidEnrollmentMode;
use mttx_depot::{NewAppleEnrollment, NewEnrollmentToken};
use mttx_domain::{Account, percent_encode};
use ruse::{Errors, Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::{
    TenantScopeLayer, bad_request, conflict, forbidden, gone, not_found, tenant_not_found,
    unauthorized_code,
};
use crate::auth_ui::{browser_session_any, verify_csrf};
use crate::crypto;
use crate::http_util::OrInternal as _;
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
    CREATE_ENROLLMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            if state
                .depot
                .tenant_get(&tenant)
                .await
                .or_internal()?
                .is_none()
            {
                return Err(tenant_not_found());
            }
            let Some((config, _)) = state
                .active_config_and_version(&tenant)
                .await
                .or_internal()?
            else {
                return Err(conflict(
                    "enrollment-disabled",
                    "enrollment needs an active deployment with enrollment configured",
                ));
            };
            let expires_in_seconds = req.payload.expires_in_seconds;
            let created = match req.payload.platform {
                DevicePlatform::Android => {
                    let Some(enrollment_config) = config
                        .config
                        .tenant
                        .android
                        .as_ref()
                        .and_then(|android| android.enrollment.as_ref())
                    else {
                        return Err(conflict(
                            "android-enrollment-disabled",
                            "Android enrollment is not enabled in the active deployment",
                        ));
                    };
                    let mode = match enrollment_config.mode {
                        AndroidEnrollmentMode::DeviceOwner => ManagementMode::DeviceOwner,
                        AndroidEnrollmentMode::WorkProfile => ManagementMode::WorkProfile,
                    };
                    let default_ttl = enrollment_config
                        .token_ttl_minutes
                        .map(i64::from)
                        .unwrap_or(state.mdm.enrollment_ttl_minutes);
                    let ttl_minutes = ttl_minutes(expires_in_seconds, default_ttl);
                    let now = state.now();
                    let expires_at = now.add_minutes(ttl_minutes);
                    let token = format!("mtenr_{}", crypto::generate_secret(&*state.entropy));
                    let hash = crypto::hash_secret(&token);
                    state
                        .depot
                        .enrollment_token_create(NewEnrollmentToken {
                            token_sha256: hash,
                            tenant_id: tenant.clone(),
                            mode: Some(mode),
                            expires_at,
                            created_at: now,
                        })
                        .await
                        .or_internal()?;
                    let key = state.management_key.info().await.or_internal()?;
                    let key_pin =
                        crate::management_key::pin(&key.public_key_spki_b64).or_internal()?;
                    let server_url = state.base_url().to_owned();
                    let mode_text = mode.as_str();
                    let enroll_uri = format!(
                        "mattrax://enroll?v=2&server={}&key={}&token={}&mode={}",
                        percent_encode(&server_url),
                        percent_encode(&key_pin),
                        percent_encode(&token),
                        mode_text,
                    );
                    let mut provisioning_extras = BTreeMap::new();
                    provisioning_extras.insert("server".to_owned(), server_url.clone());
                    provisioning_extras.insert("key".to_owned(), key_pin.clone());
                    provisioning_extras.insert("token".to_owned(), token.clone());
                    provisioning_extras.insert("mode".to_owned(), mode_text.to_owned());
                    EnrollmentCreated {
                        platform: DevicePlatform::Android,
                        token,
                        expires_at,
                        url: enroll_uri,
                        android: Some(AndroidEnrollmentDetails {
                            mode: crate::android_admin::mode_to_wire(mode),
                            server_url,
                            key_pin,
                            provisioning_extras,
                        }),
                        apple: None,
                    }
                }
                DevicePlatform::Apple => {
                    let Some(enrollment_config) = config
                        .config
                        .tenant
                        .apple
                        .as_ref()
                        .and_then(|apple| apple.enrollment.as_ref())
                    else {
                        return Err(conflict(
                            "apple-enrollment-disabled",
                            "Apple enrollment is not enabled in the active deployment",
                        ));
                    };
                    let ttl_minutes = ttl_minutes(expires_in_seconds, 60);
                    let now = state.now();
                    let expires_at = now.add_minutes(ttl_minutes);
                    let token = format!("aple_{}", crypto::generate_secret(&*state.entropy));
                    let hash = crypto::hash_secret(&token);
                    let id = format!(
                        "aen_{}",
                        mttx_domain::new_ulid(&*state.clock, &*state.entropy)
                    );
                    state
                        .depot
                        .apple_enrollment_create(NewAppleEnrollment {
                            id,
                            tenant_id: tenant.clone(),
                            token_sha256: hash,
                            expires_at,
                            max_devices: enrollment_config.max_devices,
                            created_at: now,
                        })
                        .await
                        .or_internal()?;
                    let base = state.base_url();
                    let enroll_url = format!("{base}/enroll/apple/{token}");
                    let profile_url = format!("{base}/enroll/apple/{token}/profile");
                    EnrollmentCreated {
                        platform: DevicePlatform::Apple,
                        token,
                        expires_at,
                        url: enroll_url,
                        android: None,
                        apple: Some(AppleEnrollmentDetails {
                            profile_url,
                            code_required: enrollment_config.code.is_some(),
                            max_devices: enrollment_config.max_devices,
                        }),
                    }
                }
            };
            Ok(Responses::new(created))
        }
    })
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
    session: &mttx_depot::EnrollmentSessionRecord,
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

fn list_to_redirect(
    session: &mttx_depot::EnrollmentSessionRecord,
    code: Option<&str>,
    denied: bool,
) -> String {
    let mut url = format!(
        "mattrax://enroll/callback?v=2&session={}&state={}",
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
) -> Result<mttx_depot::EnrollmentSessionRecord, Errors<()>> {
    let id: EnrollmentSessionId = raw_id
        .parse()
        .map_err(|error: String| bad_request("invalid-session", error))?;
    let Some(session) = state
        .depot
        .enrollment_session_get(&id)
        .await
        .or_internal()?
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
    if state.now() > session.expires_at {
        return Err(gone(
            "session-expired",
            "this enrollment session has expired",
        ));
    }
    Ok(session)
}

/// Whether the signed-in browser may approve devices into `tenant`: an account
/// with access to the tenant, or a user who signed in through one of the
/// tenant's identity providers.
async fn may_approve<L: ruse::ResponseSet>(
    state: &ApiState,
    session: &mttx_depot::SessionRecord,
    tenant: &mttx_domain::TenantId,
) -> Result<(), Errors<L>> {
    let idp_allowed = match session.idp.as_deref() {
        Some(idp) => crate::sso::idp_allowed_for_tenant(state, tenant, idp).await,
        None => false,
    };
    let allowed = match session.principal {
        mttx_domain::SessionPrincipal::Account => {
            state
                .depot
                .tenant_get_for(&session.email, tenant)
                .await
                .or_internal()?
                .is_some()
                && (session.idp.is_none() || idp_allowed)
        }
        mttx_domain::SessionPrincipal::User => idp_allowed,
    };
    if allowed {
        Ok(())
    } else {
        Err(forbidden(
            "enrollment-not-allowed",
            "you cannot approve devices for this organisation",
        ))
    }
}

fn get_context(state: Arc<ApiState>) -> Handled<Enroll> {
    GET_ENROLL_CONTEXT.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let session = browser_session_any(&state, &headers)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    unauthorized_code("not-signed-in", "sign in to approve this enrollment")
                })?;
            let enrollment = load_session(&state, &req.path.session).await?;
            may_approve(&state, &session, &enrollment.tenant_id).await?;
            let tenant = state
                .depot
                .tenant_get(&enrollment.tenant_id)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            Ok::<_, Errors<()>>(Responses::new(EnrollmentContext {
                tenant_id: enrollment.tenant_id.clone(),
                tenant_name: tenant.name,
                platform: DevicePlatform::Android,
                mode: crate::android_admin::mode_to_wire(enrollment.mode),
                key_fingerprint: android_dm_protocol::envelope::spki_pin_b64(
                    &enrollment.device_public_key_spki,
                )
                .unwrap_or_default(),
                expires_at: enrollment.expires_at,
                signed_in: Account {
                    email: session.email.clone(),
                },
                assigned_user_email: (session.principal == mttx_domain::SessionPrincipal::User)
                    .then(|| session.email.clone()),
                requested_email: enrollment.email.clone(),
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
                .or_internal()?
                .ok_or_else(|| {
                    unauthorized_code("not-signed-in", "sign in to approve this enrollment")
                })?;
            let enrollment = load_session(&state, &req.path.session).await?;
            may_approve(&state, &browser, &enrollment.tenant_id).await?;
            if req.payload.decision == AuthDecision::Deny {
                return Ok::<_, Errors<()>>(Responses::new(EnrollmentDecisionResponse {
                    redirect_to: list_to_redirect(&enrollment, None, true),
                    status: DecisionStatus::Denied,
                }));
            }
            let now = state.now();
            let code = enrollment_code(&state, &enrollment.id);
            let hash = enrollment_code_hash(&code);
            let Some(_) = state
                .depot
                .enrollment_session_authorize(&enrollment.id, hash, &browser.email, now)
                .await
                .or_internal()?
            else {
                return Err(conflict(
                    "session-handled",
                    "this enrollment session can no longer be approved",
                ));
            };
            Ok(Responses::new(EnrollmentDecisionResponse {
                redirect_to: list_to_redirect(&enrollment, Some(&code), false),
                status: DecisionStatus::Approved,
            }))
        }
    })
}
