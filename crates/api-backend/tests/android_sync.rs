#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! The Android management channel after enrollment: application-layer
//! authentication, manifest sync and unenrollment.

#![allow(clippy::unwrap_used)]

use std::net::IpAddr;

use android_dm_declarations::{DeclarationState, DeclarationStatus, Manifest, StatusReport};
use android_dm_policy::ManagementMode;
use android_dm_protocol::{CommandAck, CommandOutcome, MDM_PREFIX, ManifestChange, SyncResponse};
use mttx_domain::audit::{AuditActor, AuditData, AuditFilter, AuditKind, Outcome};
use mttx_domain::{DevicePlatform, Sha256};
use mttx_testkit::{
    AndroidDevice, StatusCode, TestServer, TestTenant, android_policy, camera_policy,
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
    let tenant = server.tenant().await;
    let config = android_config(&tenant, ManagementMode::DeviceOwner, vec![camera_policy()]);
    server.deploy(&tenant, &config).await;
    tenant
}

fn sync_path() -> String {
    format!("{MDM_PREFIX}/sync")
}

async fn enrolled_device(server: &TestServer) -> (TestTenant, AndroidDevice) {
    let tenant = android_tenant(server).await;
    let device = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;
    (tenant, device)
}

async fn synced(server: &TestServer, device: &AndroidDevice) -> SyncResponse {
    server
        .sync(device, &device.sync_request())
        .await
        .assert_status(StatusCode::OK)
        .json()
}

fn changed(response: &SyncResponse) -> (Manifest, Vec<android_dm_declarations::Declaration>) {
    match &response.manifest {
        ManifestChange::Changed {
            manifest,
            declarations,
        } => (manifest.clone(), declarations.clone()),
        other => panic!("expected a changed manifest, got {other:?}"),
    }
}

fn applied(manifest: &Manifest) -> StatusReport {
    StatusReport::new(
        manifest
            .declarations
            .iter()
            .map(|reference| DeclarationStatus {
                id: reference.id.clone(),
                token: reference.token.clone(),
                state: DeclarationState::Applied,
            })
            .collect(),
    )
}

#[tokio::test]
async fn sync_requires_a_signed_envelope_from_the_device() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (_, device) = enrolled_device(&server).await;
    let elsewhere = TestServer::builder().fake_oidc().build().await;
    let (_, foreign) = enrolled_device(&elsewhere).await;

    server
        .mdm_post(sync_path())
        .json(device.sync_request())
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-request");
    server
        .sync(&foreign, &foreign.sync_request())
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unknown-server-key");
    server
        .mdm_post(sync_path())
        .device(&device)
        .json(device.sync_request())
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn the_wake_channel_requires_a_signed_envelope() {
    let server = TestServer::builder().fake_oidc().build().await;
    server
        .mdm_get(format!("{MDM_PREFIX}/events"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "envelope-required");
}

#[tokio::test]
async fn devices_of_one_tenant_sync_only_their_own_tenants_policies() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (_, with_policy) = enrolled_device(&server).await;
    let empty_tenant = server.tenant_named("Empty").await;
    server
        .deploy(
            &empty_tenant,
            &android_config(&empty_tenant, ManagementMode::DeviceOwner, vec![]),
        )
        .await;
    let without_policy = server
        .enroll_android(&empty_tenant, ManagementMode::DeviceOwner)
        .await;

    let (_, declarations) = changed(&synced(&server, &with_policy).await);
    assert!(!declarations.is_empty());
    let (manifest, declarations) = changed(&synced(&server, &without_policy).await);
    assert!(manifest.declarations.is_empty());
    assert!(declarations.is_empty());
}

#[tokio::test]
async fn first_sync_sends_the_manifest_with_every_declaration() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (_, device) = enrolled_device(&server).await;

    let response = synced(&server, &device).await;

    let (manifest, declarations) = changed(&response);
    assert!(!manifest.declarations.is_empty());
    let mut sent: Vec<_> = declarations
        .iter()
        .map(|declaration| (declaration.id().clone(), declaration.token().clone()))
        .collect();
    sent.sort();
    let listed: Vec<_> = manifest
        .declarations
        .iter()
        .map(|reference| (reference.id.clone(), reference.token.clone()))
        .collect();
    assert_eq!(sent, listed);
    assert!(
        response.request_status,
        "no statuses have been reported yet"
    );
    assert!(!response.full_resync);
}

