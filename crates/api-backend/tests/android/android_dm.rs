#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! The admin API for Android devices: listing, device actions and removal.

#![allow(clippy::unwrap_used)]

use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    Command, CommandAck, CommandId, CommandOutcome, DeviceId, MDM_PREFIX, SyncResponse,
};
use mttx_config_schema::ResolvedConfig;
use mttx_domain::CertificateId;
use mttx_testkit::{
    AndroidDevice, Credential, StatusCode, TestResponse, TestResponseExt, TestServer, TestTenant,
    camera_policy, minimal_config, unique_email,
};
use serde_json::{Value, json};

fn android_config(tenant: &TestTenant, mode: ManagementMode, policies: Vec<Value>) -> Value {
    json!({
        "tenant": {
            "id": tenant.id.as_str(),
            "name": "Acme",
            "access": [{ "provider": "mattrax", "email": tenant.owner.as_str(), "role": "administrator" }],
            "android": { "enrollment": { "mode": mode.as_str() } },
        },
        "policies": policies,
    })
}

async fn android_tenant(server: &TestServer) -> TestTenant {
    tenant_in_mode(server, ManagementMode::DeviceOwner).await
}

/// A tenant whose Android enrollments use `mode`. A tenant has one mode.
async fn tenant_in_mode(server: &TestServer, mode: ManagementMode) -> TestTenant {
    let tenant = server.tenant().await;
    let config = android_config(&tenant, mode, vec![camera_policy()]);
    server.deploy(&tenant, &config).await;
    tenant
}

async fn members(
    server: &TestServer,
    tenant: &TestTenant,
    roles: &[(&str, &[&str])],
) -> Vec<Credential> {
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    let emails: Vec<_> = roles.iter().map(|_| unique_email("member")).collect();
    config["tenant"]["roles"] = roles
        .iter()
        .map(|(role, permissions)| ((*role).to_owned(), json!(permissions)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    for ((role, _), email) in roles.iter().zip(&emails) {
        config["tenant"]["access"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "provider": "mattrax", "email": email.as_str(), "role": role }));
    }
    let config: ResolvedConfig = serde_json::from_value(config).unwrap();
    server.activate_config(&tenant.id, &config).await;
    let mut credentials = Vec::new();
    for email in &emails {
        credentials.push(server.session_for(email).await);
    }
    credentials
}

async fn enrolled(server: &TestServer, mode: ManagementMode) -> (TestTenant, AndroidDevice) {
    let tenant = android_tenant(server).await;
    let device = server.enroll_android(&tenant, mode).await;
    (tenant, device)
}

async fn request_action(
    server: &TestServer,
    tenant: &TestTenant,
    device: &AndroidDevice,
    action: Value,
) -> TestResponse {
    server
        .post_as(format!("{}/actions", device.api_path()), &tenant.token)
        .json(action)
        .send()
        .await
}

