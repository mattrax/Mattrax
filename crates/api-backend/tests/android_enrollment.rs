#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Android enrollment start and completion: discovery, token enrollment and
//! the email start check.

#![allow(clippy::unwrap_used)]

use android_dm_policy::ManagementMode;
use android_dm_protocol::envelope;
use android_dm_protocol::{
    DiscoveryDocument, EnrollmentSessionId, EnrollmentStartResponse, MDM_PREFIX,
    WELL_KNOWN_ENROLLMENT,
};
use mttx_api_backend::enrollment::enrollment_code;
use mttx_depot::NewEnrollmentSession;
use mttx_testkit::{
    EnrollmentStart, StatusCode, TestServer, TestTenant, android_domain, camera_policy,
};
use serde_json::{Value, json};

fn android_config(tenant: &TestTenant, mode: ManagementMode, policies: Vec<Value>) -> Value {
    json!({
        "tenant": {
            "id": tenant.id.as_str(),
            "name": "Acme",
            "domain": android_domain(&tenant.id),
            "access": [{ "provider": "server", "email": tenant.owner.as_str(), "role": "administrator" }],
            "android": { "enrollment": { "mode": mode.as_str() } },
        },
        "policies": policies,
    })
}

async fn android_tenant(server: &TestServer) -> TestTenant {
    let tenant = server.tenant().await;
    let config = android_config(&tenant, ManagementMode::DeviceOwner, vec![camera_policy()]);
    server.deploy(&tenant, &config).await;
    tenant
}

async fn new_server() -> TestServer {
    TestServer::builder()
        .login_claim("groups=mattrax-admins")
        .build()
        .await
}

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

#[tokio::test]
async fn discovery_finds_the_tenant_by_domain_case_insensitively() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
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
    assert!(!document.server_key_id.is_empty());
    assert!(!document.server_public_key_spki_b64.is_empty());
}

#[tokio::test]
async fn discovery_rejects_missing_invalid_and_unknown_domains() {
    let server = new_server().await;
    android_tenant(&server).await;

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
async fn token_enrollment_registers_the_enrolling_key() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;

    let device = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;

    assert_eq!(device.tenant, tenant.id);
    assert_eq!(device.mode, ManagementMode::DeviceOwner);
    let record = server
        .depot()
        .device_get(&tenant.id, &device.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, mttx_depot::DeviceState::Enrolled);
    assert_eq!(
        record.device_public_key_spki.as_deref(),
        Some(device.key.spki_b64.as_str())
    );
}

#[tokio::test]
async fn repeating_start_with_the_same_token_and_key_returns_the_same_session() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);

    let first = started(&server, &start).await;
    let second = started(&server, &start).await;

    assert_eq!(second.session_id, first.session_id);
    assert_eq!(second.code, first.code);
}

#[tokio::test]
async fn repeating_completion_returns_the_same_device() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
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
}

#[tokio::test]
async fn a_token_enrolls_only_one_device_even_with_sessions_started_in_parallel() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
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
            &second.complete_request(&second_session.session_id, &second_session.code.unwrap()),
        )
        .await
        .assert_error(StatusCode::GONE, "enrollment-token-expired");

    server
        .start_enrollment(&EnrollmentStart::token(&token, ManagementMode::DeviceOwner))
        .await
        .assert_error(StatusCode::GONE, "enrollment-token-expired");
}

#[tokio::test]
async fn unknown_and_expired_tokens_are_rejected() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
    let expired = server
        .enrollment_token_expiring(&tenant.id, None, mttx_testkit::now().add_seconds(-1))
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
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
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
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let mut start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    started(&server, &start).await;

    start.request.mode = ManagementMode::WorkProfile;
    let transcript = envelope::enrollment_start_transcript(
        ManagementMode::WorkProfile,
        &start.key.spki_b64,
        &start.request.pkce_challenge,
        &start.request.state,
        start.request.token.as_deref(),
        start.request.email.as_ref().map(|email| email.as_str()),
    );
    start.request.proof = start.key.sign(&transcript);
    server
        .start_enrollment(&start)
        .await
        .assert_error(StatusCode::BAD_REQUEST, "mode-mismatch");
}

#[tokio::test]
async fn start_rejects_malformed_requests() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
    let token = server.enrollment_token(&tenant.id, None).await;
    let valid = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let other_key = mttx_testkit::DeviceKey::generate();

    type Mutation<'a> = Box<dyn Fn(&mut android_dm_protocol::EnrollmentStartRequest) + 'a>;
    let cases: Vec<(&str, Mutation<'_>)> = vec![
        (
            "invalid-device-key",
            Box::new(|request| request.device_public_key_spki_b64 = "not base64!".to_owned()),
        ),
        (
            "invalid-device-key",
            Box::new(|request| request.device_public_key_spki_b64 = "AAAA".to_owned()),
        ),
        (
            "invalid-proof",
            Box::new(move |request| request.proof = other_key.sign(b"wrong")),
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
        if code == "invalid-request" {
            let transcript = envelope::enrollment_start_transcript(
                start.request.mode,
                &start.key.spki_b64,
                &start.request.pkce_challenge,
                &start.request.state,
                start.request.token.as_deref(),
                start.request.email.as_ref().map(|email| email.as_str()),
            );
            start.request.proof = start.key.sign(&transcript);
        }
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
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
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

    let mut wrong_verifier = start.complete_request(&session.session_id, &code);
    wrong_verifier.pkce_verifier = "another-verifier".to_owned();
    start.resign_complete(&session.session_id, &mut wrong_verifier);
    server
        .complete_enrollment(&session.session_id, &wrong_verifier)
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-grant");
    server
        .complete_enrollment(
            &session.session_id,
            &start.complete_request(&session.session_id, &other.code.unwrap()),
        )
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-grant");
    server
        .complete_enrollment(
            &mttx_testkit::new_id::<EnrollmentSessionId>(),
            &start.complete_request(&session.session_id, &code),
        )
        .await
        .assert_error(StatusCode::NOT_FOUND, "session-not-found");

    server
        .finish_enrollment(&start, &session.session_id, &code)
        .await;
}

#[tokio::test]
async fn an_expired_session_cannot_be_completed() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;
    let start = EnrollmentStart::token("unused", ManagementMode::DeviceOwner);
    let session_id = mttx_testkit::new_id::<EnrollmentSessionId>();
    let now = mttx_testkit::now();
    server
        .depot()
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.id.clone(),
            mode: ManagementMode::DeviceOwner,
            device_public_key_spki: start.key.spki_b64.clone(),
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
        .complete_enrollment(&session_id, &start.complete_request(&session_id, &code))
        .await
        .assert_error(StatusCode::GONE, "session-expired");
}

#[tokio::test]
async fn email_enrollment_needs_a_tenant_for_the_email_domain() {
    let server = new_server().await;
    let tenant = android_tenant(&server).await;

    server
        .start_enrollment(&EnrollmentStart::email(
            "alice@unknown.example.test",
            ManagementMode::WorkProfile,
        ))
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    started(
        &server,
        &EnrollmentStart::email(
            &format!("alice@{}", android_domain(&tenant.id).to_ascii_uppercase()),
            ManagementMode::WorkProfile,
        ),
    )
    .await;
}
