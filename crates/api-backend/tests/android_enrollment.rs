//! Android enrollment: discovery, token and email enrollment, browser
//! approval and the admin enrollment API.

#![allow(clippy::unwrap_used)]

use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    DiscoveryDocument, EnrollmentSessionId, EnrollmentStartResponse, MDM_PREFIX,
    WELL_KNOWN_ENROLLMENT,
};
use mttx_api_backend::enrollment::enrollment_code;
use mttx_depot::NewEnrollmentSession;
use mttx_domain::{SessionPrincipal, Timestamp};
use mttx_testkit::{
    EnrollmentStart, StatusCode, TestResponseExt, TestServer, TestTenant, android_config,
    android_domain, unique_email,
};
use serde_json::json;

fn discovery_path(domain: &str) -> String {
    format!("{WELL_KNOWN_ENROLLMENT}?domain={domain}")
}

async fn started(server: &TestServer, start: &EnrollmentStart) -> EnrollmentStartResponse {
    server
        .start_enrollment(start)
        .await
        .assert_status(StatusCode::CREATED)
        .json()
}

/// Start an email enrollment for a user of `tenant`'s domain.
async fn start_email_enrollment(
    server: &TestServer,
    tenant: &TestTenant,
) -> (EnrollmentStart, EnrollmentStartResponse) {
    let start = EnrollmentStart::email(
        &format!("alice@{}", android_domain(&tenant.id)),
        ManagementMode::WorkProfile,
    );
    let response = started(server, &start).await;
    (start, response)
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[tokio::test]
async fn discovery_finds_the_tenant_by_domain_case_insensitively() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let domain = android_domain(&tenant.id);

    let document: DiscoveryDocument = server
        .mdm_get(discovery_path(&domain.to_ascii_uppercase()))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();

    assert_eq!(document.tenant_id, tenant.id);
    assert_eq!(document.domain, domain);
    assert!(
        document
            .enrollment_session_url
            .ends_with("/mdm/v1/enroll/sessions")
    );
    assert!(!document.root_ca_spki_sha256.is_empty());
}

#[tokio::test]
async fn discovery_rejects_missing_invalid_and_unknown_domains() {
    let server = TestServer::new().await;
    server.android_tenant().await;

    server
        .mdm_get(WELL_KNOWN_ENROLLMENT)
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "missing-domain");
    server
        .mdm_get(discovery_path("not%20a%20host"))
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-domain");
    server
        .mdm_get(discovery_path("unknown.example.test"))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
}

#[tokio::test]
async fn discovery_and_enrollment_are_not_served_on_the_renewal_listener() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;

    server
        .mdm_get(discovery_path(&android_domain(&tenant.id)))
        .renewal()
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "not-found");
    let token = server.enrollment_token(&tenant.id, None).await;
    server
        .mdm_post(format!("{MDM_PREFIX}/enroll/sessions"))
        .renewal()
        .json(&EnrollmentStart::token(&token, ManagementMode::DeviceOwner).request)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "not-found");
}

// ---------------------------------------------------------------------------
// Token enrollment
// ---------------------------------------------------------------------------

#[tokio::test]
async fn token_enrollment_issues_a_certificate_for_the_enrolling_key() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;

    let device = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;

    assert_eq!(device.tenant, tenant.id);
    assert_eq!(device.mode, ManagementMode::DeviceOwner);
    assert_eq!(
        mttx_api_backend::pki::certificate_spki_pin(&device.cert).unwrap(),
        device.key.pin,
        "the certificate must certify the key from the CSR"
    );
    let record = server
        .depot()
        .device_get(&tenant.id, &device.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, mttx_depot::DeviceState::Enrolled);
    assert_eq!(record.current_certificate_id, Some(device.certificate_id));
}

#[tokio::test]
async fn repeating_start_with_the_same_token_and_key_returns_the_same_session() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);

    let first = started(&server, &start).await;
    let second = started(&server, &start).await;

    assert_eq!(second.session_id, first.session_id);
    assert_eq!(second.code, first.code);
}

