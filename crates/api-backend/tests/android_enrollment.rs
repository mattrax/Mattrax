#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Android enrollment (part 05): the enrollment URL, the browser approval,
//! and completion with the device key's proof.

#![allow(clippy::unwrap_used)]

use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    DiscoveryDocument, EnrollmentStartResponse, MDM_PREFIX, WELL_KNOWN_ENROLLMENT, envelope,
};
use mttx_testkit::{
    EnrollmentStart, StatusCode, TestResponseExt, TestServer, TestTenant, android_config,
    camera_policy, unique_email,
};
use serde_json::json;

async fn started(server: &TestServer, start: &EnrollmentStart) -> EnrollmentStartResponse {
    server
        .start_enrollment(start)
        .await
        .assert_status(StatusCode::OK)
        .json()
}

/// A tenant whose device limit is `max_devices`.
async fn tenant_with_limit(server: &TestServer, max_devices: u32) -> TestTenant {
    let tenant = server.tenant().await;
    let mut config = android_config(&tenant, ManagementMode::DeviceOwner, vec![camera_policy()]);
    config["tenant"]["max_devices"] = json!(max_devices);
    server.deploy(&tenant, &config).await;
    tenant
}

#[tokio::test]
async fn the_enrollment_url_offers_the_tenant_without_signing_in() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id).await;
    let info = server
        .get(format!("/api/v1/enrollments/{token}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(info["tenant"]["id"], json!(tenant.id.as_str()));
    assert_eq!(info["android"], json!(true));
    assert_eq!(info["apple"], json!(false));
    let key = server.state.management_key.info().await.unwrap();
    assert_eq!(
        info["android_key_pin"],
        json!(envelope::spki_pin_b64(&key.public_key_spki_b64).unwrap())
    );
    server
        .get("/api/v1/enrollments/mtenr_unknown")
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "enrollment-not-found");
}

async fn discover(server: &TestServer, query: &str) -> mttx_testkit::MdmResponse {
    server
        .mdm_get(format!("{WELL_KNOWN_ENROLLMENT}?{query}"))
        .send()
        .await
}

#[tokio::test]
async fn the_enrollment_url_token_discovers_the_server_key_and_the_tenants_mode() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.tenant().await;
    let config = android_config(&tenant, ManagementMode::WorkProfile, vec![camera_policy()]);
    server.deploy(&tenant, &config).await;
    let token = server.enrollment_token(&tenant.id).await;
    let info = server
        .get(format!("/api/v1/enrollments/{token}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();

    let document: DiscoveryDocument = discover(&server, &format!("token={token}"))
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(document.tenant_id, tenant.id);
    assert_eq!(document.domain, None);
    assert_eq!(document.supported_modes, vec![ManagementMode::WorkProfile]);
    assert_eq!(
        document.enrollment_session_url,
        format!("{}{MDM_PREFIX}/enroll/sessions", document.server_url)
    );
    assert_eq!(
        json!(envelope::spki_pin_b64(&document.server_public_key_spki_b64).unwrap()),
        info["android_key_pin"]
    );

    let session = started(
        &server,
        &EnrollmentStart::token(&token, ManagementMode::WorkProfile),
    )
    .await;
    assert_eq!(session.tenant_id, tenant.id);
    assert_eq!(
        session.server_public_key_spki_b64,
        document.server_public_key_spki_b64
    );
}

#[tokio::test]
async fn discovery_refuses_unknown_tokens_disabled_tenants_and_ambiguous_queries() {
    let server = TestServer::builder().fake_oidc().build().await;
    discover(&server, "token=mtenr_unknown")
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    let disabled = server.tenant().await;
    let disabled_token = server.enrollment_token(&disabled.id).await;
    discover(&server, &format!("token={disabled_token}"))
        .await
        .assert_error(StatusCode::CONFLICT, "android-enrollment-disabled");
    let info = server
        .get(format!("/api/v1/enrollments/{disabled_token}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(info["android"], json!(false));
    assert_eq!(info["android_key_pin"], json!(null));
    for query in ["", "token=a&token=b", "token=a&domain=example.com"] {
        discover(&server, query)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn rotating_the_token_stops_the_old_enrollment_url() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.android_tenant().await;
    let old = server.enrollment_token(&tenant.id).await;
    let rotated = server
        .post_as(
            format!("/api/v1/tenants/{}/enrollment/rotate", tenant.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let new = rotated["url"]
        .as_str()
        .expect("url")
        .rsplit('/')
        .next()
        .expect("token")
        .to_owned();
    assert_ne!(new, old);
    server
        .get(format!("/api/v1/enrollments/{old}"))
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .get(format!("/api/v1/enrollments/{new}"))
        .send()
        .await
        .assert_status(StatusCode::OK);
    discover(&server, &format!("token={old}"))
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    server
        .start_enrollment(&EnrollmentStart::token(&old, ManagementMode::DeviceOwner))
        .await
        .assert_error(StatusCode::NOT_FOUND, "enrollment-not-found");
    discover(&server, &format!("token={new}"))
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn an_approved_enrollment_records_the_device_and_its_user() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.android_tenant().await;
    let device = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;
    assert_eq!(device.enrolled.mode, ManagementMode::DeviceOwner);
    let record = server
        .depot()
        .device_get(&tenant.id, &device.id)
        .await
        .expect("read device")
        .expect("device exists");
    let user = record.enrolled_user.expect("the approver is the user");
    assert_eq!(user.subject, tenant.owner.as_str());
}

#[tokio::test]
async fn completing_again_returns_the_same_device() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let session = started(&server, &start).await;
    server
        .approve_enrollment(
            session.session_id.as_str(),
            &session.user_code,
            &tenant.owner,
            "self",
        )
        .await
        .assert_status(StatusCode::OK);
    let first: android_dm_protocol::EnrollmentCompleteResponse = server
        .complete_enrollment(&tenant.id, session.session_id.as_str(), &start.key)
        .await
        .assert_status(StatusCode::OK)
        .json();
    let again: android_dm_protocol::EnrollmentCompleteResponse = server
        .complete_enrollment(&tenant.id, session.session_id.as_str(), &start.key)
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(first.device_id, again.device_id);
}

#[tokio::test]
async fn completion_waits_for_approval_and_stops_after_a_denial() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let session = started(&server, &start).await;
    server
        .complete_enrollment(&tenant.id, session.session_id.as_str(), &start.key)
        .await
        .assert_error(StatusCode::CONFLICT, "approval-pending");

    let denied = server
        .approve_enrollment(
            session.session_id.as_str(),
            "WRONG-CODE",
            &tenant.owner,
            "self",
        )
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(denied, json!("denied"));
    server
        .complete_enrollment(&tenant.id, session.session_id.as_str(), &start.key)
        .await
        .assert_error(StatusCode::GONE, "approval-gone");
}

#[tokio::test]
async fn completion_needs_the_proof_of_the_key_the_session_started_with() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let session = started(&server, &start).await;
    server
        .approve_enrollment(
            session.session_id.as_str(),
            &session.user_code,
            &tenant.owner,
            "self",
        )
        .await
        .assert_status(StatusCode::OK);

    let other_key = EnrollmentStart::token(&token, ManagementMode::DeviceOwner).key;
    server
        .complete_enrollment(&tenant.id, session.session_id.as_str(), &other_key)
        .await
        .assert_error(StatusCode::FORBIDDEN, "wrong-key");

    server
        .mdm_post(format!(
            "{MDM_PREFIX}/enroll/sessions/{}/complete",
            session.session_id.as_str()
        ))
        .json(json!({ "tenant_id": tenant.id, "proof": "not-a-proof" }))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "proof-invalid");
}

#[tokio::test]
async fn start_refuses_unknown_tokens_other_modes_and_unsigned_requests() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.android_tenant().await;
    let token = server.enrollment_token(&tenant.id).await;

    server
        .start_enrollment(&EnrollmentStart::token(
            "mtenr_unknown",
            ManagementMode::DeviceOwner,
        ))
        .await
        .assert_error(StatusCode::NOT_FOUND, "enrollment-not-found");
    server
        .start_enrollment(&EnrollmentStart::token(&token, ManagementMode::WorkProfile))
        .await
        .assert_error(StatusCode::CONFLICT, "enrollment-mode-mismatch");

    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let mut request = start.request();
    request.token = Some("mtenr_tampered".to_owned());
    server
        .mdm_post(format!("{MDM_PREFIX}/enroll/sessions"))
        .json(request)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "proof-invalid");
}