#[tokio::test]
async fn a_device_reporting_the_current_manifest_and_statuses_gets_nothing_new() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (_, device) = enrolled_device(&server).await;
    let (manifest, _) = changed(&synced(&server, &device).await);
    let report = applied(&manifest);

    let mut request = device.sync_request();
    request.manifest_token = Some(manifest.token.clone());
    request.status_token = Some(report.token.clone());
    request.statuses = Some(report.statuses.clone());
    let reported: SyncResponse = server
        .sync(&device, &request)
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(
        reported.manifest,
        ManifestChange::Unchanged {
            token: manifest.token.clone()
        }
    );
    assert!(!reported.request_status);
    assert_eq!(reported.status_ack, report.token);

    // Later syncs only send the status token.
    request.statuses = None;
    let quiet: SyncResponse = server.sync(&device, &request).await.json();
    assert!(!quiet.request_status);

    request.status_token = Some(Sha256::from_bytes(b"unknown statuses"));
    let mismatch: SyncResponse = server.sync(&device, &request).await.json();
    assert!(mismatch.request_status);
}

#[tokio::test]
async fn an_unknown_manifest_token_gets_the_full_manifest_again() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (_, device) = enrolled_device(&server).await;
    let (manifest, declarations) = changed(&synced(&server, &device).await);

    let mut request = device.sync_request();
    request.manifest_token = Some(Sha256::from_bytes(b"a manifest from a wiped server"));
    let response: SyncResponse = server
        .sync(&device, &request)
        .await
        .assert_status(StatusCode::OK)
        .json();

    assert!(response.full_resync);
    let (resent_manifest, resent) = changed(&response);
    assert_eq!(resent_manifest, manifest);
    assert_eq!(resent.len(), declarations.len());
}

#[tokio::test]
async fn a_new_deployment_sends_only_the_declarations_that_changed() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled_device(&server).await;
    let (before, _) = changed(&synced(&server, &device).await);

    server
        .deploy(
            &tenant,
            &android_config(
                &tenant,
                ManagementMode::DeviceOwner,
                vec![
                    camera_policy(),
                    android_policy(
                        "policies/bluetooth.yaml",
                        None,
                        json!({ "bluetoothDisabled": true }),
                    ),
                ],
            ),
        )
        .await;
    let mut request = device.sync_request();
    request.manifest_token = Some(before.token.clone());
    let response: SyncResponse = server.sync(&device, &request).await.json();

    let (after, declarations) = changed(&response);
    assert_ne!(after.token, before.token);
    assert!(!response.full_resync);
    assert!(!declarations.is_empty());
    for declaration in &declarations {
        assert!(
            !before
                .declarations
                .iter()
                .any(|reference| &reference.token == declaration.token()),
            "unchanged declaration {} was sent again",
            declaration.id()
        );
    }
}

#[tokio::test]
async fn sync_records_facts_statuses_and_check_in_time() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled_device(&server).await;
    let (manifest, _) = changed(&synced(&server, &device).await);
    let report = applied(&manifest);

    let mut request = device.sync_request();
    request.manifest_token = Some(manifest.token.clone());
    request.status_token = Some(report.token.clone());
    request.statuses = Some(report.statuses.clone());
    request.facts.os_version = Some("15".to_owned());
    server
        .sync(&device, &request)
        .await
        .assert_status(StatusCode::OK);

    let detail = server
        .get_as(device.api_path(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(detail["facts"]["os_version"], "15");
    assert_eq!(detail["compliance"]["converged"], true);
    assert_eq!(detail["compliance"]["issues"], json!([]));
    assert_eq!(detail["platform_details"]["type"], "android");
    assert_eq!(
        detail["declarations"].as_array().unwrap().len(),
        manifest.declarations.len()
    );
    assert!(detail["last_check_in_at"].is_string());
}

#[tokio::test]
async fn sync_rejects_a_malformed_body() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (_, device) = enrolled_device(&server).await;

    server
        .mdm_post(sync_path())
        .device(&device)
        .body("{\"facts\": 7}")
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-request");
}

#[tokio::test]
async fn a_device_unenrolled_by_its_user_can_no_longer_sync() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (_, device) = enrolled_device(&server).await;

    let response = server
        .mdm_post(format!("{MDM_PREFIX}/unenroll/request"))
        .device(&device)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(response["state"], "unenrolled");

    server
        .sync(&device, &device.sync_request())
        .await
        .assert_error(StatusCode::FORBIDDEN, "device-not-active");
}