#[tokio::test]
async fn repeating_completion_returns_the_same_device_and_certificate() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let session = started(&server, &start).await;
    let code = session.code.unwrap();

    let first = server
        .finish_enrollment(&start, &session.session_id, &code)
        .await;
    let again = server
        .finish_enrollment(&start, &session.session_id, &code)
        .await;

    assert_eq!(again.id, first.id);
    assert_eq!(again.certificate_id, first.certificate_id);
}

#[tokio::test]
async fn a_token_enrolls_only_one_device_even_with_sessions_started_in_parallel() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let first = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let second = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let first_session = started(&server, &first).await;
    let second_session = started(&server, &second).await;

    server
        .finish_enrollment(
            &first,
            &first_session.session_id,
            &first_session.code.unwrap(),
        )
        .await;
    server
        .complete_enrollment(
            &second_session.session_id,
            &second.complete_request(&second_session.code.unwrap()),
        )
        .await
        .assert_error(StatusCode::GONE, "enrollment-token-expired");

    // Starting yet another session with the used token fails up front.
    server
        .start_enrollment(&EnrollmentStart::token(&token, ManagementMode::DeviceOwner))
        .await
        .assert_error(StatusCode::GONE, "enrollment-token-expired");
}

#[tokio::test]
async fn unknown_and_expired_tokens_are_rejected() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let expired = server
        .enrollment_token_expiring(&tenant.id, None, Timestamp::now().add_seconds(-1))
        .await;

    server
        .start_enrollment(&EnrollmentStart::token(
            "mtenr_unknown",
            ManagementMode::DeviceOwner,
        ))
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "invalid-enrollment-token");
    server
        .start_enrollment(&EnrollmentStart::token(
            &expired,
            ManagementMode::DeviceOwner,
        ))
        .await
        .assert_error(StatusCode::GONE, "enrollment-token-expired");
}

#[tokio::test]
async fn a_token_restricted_to_a_mode_rejects_the_other_mode() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let device_owner_only = server
        .enrollment_token(&tenant.id, Some(ManagementMode::DeviceOwner))
        .await;
    let any_mode = server.enrollment_token(&tenant.id, None).await;

    server
        .start_enrollment(&EnrollmentStart::token(
            &device_owner_only,
            ManagementMode::WorkProfile,
        ))
        .await
        .assert_error(StatusCode::BAD_REQUEST, "mode-mismatch");
    started(
        &server,
        &EnrollmentStart::token(&any_mode, ManagementMode::WorkProfile),
    )
    .await;
}

#[tokio::test]
async fn repeating_start_cannot_switch_the_session_to_another_mode() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let mut start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    started(&server, &start).await;

    start.request.mode = ManagementMode::WorkProfile;
    server
        .start_enrollment(&start)
        .await
        .assert_error(StatusCode::BAD_REQUEST, "mode-mismatch");
}

#[tokio::test]
async fn start_rejects_malformed_requests() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let valid = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let other_key = mttx_testkit::DeviceKey::generate();

    type Mutation<'a> = Box<dyn Fn(&mut android_dm_protocol::EnrollmentStartRequest) + 'a>;
    let cases: Vec<(&str, Mutation<'_>)> = vec![
        (
            "csr-key-mismatch",
            Box::new(|request| request.csr_public_key_sha256 = other_key.pin.clone()),
        ),
        (
            "invalid-csr",
            Box::new(|request| request.csr_der_b64 = "not base64!".to_owned()),
        ),
        (
            "invalid-csr",
            Box::new(|request| request.csr_der_b64 = "AAAA".to_owned()),
        ),
        (
            "invalid-request",
            Box::new(|request| request.pkce_challenge = String::new()),
        ),
        (
            "invalid-request",
            Box::new(|request| request.state = "s".repeat(257)),
        ),
        ("invalid-request", Box::new(|request| request.token = None)),
        (
            "invalid-request",
            Box::new(|request| {
                request.email = Some(mttx_domain::Email::parse("a@example.test").unwrap())
            }),
        ),
    ];
    for (code, mutate) in cases {
        let mut start = valid.clone();
        mutate(&mut start.request);
        server
            .start_enrollment(&start)
            .await
            .assert_error(StatusCode::BAD_REQUEST, code);
    }
    server
        .mdm_post(format!("{MDM_PREFIX}/enroll/sessions"))
        .body("{not json")
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-request");
}