async fn queued(
    server: &TestServer,
    tenant: &TestTenant,
    device: &AndroidDevice,
    action: Value,
) -> String {
    request_action(server, tenant, device, action)
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn get_action(
    server: &TestServer,
    tenant: &TestTenant,
    device: &AndroidDevice,
    id: &str,
) -> Value {
    server
        .get_as(format!("{}/actions/{id}", device.api_path()), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()
}

async fn cancel(
    server: &TestServer,
    tenant: &TestTenant,
    device: &AndroidDevice,
    id: &str,
) -> TestResponse {
    server
        .delete_as(format!("{}/actions/{id}", device.api_path()), &tenant.token)
        .send()
        .await
}

async fn sync_with_acks(
    server: &TestServer,
    device: &AndroidDevice,
    acks: Vec<(String, CommandOutcome, Option<&str>)>,
) -> SyncResponse {
    let mut request = device.sync_request();
    request.command_acks = acks
        .into_iter()
        .map(|(id, outcome, detail)| CommandAck {
            id: CommandId::parse(&id).expect("command ID"),
            outcome,
            detail: detail.map(str::to_owned),
        })
        .collect();
    server
        .sync(device, &request)
        .await
        .assert_status(StatusCode::OK)
        .json()
}

async fn available_actions(
    server: &TestServer,
    tenant: &TestTenant,
    device: &AndroidDevice,
) -> Value {
    server
        .get_as(device.api_path(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()["available_actions"]
        .clone()
}

async fn create_apple_device(server: &TestServer, tenant: &TestTenant, id: &str) -> String {
    let now = mttx_testkit::now();
    let certificate = server
        .depot()
        .apple_certificate_create(mttx_depot::NewAppleIssuedCertificate {
            id: CertificateId::from_label(&format!("cert-{id}")),
            tenant_id: tenant.id.clone(),
            device_id: None,
            serial: format!("serial-{id}"),
            issuer_id: "issuer".to_owned(),
            certificate_chain_pem: "chain".to_owned(),
            issued_at: now,
            expires_at: now.add_days(1),
            binding: mttx_depot::AppleCertificateBinding {
                enrolled_user: None,
                udid: format!("UDID-{id}"),
                serial_number: format!("SER-{id}"),
            },
        })
        .await
        .unwrap();
    let grant = mttx_api_backend::http::sign_in::auth::device_grant(
        &server.authority(),
        DeviceId::from_label(id),
        mttx_domain::DevicePlatform::Apple,
        tenant.id.clone(),
        None,
    );
    let outcome = server
        .depot()
        .apple_device_authenticate(
            &grant,
            mttx_depot::AppleAuthenticateInput {
                udid: format!("UDID-{id}"),
                certificate_id: certificate.id,
                tenant_max_devices: None,
                device_name: Some(id.to_owned()),
                model: Some("iPhone15,2".to_owned()),
                model_identifier: None,
                product_name: Some("iPhone".to_owned()),
                os_version: Some("18.1".to_owned()),
                build_version: None,
                serial_number: Some(format!("SER-{id}")),
                now,
            },
        )
        .await
        .unwrap();
    let mttx_depot::AppleAuthenticateOutcome::Authenticated(device) = outcome else {
        panic!("Apple device was not authenticated: {outcome:?}");
    };
    device.id.to_string()
}

async fn list_ids(
    server: &TestServer,
    tenant: &TestTenant,
    query: &str,
) -> (Vec<String>, Option<String>) {
    let page = server
        .get_as(
            format!("/api/v1/tenants/{}/devices?{query}", tenant.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let ids = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .collect();
    (ids, page["next_cursor"].as_str().map(str::to_owned))
}

#[tokio::test]
async fn device_list_pages_through_android_and_apple_devices_in_id_order() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = android_tenant(&server).await;
    let mut expected = vec![
        server
            .enroll_android(&tenant, ManagementMode::DeviceOwner)
            .await
            .id
            .to_string(),
        server
            .enroll_android(&tenant, ManagementMode::DeviceOwner)
            .await
            .id
            .to_string(),
        create_apple_device(&server, &tenant, "aaa-device").await,
        create_apple_device(&server, &tenant, "mmm-device").await,
        create_apple_device(&server, &tenant, "zzz-device").await,
    ];
    expected.sort();

    for limit in [1, 2, 3, 5] {
        let mut seen = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let query = match &cursor {
                Some(cursor) => format!("limit={limit}&cursor={cursor}"),
                None => format!("limit={limit}"),
            };
            let (ids, next) = list_ids(&server, &tenant, &query).await;
            assert!(ids.len() <= limit, "page larger than limit {limit}");
            seen.extend(ids);
            match next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(seen, expected, "limit {limit}");
    }
}

#[tokio::test]
async fn device_list_filters_by_platform_mode_and_state() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = android_tenant(&server).await;
    let owner = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;
    let profile = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;
    let apple = create_apple_device(&server, &tenant, "apple-device").await;
    server
        .mdm_post(format!("{MDM_PREFIX}/unenroll/request"))
        .device(&profile)
        .send()
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(
        list_ids(&server, &tenant, "platform=apple").await.0,
        vec![apple.clone()]
    );
    assert_eq!(
        list_ids(&server, &tenant, "mode=device_owner").await.0,
        vec![owner.id.to_string(), profile.id.to_string()]
    );
    assert_eq!(
        list_ids(&server, &tenant, "platform=android&state=unenrolled")
            .await
            .0,
        vec![profile.id.to_string()]
    );
    // Only Apple has an enrolling state; only Android has unenroll_unconfirmed.
    assert_eq!(
        list_ids(&server, &tenant, "state=enrolling").await.0,
        vec![apple]
    );
    assert!(
        list_ids(&server, &tenant, "state=unenroll_unconfirmed")
            .await
            .0
            .is_empty()
    );
}

#[tokio::test]
async fn devices_are_invisible_to_other_tenants() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;
    let other = android_tenant(&server).await;
    let action = queued(&server, &tenant, &device, json!({ "type": "lock" })).await;

    assert!(list_ids(&server, &other, "").await.0.is_empty());
    server
        .get_as(device.api_path(), &other.token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
    let through_other_tenant = format!("/api/v1/tenants/{}/devices/{}", other.id, device.id);
    server
        .get_as(&through_other_tenant, &other.token)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "device-not-found");
    server
        .delete_as(
            format!("{through_other_tenant}/actions/{action}"),
            &other.token,
        )
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "device-not-found");
    let sibling = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;
    server
        .get_as(
            format!("{}/actions/{action}", sibling.api_path()),
            &tenant.token,
        )
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "action-not-found");
}

#[tokio::test]
async fn reading_devices_and_managing_actions_need_their_permissions() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;
    let action = queued(&server, &tenant, &device, json!({ "type": "sync" })).await;
    let credentials = members(
        &server,
        &tenant,
        &[
            ("reader", &["devices:read"]),
            ("deployments-reader", &["deployments:read"]),
        ],
    )
    .await;
    let (read_only, no_devices) = (&credentials[0], &credentials[1]);

    server
        .get_as(device.api_path(), read_only)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get_as(device.api_path(), no_devices)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    for request in [
        server
            .post_as(format!("{}/actions", device.api_path()), read_only)
            .json(json!({ "type": "lock" })),
        server.get_as(format!("{}/actions/{action}", device.api_path()), read_only),
        server.delete_as(format!("{}/actions/{action}", device.api_path()), read_only),
        server.delete_as(device.api_path(), read_only),
    ] {
        request
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    }
}