#[tokio::test]
async fn an_unenrolling_device_keeps_syncing_until_it_reports_completion() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled_device(&server).await;
    let action = server
        .post_as(format!("{}/actions", device.api_path()), &tenant.token)
        .json(json!({ "type": "unenroll" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();

    let delivered = synced(&server, &device).await;
    assert_eq!(
        delivered.commands,
        vec![android_dm_protocol::Command::Unenroll {
            id: android_dm_protocol::CommandId::parse(action["id"].as_str().unwrap())
                .expect("command ID")
        }]
    );
    let mut ack = device.sync_request();
    ack.command_acks = vec![CommandAck {
        id: delivered.commands[0].id().clone(),
        outcome: CommandOutcome::Received,
        detail: None,
    }];
    server
        .sync(&device, &ack)
        .await
        .assert_status(StatusCode::OK);

    let detail = server
        .get_as(device.api_path(), &tenant.token)
        .send()
        .await
        .json_value();
    assert_eq!(detail["state"], "unenrolling");
    // Still allowed to talk to the server while unenrolling.
    server
        .sync(&device, &device.sync_request())
        .await
        .assert_status(StatusCode::OK);

    let report = server
        .mdm_post(format!("{MDM_PREFIX}/unenroll/report"))
        .device(&device)
        .json(json!({ "reason": "removed" }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(report["state"], "unenrolled");
    let action = server
        .get_as(
            format!(
                "{}/actions/{}",
                device.api_path(),
                action["id"].as_str().unwrap()
            ),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert!(action["completed_at"].is_string());
    server
        .sync(&device, &device.sync_request())
        .await
        .assert_error(StatusCode::FORBIDDEN, "device-not-active");
}

#[tokio::test]
async fn a_sync_reporting_a_failed_declaration_records_the_failure() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled_device(&server).await;
    let (manifest, _) = changed(&synced(&server, &device).await);
    let mut statuses = applied(&manifest).statuses;
    statuses[0].state = DeclarationState::Failed {
        code: "policy_rejected".to_owned(),
    };
    let report = StatusReport::new(statuses);
    let mut request = device.sync_request();
    request.manifest_token = Some(manifest.token.clone());
    request.status_token = Some(report.token.clone());
    request.statuses = Some(report.statuses.clone());
    server
        .sync(&device, &request)
        .await
        .assert_status(StatusCode::OK);

    let page = server
        .depot()
        .audit_list(&tenant.id, &AuditFilter::All, None, 500)
        .await
        .unwrap();
    let mut failed: Vec<_> = page
        .items
        .into_iter()
        .filter(|event| event.data.kind() == AuditKind::DeviceSync)
        .filter(|event| matches!(event.outcome, Outcome::Failure { .. }))
        .collect();
    assert_eq!(failed.len(), 1);
    let sync = failed.remove(0);
    assert_eq!(
        sync.actor,
        AuditActor::Device {
            device: device.id.clone(),
            platform: DevicePlatform::Android,
        }
    );
    assert_eq!(
        sync.outcome,
        Outcome::Failure {
            code: "settings_failed".to_owned(),
            message: "1 setting(s) failed to apply".to_owned(),
        }
    );
    let AuditData::DeviceSync {
        applied, failures, ..
    } = &sync.data
    else {
        panic!("a device.sync event");
    };
    assert_eq!(*applied as usize, manifest.declarations.len() - 1);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].code.as_deref(), Some("policy_rejected"));
}

#[tokio::test]
async fn a_check_in_records_the_address_the_device_connected_from() {
    let server = TestServer::builder().fake_oidc().build().await;
    let (tenant, device) = enrolled_device(&server).await;
    let peer: IpAddr = "198.51.100.23".parse().unwrap();
    server
        .mdm_post(sync_path())
        .from_peer(peer)
        .device(&device)
        .json(device.sync_request())
        .send()
        .await
        .assert_status(StatusCode::OK);

    let newest = server
        .depot()
        .audit_list(&tenant.id, &AuditFilter::All, None, 500)
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|event| event.data.kind() == AuditKind::DeviceSync)
        .expect("a device.sync event");
    assert_eq!(newest.origin.expect("an origin").ip.addr(), peer);
}
