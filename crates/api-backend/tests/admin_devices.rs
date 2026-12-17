mod common;

use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{CertificateId, DeviceId, EnrollmentSessionId};
use http::StatusCode;
use mttx_api::Registration;
use mttx_api_backend::crypto;
use mttx_depot::{
    AppleAuthenticateInput, AppleDeviceState, CertificateKind, DeviceSyncUpdate,
    EnrollmentCompleteOutcome, EnrollmentCompletion, NewAppleIssuedCertificate,
    NewEnrollmentSession, NewIssuedCertificate,
};
use mttx_domain::{Email, TenantId};
use serde_json::{Value, json};

use common::*;

const SCOPES: &str = "tenants:read tenants:write devices:read devices:manage enrollments:create";

async fn create_tenant(app: &TestApp, token: &str) -> String {
    let (status, _, body) = post_json(
        app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {token}"))],
        json!({ "name": "Devices Tenant", "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    json(&body)["tenant"]["id"]
        .as_str()
        .expect("tenant id")
        .to_owned()
}

async fn seed_android_device(
    app: &TestApp,
    tenant: &TenantId,
    owner: &Email,
    mode: ManagementMode,
    facts: DeviceFacts,
) -> DeviceId {
    let now = app.state.now();
    let session_id = EnrollmentSessionId::generate();
    let csr = format!("csr-{}", session_id);
    app.state
        .depot
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.clone(),
            mode,
            csr_public_key_sha256: csr.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: None,
            email: None,
            expires_at: now.add_minutes(15),
            created_at: now,
        })
        .await
        .unwrap();
    app.state
        .depot
        .enrollment_session_authorize(&session_id, [7; 32], owner, now)
        .await
        .unwrap()
        .expect("session authorized");
    let device_id = DeviceId::generate();
    let certificate = NewIssuedCertificate {
        id: CertificateId::generate(),
        tenant_id: tenant.clone(),
        device_id: Some(device_id.clone()),
        serial: format!("serial-{device_id}"),
        issuer_id: "issuer-test".to_owned(),
        kind: CertificateKind::Device,
        certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
            .to_owned(),
        csr_public_key_sha256: Some(csr.clone()),
        issued_at: now,
        expires_at: now.add_days(365),
        activated_at: Some(now),
    };
    let outcome = app
        .state
        .depot
        .enrollment_complete(EnrollmentCompletion {
            session_id,
            device_id: device_id.clone(),
            mode,
            csr_public_key_sha256: csr,
            certificate,
            approved_by: Some(owner.clone()),
            token_sha256: None,
            now,
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        EnrollmentCompleteOutcome::Enrolled { .. }
    ));
    let synced = app
        .state
        .depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: device_id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts,
            command_acks: Vec::new(),
            last_error: Some("last device error".to_owned()),
            now: now.add_seconds(5),
        })
        .await
        .unwrap()
        .expect("seeded device sync");
    assert_eq!(synced.device.id, device_id);
    device_id
}

async fn seed_apple_device(app: &TestApp, tenant: &TenantId) -> String {
    let now = app.state.now();
    let certificate = app
        .state
        .depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apcert_test_1".to_owned(),
            tenant_id: tenant.clone(),
            device_id: None,
            serial: "APPLE-SERIAL-1".to_owned(),
            issuer_id: "apple-issuer".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now,
            expires_at: now.add_days(365),
        })
        .await
        .unwrap();
    let device = app
        .state
        .depot
        .apple_device_authenticate(AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-device-1".to_owned(),
            udid: "UDID-APPLE-1".to_owned(),
            certificate_id: certificate.id.clone(),
            enrollment_id: Some("enroll-1".to_owned()),
            device_name: Some("Bob iPad".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: Some("iPad14,3".to_owned()),
            product_name: Some("iPadOS".to_owned()),
            os_version: Some("18.1".to_owned()),
            build_version: Some("22B83".to_owned()),
            serial_number: Some("APPLE-SERIAL-1".to_owned()),
            now,
        })
        .await
        .unwrap();
    app.state
        .depot
        .apple_device_set_state(&tenant.clone(), &device.id, AppleDeviceState::Enrolled, now)
        .await
        .unwrap();
    device.id
}