#[tokio::test]
async fn available_actions_depend_on_the_management_mode() {
    let server = TestServer::builder().fake_oidc().build().await;
    let owner_tenant = tenant_in_mode(&server, ManagementMode::DeviceOwner).await;
    let owner = server
        .enroll_android(&owner_tenant, ManagementMode::DeviceOwner)
        .await;
    let profile_tenant = tenant_in_mode(&server, ManagementMode::WorkProfile).await;
    let profile = server
        .enroll_android(&profile_tenant, ManagementMode::WorkProfile)
        .await;

    assert_eq!(
        available_actions(&server, &owner_tenant, &owner).await,
        json!(["sync", "restart", "lock", "wipe", "unenroll"])
    );
    assert_eq!(
        available_actions(&server, &profile_tenant, &profile).await,
        json!(["sync", "lock", "wipe", "unenroll"])
    );
    request_action(
        &server,
        &profile_tenant,
        &profile,
        json!({ "type": "restart" }),
    )
    .await
    .assert_error(StatusCode::CONFLICT, "action-unsupported");
}

#[tokio::test]
async fn unsupported_actions_and_parameters_are_refused() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;

    for action in [
        json!({ "type": "shutdown" }),
        json!({ "type": "clear_passcode" }),
        json!({ "type": "enable_lost_mode", "message": "Lost" }),
        json!({ "type": "lock", "message": "Lost" }),
        json!({ "type": "lock", "phone_number": "+1 555 0100" }),
    ] {
        request_action(&server, &tenant, &device, action.clone())
            .await
            .assert_error(StatusCode::CONFLICT, "action-unsupported");
    }
    let detail = server
        .get_as(device.api_path(), &tenant.token)
        .send()
        .await
        .json_value();
    assert_eq!(detail["pending_actions"], 0);
}