#[tokio::test]
async fn a_key_that_enrolled_cannot_enroll_again_through_another_approval() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.android_tenant().await;
    let device = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;
    let token = server.enrollment_token(&tenant.id).await;
    let mut start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    start.key = device.key.clone();
    let session = started(&server, &start).await;
    server
        .approve_enrollment(
            session.session_id.as_str(),
            &session.user_code,
            &tenant.owner,
            "self",
        )
        .await
        .assert_status(StatusCode::OK);
    server
        .complete_enrollment(&tenant.id, session.session_id.as_str(), &start.key)
        .await
        .assert_error(StatusCode::CONFLICT, "device-retired");
}

#[tokio::test]
async fn the_tenant_device_limit_is_enforced_at_completion() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = tenant_with_limit(&server, 1).await;
    server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;

    let token = server.enrollment_token(&tenant.id).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let session = started(&server, &start).await;
    server
        .approve_enrollment(
            session.session_id.as_str(),
            &session.user_code,
            &tenant.owner,
            "self",
        )
        .await
        .assert_status(StatusCode::OK);
    server
        .complete_enrollment(&tenant.id, session.session_id.as_str(), &start.key)
        .await
        .assert_error(StatusCode::CONFLICT, "device-limit-reached");
}

#[tokio::test]
async fn only_device_managers_can_enroll_a_shared_device() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.tenant().await;
    let member = unique_email("member");
    let mut config = android_config(&tenant, ManagementMode::DeviceOwner, vec![camera_policy()]);
    config["tenant"]["access"]
        .as_array_mut()
        .expect("access")
        .push(
            json!({ "provider": "mattrax", "email": member.as_str(), "role": "self-enrollment" }),
        );
    server.deploy(&tenant, &config).await;

    let token = server.enrollment_token(&tenant.id).await;
    let start = EnrollmentStart::token(&token, ManagementMode::DeviceOwner);
    let session = started(&server, &start).await;
    server
        .approve_enrollment(
            session.session_id.as_str(),
            &session.user_code,
            &member,
            "shared",
        )
        .await
        .assert_error(StatusCode::FORBIDDEN, "shared-needs-manage");
    server
        .approve_enrollment(
            session.session_id.as_str(),
            &session.user_code,
            &member,
            "self",
        )
        .await
        .assert_status(StatusCode::OK);
    let enrolled: android_dm_protocol::EnrollmentCompleteResponse = server
        .complete_enrollment(&tenant.id, session.session_id.as_str(), &start.key)
        .await
        .assert_status(StatusCode::OK)
        .json();
    let record = server
        .depot()
        .device_get(&tenant.id, &enrolled.device_id)
        .await
        .expect("read device")
        .expect("device exists");
    assert_eq!(record.enrolled_user.expect("user").subject, member.as_str());
}