#[tokio::test]
async fn enrollment_creation_admin_devices_and_android_unenroll_flow() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let alice = insert_access_token(&app, "alice@example.com", SCOPES).await;
    let bob = insert_access_token(&app, "bob@example.com", SCOPES).await;
    let tenant_text = create_tenant(&app, &alice).await;
    let tenant = TenantId::parse(&tenant_text).unwrap();
    let owner = Email::parse("alice@example.com").unwrap();
    let auth = format!("Bearer {alice}");
    let bob_auth = format!("Bearer {bob}");

    // Creating an Android enrollment token stores only its hash and returns
    // every delivery representation.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/enrollments/android"),
        &[("authorization", &auth)],
        json!({ "mode": "work_profile", "expires_in_seconds": 3600 }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let enrollment = json(&body);
    let token = enrollment["token"]
        .as_str()
        .expect("enrollment token")
        .to_owned();
    assert!(token.starts_with("mtenr_"));
    assert_eq!(enrollment["mode"], "work_profile");
    assert_eq!(
        enrollment["expires_at"],
        fixed_time().add_minutes(60).to_string()
    );
    assert_eq!(enrollment["server_url"], "https://localhost:9443");
    let ca_pin = enrollment["ca_pin"].as_str().expect("ca pin");
    assert!(!ca_pin.is_empty());
    let enroll_uri = enrollment["enroll_uri"].as_str().expect("enroll uri");
    assert!(enroll_uri.starts_with("mattrax://enroll?v=1&server="));
    assert!(enroll_uri.contains("mode=work_profile"));
    assert!(enroll_uri.contains(&format!("token={token}")));
    assert_eq!(enrollment["qr_payload"], enroll_uri);
    let extras = enrollment["provisioning_extras"].as_object().unwrap();
    assert_eq!(extras["server"], "https://localhost:9443");
    assert_eq!(extras["ca"], ca_pin);
    assert_eq!(extras["token"], token);
    assert_eq!(extras["mode"], "work_profile");
    let stored = app
        .state
        .depot
        .enrollment_token_get(&crypto::hash_secret(&token))
        .await
        .unwrap()
        .expect("stored enrollment token");
    assert_eq!(stored.tenant_id, tenant);
    assert_eq!(stored.mode, Some(ManagementMode::WorkProfile));
    assert_eq!(stored.created_at, fixed_time());
    assert_eq!(stored.expires_at, fixed_time().add_minutes(60));
    assert_eq!(stored.consumed_at, None);

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/enrollments/android"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let defaults = json(&body);
    assert_eq!(defaults["mode"], "device_owner");
    assert_eq!(
        defaults["expires_at"],
        fixed_time().add_minutes(15).to_string()
    );

    // Another owner cannot create enrollment tokens in Alice's tenant.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/enrollments/android"),
        &[("authorization", &bob_auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Seed one device per Android mode, plus one Apple device.
    let owner_device = seed_android_device(
        &app,
        &tenant,
        &owner,
        ManagementMode::DeviceOwner,
        DeviceFacts {
            os_version: Some("15".to_owned()),
            sdk_int: Some(35),
            management_mode: Some(ManagementMode::DeviceOwner),
            capabilities: ["play_services".to_owned()].into_iter().collect(),
        },
    )
    .await;
    let work_device = seed_android_device(
        &app,
        &tenant,
        &owner,
        ManagementMode::WorkProfile,
        DeviceFacts {
            os_version: Some("14".to_owned()),
            sdk_int: Some(34),
            management_mode: Some(ManagementMode::WorkProfile),
            capabilities: Default::default(),
        },
    )
    .await;
    let apple_id = seed_apple_device(&app, &tenant).await;

    // Lists support platform, mode, state, search and cursor filters.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?platform=android"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list = json(&body);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| item["platform"] == "android"));
    let ids: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&owner_device.as_str()) && ids.contains(&work_device.as_str()));

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?platform=android&mode=work_profile"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list = json(&body);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["id"], work_device.as_str());
    assert_eq!(list["items"][0]["mode"], "work_profile");
    assert_eq!(list["items"][0]["desired_manifest_token"], Value::Null);
    assert_eq!(list["items"][0]["last_error"], "last device error");

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?platform=android&state=revoked"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(json(&body)["items"].as_array().unwrap().is_empty());

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?platform=android&search=play_services"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list = json(&body);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["id"], owner_device.as_str());

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?platform=android&limit=1"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page = json(&body);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let cursor = page["next_cursor"]
        .as_str()
        .expect("next cursor")
        .to_owned();
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?platform=android&limit=1&cursor={cursor}"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let next = json(&body);
    assert_eq!(next["items"].as_array().unwrap().len(), 1);
    assert_ne!(next["items"][0]["id"], page["items"][0]["id"]);
    assert_eq!(next["next_cursor"], Value::Null);

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?platform=apple"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let apple_list = json(&body);
    assert_eq!(apple_list["items"].as_array().unwrap().len(), 1);
    assert_eq!(apple_list["items"][0]["id"], apple_id);
    assert_eq!(apple_list["items"][0]["platform"], "apple");
    assert_eq!(apple_list["items"][0]["name"], "Bob iPad");
    assert_eq!(apple_list["items"][0]["udid"], "UDID-APPLE-1");
    assert_eq!(apple_list["items"][0]["serial_number"], "APPLE-SERIAL-1");
    assert_eq!(apple_list["items"][0]["model"], "iPad14,3");

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?platform=apple&search=bob"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["items"].as_array().unwrap().len(), 1);
    let invalid_cursor = "x".repeat(129);
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices?cursor={invalid_cursor}"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["code"], "invalid-cursor");

    // Device detail includes facts, approval and certificate metadata.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{owner_device}"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let detail = json(&body);
    assert_eq!(detail["id"], owner_device.as_str());
    assert_eq!(detail["platform"], "android");
    assert_eq!(detail["mode"], "device_owner");
    assert_eq!(detail["state"], "enrolled");
    assert_eq!(detail["facts"]["os"], "android");
    assert_eq!(detail["facts"]["os_version"], "15");
    assert_eq!(detail["facts"]["sdk_int"], 35);
    assert_eq!(detail["facts"]["management_mode"], "device_owner");
    assert_eq!(detail["facts"]["capabilities"], json!(["play_services"]));
    assert_eq!(detail["approved_by"], "alice@example.com");
    assert_eq!(detail["declarations"], json!([]));
    assert!(
        detail["certificate"]["certificate_id"]
            .as_str()
            .unwrap()
            .starts_with("crt_")
    );
    assert_eq!(
        detail["certificate"]["serial"],
        format!("serial-{owner_device}")
    );
    assert_eq!(detail["certificate"]["revoked_at"], Value::Null);
    assert_eq!(detail["certificate"]["retired_at"], Value::Null);
    assert_eq!(detail["user_unenroll_allowed"], true);
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/missing-device"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(json(&body)["code"], "device-not-found");

    // User unenroll capability can be toggled and is reflected in list/detail.
    let (status, _, body) = send(
        &app,
        "PUT",
        &format!("/api/v1/tenants/{tenant_text}/devices/{owner_device}/user-unenroll"),
        &[
            ("authorization", &auth),
            ("content-type", "application/json"),
        ],
        Some(json!({ "allowed": false }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["user_unenroll_allowed"], false);
    let (status, _, body) = send(
        &app,
        "PUT",
        &format!("/api/v1/tenants/{tenant_text}/devices/{owner_device}/user-unenroll"),
        &[
            ("authorization", &auth),
            ("content-type", "application/json"),
        ],
        Some(json!({ "allowed": true }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["user_unenroll_allowed"], true);
    let (status, _, body) = send(
        &app,
        "PUT",
        &format!("/api/v1/tenants/{tenant_text}/devices/missing-device/user-unenroll"),
        &[
            ("authorization", &auth),
            ("content-type", "application/json"),
        ],
        Some(json!({ "allowed": true }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Queueing and cancelling unenroll updates the row and returns detail.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{owner_device}/unenroll"),
        &[("authorization", &auth)],
        json!({ "factory_reset": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let queued = json(&body);
    assert_eq!(queued["state"], "enrolled");
    assert_eq!(queued["unenroll_factory_reset"], true);
    assert_eq!(queued["unenroll_requested_at"], fixed_time().to_string());
    assert_eq!(queued["pending_commands"].as_array().unwrap().len(), 1);
    assert_eq!(
        queued["pending_commands"][0].as_str().unwrap().len(),
        4 + 26,
        "pending command id is a ULID"
    );

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{owner_device}/unenroll/cancel"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cancelled = json(&body);
    assert_eq!(cancelled["state"], "enrolled");
    assert_eq!(cancelled["pending_commands"], json!([]));
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{owner_device}/unenroll/cancel"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "unenroll-not-cancellable");
    assert!(body.contains("no pending unenroll command"), "{body}");

    // Once a sync delivers the command, it can no longer be cancelled.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{owner_device}/unenroll"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    app.state
        .depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: owner_device.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: fixed_time().add_seconds(10),
        })
        .await
        .unwrap()
        .expect("device sync");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{owner_device}/unenroll/cancel"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("already been delivered"), "{body}");

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/missing-device/unenroll"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/missing-device/unenroll/cancel"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Apple devices share the admin device endpoints and translate unenroll
    // into an Apple MDM command.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{apple_id}"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let apple_detail = json(&body);
    assert_eq!(apple_detail["platform"], "apple");
    assert_eq!(apple_detail["facts"]["os"], "ipados");
    assert_eq!(apple_detail["facts"]["os_version"], "18.1");
    assert_eq!(apple_detail["facts"]["model"], "iPad14,3");
    assert_eq!(apple_detail["facts"]["serial_number"], "APPLE-SERIAL-1");
    assert_eq!(apple_detail["facts"]["udid"], "UDID-APPLE-1");
    assert_eq!(apple_detail["certificate"]["serial"], "APPLE-SERIAL-1");

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{apple_id}/unenroll"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let apple_queued = json(&body);
    assert_eq!(apple_queued["state"], "unenrolling");
    assert_eq!(
        apple_queued["pending_commands"].as_array().unwrap().len(),
        1
    );
    let commands = app
        .state
        .depot
        .apple_command_list(&tenant, &apple_id)
        .await
        .unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].command_type, "unenroll");
    assert_eq!(commands[0].state, "queued");
    assert_eq!(commands[0].acknowledged_at, None);

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{apple_id}/unenroll"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "invalid-device-state");
    let (status, _, body) = send(
        &app,
        "PUT",
        &format!("/api/v1/tenants/{tenant_text}/devices/{apple_id}/user-unenroll"),
        &[
            ("authorization", &auth),
            ("content-type", "application/json"),
        ],
        Some(json!({ "allowed": true }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/devices/{apple_id}/unenroll/cancel"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}