#[tokio::test]
async fn an_action_type_can_be_pending_only_once() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;

    let lock = queued(&server, &tenant, &device, json!({ "type": "lock" })).await;
    request_action(&server, &tenant, &device, json!({ "type": "lock" }))
        .await
        .assert_error(StatusCode::CONFLICT, "action-pending");
    queued(&server, &tenant, &device, json!({ "type": "sync" })).await;

    cancel(&server, &tenant, &device, &lock)
        .await
        .assert_status(StatusCode::OK);
    queued(&server, &tenant, &device, json!({ "type": "lock" })).await;
}

#[tokio::test]
async fn actions_are_delivered_in_request_order_and_finished_by_acknowledgements() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;
    let lock = queued(&server, &tenant, &device, json!({ "type": "lock" })).await;
    let restart = queued(&server, &tenant, &device, json!({ "type": "restart" })).await;
    let sync = queued(&server, &tenant, &device, json!({ "type": "sync" })).await;

    let delivered = sync_with_acks(&server, &device, vec![]).await;
    assert_eq!(
        delivered.commands,
        vec![
            Command::Lock {
                id: CommandId::parse(&lock).expect("command ID")
            },
            Command::Restart {
                id: CommandId::parse(&restart).expect("command ID")
            },
            Command::Sync {
                id: CommandId::parse(&sync).expect("command ID")
            },
        ]
    );
    let action = get_action(&server, &tenant, &device, &sync).await;
    assert!(action["delivered_at"].is_string());
    assert!(action["completed_at"].is_null());

    let again = sync_with_acks(
        &server,
        &device,
        vec![(lock.clone(), CommandOutcome::Received, None)],
    )
    .await;
    assert_eq!(again.commands.len(), 2, "the received lock is not resent");

    sync_with_acks(
        &server,
        &device,
        vec![
            (lock.clone(), CommandOutcome::Completed, None),
            (restart.clone(), CommandOutcome::Failed, Some("busy")),
            (sync.clone(), CommandOutcome::Unsupported, None),
        ],
    )
    .await;
    let lock = get_action(&server, &tenant, &device, &lock).await;
    assert!(lock["acknowledged_at"].is_string());
    assert!(lock["completed_at"].is_string());
    let restart = get_action(&server, &tenant, &device, &restart).await;
    assert!(restart["failed_at"].is_string());
    assert_eq!(restart["error"], "busy");
    let sync = get_action(&server, &tenant, &device, &sync).await;
    assert_eq!(sync["error"], "unsupported");
    assert!(
        sync_with_acks(&server, &device, vec![])
            .await
            .commands
            .is_empty()
    );

    // A late acknowledgement does not reopen a finished action.
    sync_with_acks(
        &server,
        &device,
        vec![(
            lock["id"].as_str().unwrap().to_owned(),
            CommandOutcome::Failed,
            Some("late"),
        )],
    )
    .await;
    let lock = get_action(&server, &tenant, &device, lock["id"].as_str().unwrap()).await;
    assert!(lock["failed_at"].is_null());
}

#[tokio::test]
async fn a_device_cannot_acknowledge_another_devices_commands() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;
    let other = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;
    let wipe = queued(&server, &tenant, &device, json!({ "type": "wipe" })).await;

    sync_with_acks(
        &server,
        &other,
        vec![(wipe.clone(), CommandOutcome::Completed, None)],
    )
    .await;

    let action = get_action(&server, &tenant, &device, &wipe).await;
    assert!(action["completed_at"].is_null());
    let detail = server
        .get_as(device.api_path(), &tenant.token)
        .send()
        .await
        .json_value();
    assert_eq!(detail["state"], "enrolled");
}

