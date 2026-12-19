//! The Android management channel after enrollment: authentication with the
//! device certificate, manifest sync, certificate renewal and unenrollment.

#![allow(clippy::unwrap_used)]

use android_dm_declarations::{DeclarationState, DeclarationStatus, Manifest, StatusReport};
use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    CommandAck, CommandOutcome, ConfirmCertificateRequest, ConfirmCertificateResponse, MDM_PREFIX,
    ManifestChange, RenewCertificateRequest, RenewCertificateResponse, SyncResponse,
};
use mttx_domain::Sha256;
use mttx_testkit::{
    AndroidDevice, DeviceKey, MdmResponse, StatusCode, TestServer, TestTenant, android_config,
    android_policy, camera_policy, leaf_der,
};
use serde_json::json;

fn sync_path() -> String {
    format!("{MDM_PREFIX}/sync")
}

async fn enrolled_device(server: &TestServer) -> (TestTenant, AndroidDevice) {
    let tenant = server.android_tenant().await;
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

async fn renew(server: &TestServer, cert: &[u8], key: &DeviceKey) -> MdmResponse {
    server
        .mdm_post(format!("{MDM_PREFIX}/certificates/renew"))
        .renewal()
        .client_cert(cert)
        .json(&RenewCertificateRequest {
            csr_der_b64: key.csr_b64(),
            csr_public_key_sha256: key.pin.clone(),
            current_certificate_id: None,
        })
        .send()
        .await
}

async fn confirm(
    server: &TestServer,
    cert: &[u8],
    certificate_id: &android_dm_protocol::CertificateId,
) -> MdmResponse {
    server
        .mdm_post(format!("{MDM_PREFIX}/certificates/confirm"))
        .client_cert(cert)
        .json(&ConfirmCertificateRequest {
            certificate_id: certificate_id.clone(),
        })
        .send()
        .await
}

/// A self-signed certificate claiming the issuer and serial of `genuine`.
fn forge_certificate(genuine: &[u8]) -> Vec<u8> {
    let identity = mttx_api_backend::pki::certificate_identity(genuine).unwrap();
    let (_, parsed) = x509_parser::parse_x509_certificate(genuine).unwrap();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut params = rcgen::CertificateParams::default();
    let mut name = rcgen::DistinguishedName::new();
    name.push(rcgen::DnType::CommonName, identity.issuer_cn.clone());
    params.distinguished_name = name;
    params.serial_number = Some(rcgen::SerialNumber::from_slice(parsed.raw_serial()));
    let forged = params.self_signed(&key).unwrap().der().to_vec();
    let forged_identity = mttx_api_backend::pki::certificate_identity(&forged).unwrap();
    assert_eq!(forged_identity.issuer_cn, identity.issuer_cn);
    assert_eq!(forged_identity.serial, identity.serial);
    forged
}

// ---------------------------------------------------------------------------
// Authentication
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sync_requires_a_client_certificate_issued_by_this_server() {
    let server = TestServer::new().await;
    let (_, device) = enrolled_device(&server).await;
    let elsewhere = TestServer::new().await;
    let (_, foreign) = enrolled_device(&elsewhere).await;

    server
        .mdm_post(sync_path())
        .json(device.sync_request())
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "client-certificate-required");
    server
        .mdm_post(sync_path())
        .client_cert(b"not a certificate")
        .json(device.sync_request())
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "invalid-certificate");
    server
        .sync(&foreign, &foreign.sync_request())
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-not-issued");
}

#[tokio::test]
async fn a_certificate_copying_the_issuer_and_serial_of_a_device_is_rejected() {
    let server = TestServer::new().await;
    let (_, device) = enrolled_device(&server).await;
    let forged = forge_certificate(&device.cert);

    server
        .mdm_post(sync_path())
        .client_cert(&forged)
        .json(device.sync_request())
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-not-issued");
    // The renewal listener does not check the chain during the handshake,
    // so this is the only thing stopping a takeover of the device.
    renew(&server, &forged, &DeviceKey::generate())
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-not-issued");
}