#[tokio::test]
async fn completion_requires_the_pkce_verifier_and_code_of_the_session() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let session = started(&server, &start).await;
    let code = session.code.clone().unwrap();
    let other = started(
        &server,
        &EnrollmentStart::token(
            &server.enrollment_token(&tenant.id, None).await,
            ManagementMode::DeviceOwner,
        ),
    )
    .await;

    let mut wrong_verifier = start.complete_request(&code);
    wrong_verifier.pkce_verifier = "another-verifier".to_owned();
    server
        .complete_enrollment(&session.session_id, &wrong_verifier)
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-grant");
    // A code is bound to its session.
    server
        .complete_enrollment(
            &session.session_id,
            &start.complete_request(&other.code.unwrap()),
        )
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-grant");
    server
        .complete_enrollment(
            &EnrollmentSessionId::generate(),
            &start.complete_request(&code),
        )
        .await
        .assert_error(StatusCode::NOT_FOUND, "session-not-found");

    // None of the failures used up the session.
    server
        .finish_enrollment(&start, &session.session_id, &code)
        .await;
}

#[tokio::test]
async fn an_expired_session_cannot_be_completed() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let start = EnrollmentStart::token("unused", ManagementMode::DeviceOwner);
    let session_id = EnrollmentSessionId::generate();
    let now = Timestamp::now();
    server
        .depot()
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.id.clone(),
            mode: ManagementMode::DeviceOwner,
            csr_public_key_sha256: start.key.pin.clone(),
            pkce_challenge: start.request.pkce_challenge.clone(),
            state: start.request.state.clone(),
            token_sha256: Some(mttx_api_backend::crypto::hash_secret("unused")),
            email: None,
            expires_at: now.add_seconds(-1),
            created_at: now.add_minutes(-10),
        })
        .await
        .unwrap();
    let code = enrollment_code(&server.state, &session_id);

    server
        .complete_enrollment(&session_id, &start.complete_request(&code))
        .await
        .assert_error(StatusCode::GONE, "session-expired");
}

// ---------------------------------------------------------------------------
// Email enrollment and browser approval
// ---------------------------------------------------------------------------

#[tokio::test]
async fn email_enrollment_completes_after_an_account_of_the_tenant_approves() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let (start, session) = start_email_enrollment(&server, &tenant).await;
    assert!(session.code.is_none());
    assert_eq!(
        session.authorization_url.as_deref(),
        Some(format!("http://mattrax.test/enroll/{}", session.session_id).as_str())
    );
    let code = enrollment_code(&server.state, &session.session_id);

    server
        .complete_enrollment(&session.session_id, &start.complete_request(&code))
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-grant");

    let owner = server
        .browser_with_session(&tenant.owner, SessionPrincipal::Account, None)
        .await;
    let context = owner
        .get(format!("/enroll/{}/context", session.session_id))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(context["tenant_id"], tenant.id.as_str());
    assert_eq!(context["key_fingerprint"], start.key.pin.as_str());

    let decision = owner
        .post(format!("/enroll/{}", session.session_id))
        .json(json!({ "decision": "approve" }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(decision["status"], "approved");
    let redirect = decision["redirect_to"].as_str().unwrap();
    assert!(redirect.starts_with("mattrax://enroll/callback?v=1&session="));
    assert!(redirect.contains(&format!("&code={code}")));

    let device = server
        .finish_enrollment(&start, &session.session_id, &code)
        .await;
    assert_eq!(device.tenant, tenant.id);
    assert_eq!(device.mode, ManagementMode::WorkProfile);
    let record = server
        .depot()
        .device_get(&tenant.id, &device.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.approved_by, Some(tenant.owner.clone()));
}

#[tokio::test]
async fn only_people_of_the_tenant_can_approve_an_enrollment() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let other_tenant = server.tenant_named("Other").await;
    let (_, session) = start_email_enrollment(&server, &tenant).await;

    let outsiders = [
        server
            .browser_with_session(&other_tenant.owner, SessionPrincipal::Account, None)
            .await,
        server
            .browser_with_session(&unique_email("nobody"), SessionPrincipal::Account, None)
            .await,
        // A user signed in without any of the tenant's identity providers.
        server
            .browser_with_session(&unique_email("user"), SessionPrincipal::User, None)
            .await,
        server
            .browser_with_session(
                &unique_email("user"),
                SessionPrincipal::User,
                Some(&format!("{}~okta", other_tenant.id)),
            )
            .await,
    ];
    for outsider in &outsiders {
        outsider
            .get(format!("/enroll/{}/context", session.session_id))
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "enrollment-not-allowed");
        outsider
            .post(format!("/enroll/{}", session.session_id))
            .json(json!({ "decision": "approve" }))
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "enrollment-not-allowed");
    }
    let stored = server
        .depot()
        .enrollment_session_get(&session.session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.approved_at, None);
}