#[tokio::test]
async fn only_unacknowledged_actions_can_be_cancelled() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;
    let restart = queued(&server, &tenant, &device, json!({ "type": "restart" })).await;

    let cancelled = cancel(&server, &tenant, &device, &restart)
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert!(cancelled["cancelled_at"].is_string());
    cancel(&server, &tenant, &device, &restart)
        .await
        .assert_error(StatusCode::CONFLICT, "action-not-cancellable");
    assert!(
        sync_with_acks(&server, &device, vec![])
            .await
            .commands
            .is_empty()
    );

    let lock = queued(&server, &tenant, &device, json!({ "type": "lock" })).await;
    sync_with_acks(&server, &device, vec![]).await;
    let delivered = cancel(&server, &tenant, &device, &lock)
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(delivered["state"], "cancelled");

    let restart = queued(&server, &tenant, &device, json!({ "type": "restart" })).await;
    sync_with_acks(&server, &device, vec![]).await;
    sync_with_acks(
        &server,
        &device,
        vec![(restart.clone(), CommandOutcome::Received, None)],
    )
    .await;
    cancel(&server, &tenant, &device, &restart)
        .await
        .assert_error(StatusCode::CONFLICT, "action-already-delivered");

    let failing = queued(&server, &tenant, &device, json!({ "type": "lock" })).await;
    sync_with_acks(&server, &device, vec![]).await;
    sync_with_acks(
        &server,
        &device,
        vec![(failing.clone(), CommandOutcome::Received, None)],
    )
    .await;
    sync_with_acks(
        &server,
        &device,
        vec![(failing.clone(), CommandOutcome::Failed, Some("busy"))],
    )
    .await;
    cancel(&server, &tenant, &device, &failing)
        .await
        .assert_error(StatusCode::CONFLICT, "action-not-cancellable");

    cancel(
        &server,
        &tenant,
        &device,
        &CommandId::from_label("cmd_unknown").to_string(),
    )
    .await
    .assert_error(StatusCode::NOT_FOUND, "action-not-found");
}

#[tokio::test]
async fn a_failed_unenroll_returns_the_device_to_enrolled() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;
    let unenroll = queued(&server, &tenant, &device, json!({ "type": "unenroll" })).await;
    sync_with_acks(
        &server,
        &device,
        vec![(unenroll.clone(), CommandOutcome::Received, None)],
    )
    .await;

    sync_with_acks(
        &server,
        &device,
        vec![(unenroll, CommandOutcome::Failed, Some("admin blocked"))],
    )
    .await;

    let detail = server
        .get_as(device.api_path(), &tenant.token)
        .send()
        .await
        .json_value();
    assert_eq!(detail["state"], "enrolled");
}

#[tokio::test]
async fn an_unenrolled_device_accepts_no_actions() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;
    server
        .mdm_post(format!("{MDM_PREFIX}/unenroll/request"))
        .device(&device)
        .send()
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(
        available_actions(&server, &tenant, &device).await,
        json!([])
    );
    let refused = request_action(&server, &tenant, &device, json!({ "type": "lock" }))
        .await
        .assert_error(StatusCode::CONFLICT, "action-unsupported");
    assert!(
        refused.json_value()["detail"]
            .as_str()
            .unwrap()
            .contains("unenrolled")
    );
}

#[tokio::test]
async fn a_device_can_be_removed_only_after_it_unenrolls() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled(&server, ManagementMode::DeviceOwner).await;
    let action = queued(&server, &tenant, &device, json!({ "type": "lock" })).await;
    let remove = || server.delete_as(device.api_path(), &tenant.token);

    remove()
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "device-still-managed");
    server
        .mdm_post(format!("{MDM_PREFIX}/unenroll/report"))
        .device(&device)
        .send()
        .await
        .assert_status(StatusCode::OK);
    remove().send().await.assert_status(StatusCode::NO_CONTENT);

    server
        .get_as(device.api_path(), &tenant.token)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "device-not-found");
    server
        .get_as(
            format!("{}/actions/{action}", device.api_path()),
            &tenant.token,
        )
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "device-not-found");
    remove()
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "device-not-found");
    server
        .sync(&device, &device.sync_request())
        .await
        .assert_status(StatusCode::FORBIDDEN);
}