#[tokio::test]
async fn the_wake_channel_requires_a_client_certificate() {
    let server = TestServer::new().await;
    server
        .mdm_get(format!("{MDM_PREFIX}/events"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "client-certificate-required");
}

#[tokio::test]
async fn devices_of_one_tenant_sync_only_their_own_tenants_policies() {
    let server = TestServer::new().await;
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

// ---------------------------------------------------------------------------
// Manifest sync
// ---------------------------------------------------------------------------

#[tokio::test]
async fn first_sync_sends_the_manifest_with_every_declaration() {
    let server = TestServer::new().await;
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
    let server = TestServer::new().await;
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

    // A status token the server does not have asks for a full report.
    request.status_token = Some(Sha256::from_bytes(b"unknown statuses"));
    let mismatch: SyncResponse = server.sync(&device, &request).await.json();
    assert!(mismatch.request_status);
}

#[tokio::test]
async fn an_unknown_manifest_token_gets_the_full_manifest_again() {
    let server = TestServer::new().await;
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
    let server = TestServer::new().await;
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
    let server = TestServer::new().await;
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
        .get(device.api_path())
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(detail["facts"]["os_version"], "15");
    assert_eq!(detail["converged"], true);
    assert_eq!(
        detail["declarations"].as_array().unwrap().len(),
        manifest.declarations.len()
    );
    assert!(detail["last_check_in_at"].is_string());
}

#[tokio::test]
async fn sync_rejects_a_malformed_body() {
    let server = TestServer::new().await;
    let (_, device) = enrolled_device(&server).await;

    server
        .mdm_post(sync_path())
        .device(&device)
        .body("{\"facts\": 7}")
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-request");
}

// ---------------------------------------------------------------------------
// Certificate renewal
// ---------------------------------------------------------------------------

#[tokio::test]
async fn renewal_and_confirmation_rotate_the_device_certificate() {
    let server = TestServer::new().await;
    let (_, device) = enrolled_device(&server).await;
    let new_key = DeviceKey::generate();

    let pending: RenewCertificateResponse = renew(&server, &device.cert, &new_key)
        .await
        .assert_status(StatusCode::OK)
        .json();
    let pending_cert = leaf_der(&pending.certificate_chain_pem);
    assert_eq!(
        mttx_api_backend::pki::certificate_spki_pin(&pending_cert).unwrap(),
        new_key.pin
    );

    // Until confirmed, the old certificate keeps working and the new one is
    // only good for confirming.
    server
        .sync(&device, &device.sync_request())
        .await
        .assert_status(StatusCode::OK);
    server
        .mdm_post(sync_path())
        .client_cert(&pending_cert)
        .json(device.sync_request())
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-superseded");

    let confirmed: ConfirmCertificateResponse =
        confirm(&server, &pending_cert, &pending.certificate_id)
            .await
            .assert_status(StatusCode::OK)
            .json();
    assert_eq!(confirmed.certificate_id, pending.certificate_id);
    // Confirming again is idempotent.
    confirm(&server, &pending_cert, &pending.certificate_id)
        .await
        .assert_status(StatusCode::OK);

    server
        .sync(&device, &device.sync_request())
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-superseded");
    server
        .mdm_post(sync_path())
        .client_cert(&pending_cert)
        .json(device.sync_request())
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn confirmation_must_name_the_presented_certificate() {
    let server = TestServer::new().await;
    let (_, device) = enrolled_device(&server).await;
    let pending: RenewCertificateResponse = renew(&server, &device.cert, &DeviceKey::generate())
        .await
        .json();

    // The active certificate cannot confirm the pending one on its behalf.
    confirm(&server, &device.cert, &pending.certificate_id)
        .await
        .assert_error(StatusCode::BAD_REQUEST, "certificate-mismatch");
    server
        .sync(&device, &device.sync_request())
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn renewing_again_replaces_the_pending_certificate() {
    let server = TestServer::new().await;
    let (_, device) = enrolled_device(&server).await;
    let first: RenewCertificateResponse = renew(&server, &device.cert, &DeviceKey::generate())
        .await
        .json();
    let second: RenewCertificateResponse = renew(&server, &device.cert, &DeviceKey::generate())
        .await
        .json();

    confirm(
        &server,
        &leaf_der(&first.certificate_chain_pem),
        &first.certificate_id,
    )
    .await
    .assert_error(StatusCode::FORBIDDEN, "certificate-superseded");
    confirm(
        &server,
        &leaf_der(&second.certificate_chain_pem),
        &second.certificate_id,
    )
    .await
    .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn renewal_rejects_a_csr_that_does_not_match_its_key_hash() {
    let server = TestServer::new().await;
    let (_, device) = enrolled_device(&server).await;
    let key = DeviceKey::generate();

    server
        .mdm_post(format!("{MDM_PREFIX}/certificates/renew"))
        .renewal()
        .device(&device)
        .json(&RenewCertificateRequest {
            csr_der_b64: key.csr_b64(),
            csr_public_key_sha256: device.key.pin.clone(),
            current_certificate_id: None,
        })
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "csr-key-mismatch");
    server
        .mdm_post(format!("{MDM_PREFIX}/certificates/renew"))
        .renewal()
        .device(&device)
        .json(&RenewCertificateRequest {
            csr_der_b64: "AAAA".to_owned(),
            csr_public_key_sha256: key.pin,
            current_certificate_id: None,
        })
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-csr");
}

#[tokio::test]
async fn renewal_is_rate_limited_per_device() {
    let server = TestServer::new().await;
    let (tenant, device) = enrolled_device(&server).await;
    let other = server
        .enroll_android(&tenant, ManagementMode::DeviceOwner)
        .await;

    for _ in 0..5 {
        renew(&server, &device.cert, &DeviceKey::generate())
            .await
            .assert_status(StatusCode::OK);
    }
    let limited = renew(&server, &device.cert, &DeviceKey::generate())
        .await
        .assert_error(StatusCode::TOO_MANY_REQUESTS, "too-many-requests");
    assert!(limited.header("retry-after").is_some());
    renew(&server, &other.cert, &DeviceKey::generate())
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn each_listener_serves_only_its_own_routes() {
    let server = TestServer::new().await;
    let (_, device) = enrolled_device(&server).await;

    server
        .mdm_post(sync_path())
        .renewal()
        .device(&device)
        .json(device.sync_request())
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "not-found");
    server
        .mdm_post(format!("{MDM_PREFIX}/certificates/confirm"))
        .renewal()
        .device(&device)
        .json(&ConfirmCertificateRequest {
            certificate_id: device.certificate_id.clone(),
        })
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "not-found");
    server
        .mdm_post(format!("{MDM_PREFIX}/certificates/renew"))
        .device(&device)
        .json(json!({}))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "not-found");
    server
        .mdm_get(sync_path())
        .device(&device)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "not-found");
}

// ---------------------------------------------------------------------------
// Unenrollment
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_device_unenrolled_by_its_user_can_no_longer_sync_or_renew() {
    let server = TestServer::new().await;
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
    renew(&server, &device.cert, &DeviceKey::generate())
        .await
        .assert_error(StatusCode::FORBIDDEN, "device-not-active");
}

#[tokio::test]
async fn an_unenrolling_device_keeps_syncing_until_it_reports_completion() {
    let server = TestServer::new().await;
    let (tenant, device) = enrolled_device(&server).await;
    let action = server
        .post(format!("{}/actions", device.api_path()))
        .bearer(&tenant.token)
        .json(json!({ "type": "unenroll" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();

    let delivered = synced(&server, &device).await;
    assert_eq!(
        delivered.commands,
        vec![android_dm_protocol::Command::Unenroll {
            id: android_dm_protocol::CommandId::new(action["id"].as_str().unwrap())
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
        .get(device.api_path())
        .bearer(&tenant.token)
        .send()
        .await
        .json_value();
    assert_eq!(detail["state"], "unenrolling");
    // Still allowed to talk to the server, but not to get a new certificate.
    server
        .sync(&device, &device.sync_request())
        .await
        .assert_status(StatusCode::OK);
    renew(&server, &device.cert, &DeviceKey::generate())
        .await
        .assert_error(StatusCode::FORBIDDEN, "device-not-active");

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
        .get(format!(
            "{}/actions/{}",
            device.api_path(),
            action["id"].as_str().unwrap()
        ))
        .bearer(&tenant.token)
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