#[tokio::test]
async fn a_denied_enrollment_cannot_be_completed() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let (start, session) = start_email_enrollment(&server, &tenant).await;
    let owner = server
        .browser_with_session(&tenant.owner, SessionPrincipal::Account, None)
        .await;

    let decision = owner
        .post(format!("/enroll/{}", session.session_id))
        .json(json!({ "decision": "deny" }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();

    assert_eq!(decision["status"], "denied");
    assert!(
        decision["redirect_to"]
            .as_str()
            .unwrap()
            .ends_with("&error=access_denied")
    );
    let code = enrollment_code(&server.state, &session.session_id);
    server
        .complete_enrollment(&session.session_id, &start.complete_request(&code))
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-grant");
}

#[tokio::test]
async fn an_enrollment_is_approved_once() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let (start, session) = start_email_enrollment(&server, &tenant).await;
    let owner = server
        .browser_with_session(&tenant.owner, SessionPrincipal::Account, None)
        .await;
    let approve = || {
        owner
            .post(format!("/enroll/{}", session.session_id))
            .json(json!({ "decision": "approve" }))
    };

    approve().send().await.assert_status(StatusCode::OK);
    approve()
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "session-handled");

    let code = enrollment_code(&server.state, &session.session_id);
    server
        .finish_enrollment(&start, &session.session_id, &code)
        .await;
    approve()
        .send()
        .await
        .assert_error(StatusCode::GONE, "session-consumed");
}

#[tokio::test]
async fn approval_needs_a_signed_in_browser_and_csrf_token() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let (_, session) = start_email_enrollment(&server, &tenant).await;
    let owner = server
        .browser_with_session(&tenant.owner, SessionPrincipal::Account, None)
        .await;

    server
        .post(format!("/enroll/{}", session.session_id))
        .header("cookie", "mttx_csrf=a")
        .header("x-csrf-token", "a")
        .json(json!({ "decision": "approve" }))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "not-signed-in");
    server
        .post(format!("/enroll/{}", session.session_id))
        .header(
            "cookie",
            format!("mttx_session={}", owner.session.as_deref().unwrap()),
        )
        .json(json!({ "decision": "approve" }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "csrf-failed");
}

#[tokio::test]
async fn token_sessions_are_not_approved_in_the_browser() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let session = started(
        &server,
        &EnrollmentStart::token(&token, ManagementMode::DeviceOwner),
    )
    .await;
    let owner = server
        .browser_with_session(&tenant.owner, SessionPrincipal::Account, None)
        .await;

    owner
        .post(format!("/enroll/{}", session.session_id))
        .json(json!({ "decision": "approve" }))
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "token-enrollment");
}

#[tokio::test]
async fn email_enrollment_needs_a_tenant_for_the_email_domain() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;

    server
        .start_enrollment(&EnrollmentStart::email(
            "alice@unknown.example.test",
            ManagementMode::WorkProfile,
        ))
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    // The domain part matches case-insensitively.
    started(
        &server,
        &EnrollmentStart::email(
            &format!("alice@{}", android_domain(&tenant.id).to_ascii_uppercase()),
            ManagementMode::WorkProfile,
        ),
    )
    .await;
}

// ---------------------------------------------------------------------------
// Admin enrollment API
// ---------------------------------------------------------------------------

#[tokio::test]
async fn admin_enrollment_returns_a_token_that_enrolls_a_device() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;

    let created = server
        .post(format!("/api/v1/tenants/{}/enrollments", tenant.id))
        .bearer(&tenant.token)
        .json(json!({ "platform": "android" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();

    let token = created["token"].as_str().unwrap();
    assert!(token.starts_with("mtenr_"));
    assert!(
        created["url"]
            .as_str()
            .unwrap()
            .contains("&mode=device_owner")
    );
    assert_eq!(
        created["android"]["provisioning_extras"]["token"],
        created["token"]
    );
    // Parse the link the way the device app does.
    match android_dm_protocol::parse_enroll_uri(created["url"].as_str().unwrap()).unwrap() {
        android_dm_protocol::EnrollLink::Token { token: linked, .. } => assert_eq!(linked, token),
        other => panic!("unexpected link {other:?}"),
    }
    let start = EnrollmentStart::token(token, ManagementMode::DeviceOwner);
    let session = started(&server, &start).await;
    server
        .finish_enrollment(&start, &session.session_id, &session.code.unwrap())
        .await;
}

#[tokio::test]
async fn admin_enrollment_tokens_only_enroll_the_configured_mode() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .deploy(
            &tenant,
            &android_config(&tenant, ManagementMode::WorkProfile, vec![]),
        )
        .await;

    let created = server
        .post(format!("/api/v1/tenants/{}/enrollments", tenant.id))
        .bearer(&tenant.token)
        .json(json!({ "platform": "android" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();

    assert_eq!(created["android"]["mode"], "work_profile");
    server
        .start_enrollment(&EnrollmentStart::token(
            created["token"].as_str().unwrap(),
            ManagementMode::DeviceOwner,
        ))
        .await
        .assert_error(StatusCode::BAD_REQUEST, "mode-mismatch");
}

#[tokio::test]
async fn admin_enrollment_expiry_is_clamped_to_between_a_minute_and_a_day() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let create = |seconds: u64| {
        server
            .post(format!("/api/v1/tenants/{}/enrollments", tenant.id))
            .bearer(&tenant.token)
            .json(json!({ "platform": "android", "expires_in_seconds": seconds }))
    };

    let before = Timestamp::now();
    let short = create(1)
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let long = create(10 * 24 * 3600)
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();

    let expires = |value: &serde_json::Value| -> Timestamp {
        serde_json::from_value(value["expires_at"].clone()).unwrap()
    };
    assert!(expires(&short) >= before.add_seconds(60));
    assert!(expires(&short) <= Timestamp::now().add_seconds(60));
    assert!(expires(&long) <= Timestamp::now().add_days(1));
    assert!(expires(&long) >= before.add_days(1));
}

#[tokio::test]
async fn admin_enrollment_needs_enrollment_configured_in_the_active_deployment() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let create = |platform: &str| {
        server
            .post(format!("/api/v1/tenants/{}/enrollments", tenant.id))
            .bearer(&tenant.token)
            .json(json!({ "platform": platform }))
    };

    create("android")
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "enrollment-disabled");

    server
        .deploy(&tenant, &mttx_testkit::config_json(&tenant))
        .await;
    create("android")
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "android-enrollment-disabled");
    create("apple")
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "apple-enrollment-disabled");
}

#[tokio::test]
async fn admin_enrollment_needs_the_enrollments_scope_and_tenant_access() {
    let server = TestServer::new().await;
    let tenant = server.android_tenant().await;
    let other = server.tenant_named("Other").await;
    let read_only = server
        .token_for(&tenant.owner, "devices:read devices:manage")
        .await;
    let path = format!("/api/v1/tenants/{}/enrollments", tenant.id);

    server
        .post(&path)
        .bearer(&read_only)
        .json(json!({ "platform": "android" }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-scope");
    server
        .post(&path)
        .bearer(&other.token)
        .json(json!({ "platform": "android" }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
}
