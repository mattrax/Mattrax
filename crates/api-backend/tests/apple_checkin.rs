//! Apple MDM check-ins: request signing, the enrollment lifecycle,
//! declarative management, policy assets and APNs pushes.

#![allow(clippy::unwrap_used)]

use apple_dm_policy::{ApplePolicyKind, PolicyConditions};
use mttx_config_schema::{ApplePolicy, ApplePolicyContent, PolicyEntry};
use mttx_depot::AppleDeviceState;
use mttx_testkit::{
    APPLE_TOPIC, AppleDevice, CHECKIN_CONTENT_TYPE, FakeHttp, FakeResponse, MDM_PATH, StatusCode,
    TestResponseExt, TestServer, eventually, mdm_signature, plist_xml, pstr,
};

fn wifi_profile() -> Vec<u8> {
    br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>PayloadContent</key><array><dict>
    <key>PayloadType</key><string>com.apple.wifi.managed</string>
    <key>SSID_STR</key><string>Acme</string>
  </dict></array>
  <key>PayloadDisplayName</key><string>Wi-Fi</string>
  <key>PayloadIdentifier</key><string>com.acme.wifi</string>
  <key>PayloadType</key><string>Configuration</string>
  <key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABC</string>
  <key>PayloadVersion</key><integer>1</integer>
</dict></plist>"#
        .to_vec()
}

/// A profile policy for macOS 17 and later.
fn macos_wifi_policy() -> PolicyEntry {
    PolicyEntry::Apple(ApplePolicy {
        source: "policies/apple/wifi.mobileconfig".to_owned(),
        kind: ApplePolicyKind::Profile,
        raw: false,
        conditions: Some(PolicyConditions {
            os: Some(apple_dm_policy::Os::Macos),
            os_version: Some(">= 17".to_owned()),
        }),
        content: ApplePolicyContent::from_bytes(wifi_profile()),
    })
}

async fn ddm(device: &AppleDevice<'_>, endpoint: &str) -> serde_json::Value {
    device
        .checkin("DeclarativeManagement", vec![("Endpoint", pstr(endpoint))])
        .await
        .assert_status(StatusCode::OK)
        .json_value()
}

async fn report_os_version(device: &AppleDevice<'_>, version: &str) {
    let report = serde_json::json!({
        "StatusItems": { "device": { "operating-system": { "version": version } } }
    });
    device
        .checkin(
            "DeclarativeManagement",
            vec![
                ("Endpoint", pstr("status")),
                (
                    "Data",
                    plist::Value::Data(serde_json::to_vec(&report).unwrap()),
                ),
            ],
        )
        .await
        .assert_status(StatusCode::OK);
}

fn configuration_ids(items: &serde_json::Value) -> Vec<String> {
    items["Declarations"]["Configurations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["Identifier"].as_str().unwrap().to_owned())
        .collect()
}

// --- Request signing --------------------------------------------------------

#[tokio::test]
async fn unsigned_requests_are_rejected() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(apple.id(), "UDID-1").await;

    device
        .send_with(CHECKIN_CONTENT_TYPE, plist_xml(vec![]), None)
        .await
        .assert_error(StatusCode::BAD_REQUEST, "missing-signature");
    device
        .send_with(CHECKIN_CONTENT_TYPE, plist_xml(vec![]), Some("not base64!"))
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-signature");
}

#[tokio::test]
async fn a_signature_over_a_different_body_is_rejected() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(apple.id(), "UDID-1").await;
    let signed = plist_xml(vec![
        ("MessageType", pstr("Authenticate")),
        ("UDID", pstr("UDID-1")),
    ]);
    let tampered = plist_xml(vec![
        ("MessageType", pstr("Authenticate")),
        ("UDID", pstr("UDID-2")),
    ]);
    let signature = mdm_signature(&signed, &device.certificate, &device.key);

    device
        .send_with(CHECKIN_CONTENT_TYPE, tampered, Some(&signature))
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-signature");
    assert!(
        server
            .depot()
            .apple_device_get_by_udid(apple.id(), "UDID-2")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_certificate_the_server_did_not_issue_is_rejected() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let now = mttx_domain::Timestamp::now().unix_timestamp();
    let key = apple_certs::PrivateKey::generate_rsa_2048().unwrap();
    let self_signed =
        apple_certs::Certificate::self_signed_ca(&key, "Imposter", now - 60, now + 3600).unwrap();
    let imposter = AppleDevice::with_identity(&server, apple.id(), "UDID-1", self_signed, key);

    imposter
        .authenticate("iPhone")
        .await
        .assert_error(StatusCode::BAD_REQUEST, "unknown-certificate");
}

#[tokio::test]
async fn a_device_is_identified_by_its_certificate_not_the_udid_it_claims() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let victim = server
        .apple_enrolled_device(apple.id(), "UDID-VICTIM", "iPhone", false)
        .await;
    let attacker = server
        .apple_enrolled_device(apple.id(), "UDID-ATTACKER", "iPhone", false)
        .await;
    let victim_before = victim.record().await;

    // The attacker signs a TokenUpdate and a CheckOut that name the victim.
    let token_update = plist_xml(vec![
        ("MessageType", pstr("TokenUpdate")),
        ("UDID", pstr("UDID-VICTIM")),
        ("Topic", pstr(APPLE_TOPIC)),
        ("Token", plist::Value::Data(vec![9, 9, 9, 9])),
        ("PushMagic", pstr("stolen")),
    ]);
    attacker
        .send(CHECKIN_CONTENT_TYPE, token_update)
        .await
        .assert_status(StatusCode::OK);
    let checkout = plist_xml(vec![
        ("MessageType", pstr("CheckOut")),
        ("UDID", pstr("UDID-VICTIM")),
    ]);
    attacker
        .send(CHECKIN_CONTENT_TYPE, checkout)
        .await
        .assert_status(StatusCode::OK);

    let victim_after = victim.record().await;
    assert_eq!(victim_after.state, AppleDeviceState::Enrolled);
    assert_eq!(victim_after.push_magic, victim_before.push_magic);
    assert_eq!(attacker.record().await.state, AppleDeviceState::Unenrolled);
}

// --- Enrollment lifecycle ---------------------------------------------------

#[tokio::test]
async fn authenticate_then_token_update_enrolls_the_device_and_pushes_it() {
    let apns = FakeHttp::start().await;
    let server = TestServer::builder().apns_url(apns.url()).build().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(apple.id(), "UDID-1").await;

    device
        .authenticate("macOS")
        .await
        .assert_status(StatusCode::OK);
    let record = device.record().await;
    assert_eq!(record.state, AppleDeviceState::Enrolling);
    assert_eq!(record.serial_number.as_deref(), Some("SER-UDID-1"));

    device.token_update(&[]).await.assert_status(StatusCode::OK);
    let record = device.record().await;
    assert_eq!(record.state, AppleDeviceState::Enrolled);
    assert!(record.enrolled_at.is_some());
    assert_eq!(record.push_magic.as_deref(), Some("magic-UDID-1"));

    let push = eventually("push to APNs", || async {
        apns.requests().into_iter().next()
    })
    .await;
    assert_eq!(push.path, "/3/device/01020304");
    assert_eq!(push.header("apns-topic"), Some(APPLE_TOPIC));
    assert_eq!(push.header("apns-push-type"), Some("mdm"));
    assert_eq!(push.json(), serde_json::json!({"mdm": "magic-UDID-1"}));
}

#[tokio::test]
async fn messages_other_than_authenticate_need_an_enrolled_device() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(apple.id(), "UDID-1").await;

    device
        .token_update(&[])
        .await
        .assert_error(StatusCode::BAD_REQUEST, "unknown-device");
    device
        .idle()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "unknown-device");
    device
        .checkin("CheckOut", Vec::new())
        .await
        .assert_error(StatusCode::BAD_REQUEST, "unknown-device");
    device
        .checkin("DeclarativeManagement", vec![("Endpoint", pstr("tokens"))])
        .await
        .assert_error(StatusCode::BAD_REQUEST, "unknown-device");
}

#[tokio::test]
async fn malformed_and_unsupported_check_ins_are_rejected() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", false)
        .await;

    device
        .send(CHECKIN_CONTENT_TYPE, b"not a plist".to_vec())
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-checkin");
    device
        .checkin("Teleport", Vec::new())
        .await
        .assert_error(StatusCode::BAD_REQUEST, "unknown-checkin");
    device
        .checkin(
            "GetToken",
            vec![("TokenServiceType", pstr("com.apple.maid"))],
        )
        .await
        .assert_error(StatusCode::BAD_REQUEST, "get-token-unsupported");
    device
        .send("application/xml", b"not a plist".to_vec())
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-command-result");
}

#[tokio::test]
async fn authenticate_without_a_udid_is_rejected() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(apple.id(), "UDID-1").await;

    device
        .send(
            CHECKIN_CONTENT_TYPE,
            plist_xml(vec![
                ("MessageType", pstr("Authenticate")),
                ("Topic", pstr(APPLE_TOPIC)),
            ]),
        )
        .await
        .assert_error(StatusCode::BAD_REQUEST, "missing-udid");
}

#[tokio::test]
async fn checkout_unenrolls_the_device_and_revokes_its_certificate() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", false)
        .await;

    device
        .checkin("CheckOut", Vec::new())
        .await
        .assert_status(StatusCode::OK);

    let record = device.record().await;
    assert_eq!(record.state, AppleDeviceState::Unenrolled);
    assert!(record.push_token.is_none());
    device
        .idle()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-certificate");
    device
        .authenticate("iPhone")
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-certificate");
}

#[tokio::test]
async fn re_enrolling_with_a_new_certificate_reuses_the_device_and_retires_the_old_one() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let old = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", true)
        .await;
    let old_id = old.id().await;

    let new = server.apple_device(apple.id(), "UDID-1").await;
    new.authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);

    let record = new.record().await;
    assert_eq!(record.id, old_id);
    assert_eq!(record.state, AppleDeviceState::Enrolling);
    assert_eq!(
        record.supervised, None,
        "facts from the old enrollment are reset"
    );
    assert!(record.push_token.is_none());
    old.idle()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "unknown-device");
}

#[tokio::test]
async fn the_same_udid_in_two_tenants_is_two_devices() {
    let server = TestServer::new().await;
    let first = server.apple_tenant().await;
    let second = server.apple_tenant().await;
    let a = server
        .apple_enrolled_device(first.id(), "UDID-SHARED", "iPhone", false)
        .await;
    let b = server.apple_device(second.id(), "UDID-SHARED").await;

    b.authenticate("iPhone").await.assert_status(StatusCode::OK);

    assert_ne!(a.id().await, b.id().await);
    assert_eq!(a.record().await.state, AppleDeviceState::Enrolled);
    assert_eq!(b.record().await.tenant_id, *second.id());
}

#[tokio::test]
async fn bootstrap_token_round_trips() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "macOS", false)
        .await;

    let empty = device
        .checkin("GetBootstrapToken", Vec::new())
        .await
        .assert_status(StatusCode::OK);
    assert!(empty.body.is_empty());

    device
        .checkin(
            "SetBootstrapToken",
            vec![("BootstrapToken", plist::Value::Data(vec![5, 6, 7]))],
        )
        .await
        .assert_status(StatusCode::OK);
    let response = device
        .checkin("GetBootstrapToken", Vec::new())
        .await
        .assert_status(StatusCode::OK);
    let value: plist::Value = plist::from_bytes(&response.body).unwrap();
    assert_eq!(
        value.as_dictionary().unwrap()["BootstrapToken"].as_data(),
        Some([5u8, 6, 7].as_slice())
    );
}

#[tokio::test]
async fn user_authenticate_gets_an_empty_digest_challenge() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "macOS", false)
        .await;
    let user = vec![("UserID", pstr("USER-1")), ("UserShortName", pstr("alice"))];

    let challenge = device
        .checkin("UserAuthenticate", user.clone())
        .await
        .assert_status(StatusCode::OK);
    let value: plist::Value = plist::from_bytes(&challenge.body).unwrap();
    assert_eq!(
        value.as_dictionary().unwrap()["DigestChallenge"].as_string(),
        Some("")
    );

    let mut answered = user;
    answered.push(("DigestResponse", pstr("response")));
    let done = device
        .checkin("UserAuthenticate", answered)
        .await
        .assert_status(StatusCode::OK);
    assert!(done.body.is_empty());
}

// --- Declarative management -------------------------------------------------

#[tokio::test]
async fn declarations_follow_the_facts_the_device_reports() {
    let server = TestServer::new().await;
    let apple = server
        .apple_tenant_with(|config| config.policies.push(macos_wifi_policy()))
        .await;
    let device = server.apple_device(apple.id(), "UDID-1").await;
    device
        .authenticate("macOS")
        .await
        .assert_status(StatusCode::OK);
    device.token_update(&[]).await.assert_status(StatusCode::OK);
    report_os_version(&device, "16.0").await;

    let before = ddm(&device, "tokens").await;
    let base_ids = configuration_ids(&ddm(&device, "declaration-items").await);

    report_os_version(&device, "18.0").await;
    let after = ddm(&device, "tokens").await;
    assert_ne!(
        before["SyncTokens"]["DeclarationsToken"],
        after["SyncTokens"]["DeclarationsToken"]
    );
    let ids = configuration_ids(&ddm(&device, "declaration-items").await);
    assert_eq!(ids.len(), base_ids.len() + 1, "{ids:?}");
    let policy_id = ids.iter().find(|id| !base_ids.contains(id)).unwrap();

    let declaration = ddm(&device, &format!("declaration/configuration/{policy_id}")).await;
    assert_eq!(declaration["Type"], "com.apple.configuration.legacy");
    assert_eq!(declaration["Payload"]["Authentication"]["Type"], "MDM");
    let profile_url = declaration["Payload"]["ProfileURL"].as_str().unwrap();
    assert!(profile_url.starts_with("http://mattrax.test/mdm/apple/assets/"));
}

#[tokio::test]
async fn unknown_declarative_management_endpoints_are_not_found() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "macOS", false)
        .await;

    for endpoint in [
        "nonsense",
        "declaration/",
        "declaration/configuration",
        "declaration/configuration/does-not-exist",
    ] {
        device
            .checkin("DeclarativeManagement", vec![("Endpoint", pstr(endpoint))])
            .await
            .assert_error(StatusCode::NOT_FOUND, "not-found");
    }
}

#[tokio::test]
async fn a_status_report_without_valid_data_is_rejected() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "macOS", false)
        .await;

    device
        .checkin("DeclarativeManagement", vec![("Endpoint", pstr("status"))])
        .await
        .assert_error(StatusCode::BAD_REQUEST, "missing-data");
    device
        .checkin(
            "DeclarativeManagement",
            vec![
                ("Endpoint", pstr("status")),
                ("Data", plist::Value::Data(b"not json".to_vec())),
            ],
        )
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-status");
}

#[tokio::test]
async fn policy_assets_are_served_only_to_signed_requests_from_enrolled_devices() {
    let server = TestServer::new().await;
    let apple = server
        .apple_tenant_with(|config| config.policies.push(macos_wifi_policy()))
        .await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "macOS", false)
        .await;
    report_os_version(&device, "18.0").await;
    let ids = configuration_ids(&ddm(&device, "declaration-items").await);
    let mut asset_path = None;
    for id in ids {
        let declaration = ddm(&device, &format!("declaration/configuration/{id}")).await;
        if let Some(url) = declaration["Payload"]["ProfileURL"].as_str() {
            asset_path = Some(url.strip_prefix("http://mattrax.test").unwrap().to_owned());
        }
    }
    let asset_path = asset_path.expect("a profile asset");

    server
        .get(&asset_path)
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "missing-signature");

    let signature = mdm_signature(&[], &device.certificate, &device.key);
    let asset = server
        .get(&asset_path)
        .header("mdm-signature", &signature)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(
        asset.header("content-type"),
        Some("application/x-apple-aspen-config")
    );
    let signed = apple_certs::cms_parse_signed_data(&asset.body).unwrap();
    assert_eq!(signed.content.as_deref(), Some(wifi_profile().as_slice()));

    server
        .get("/mdm/apple/assets/does-not-exist")
        .header("mdm-signature", &signature)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "not-found");

    // A device in another tenant cannot fetch this tenant's asset.
    let other = server.apple_tenant().await;
    let stranger = server
        .apple_enrolled_device(other.id(), "UDID-2", "macOS", false)
        .await;
    server
        .get(&asset_path)
        .header(
            "mdm-signature",
            mdm_signature(&[], &stranger.certificate, &stranger.key),
        )
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "not-found");
}

// --- APNs -------------------------------------------------------------------

#[tokio::test]
async fn a_push_token_apple_rejects_is_cleared() {
    let apns = FakeHttp::start().await;
    apns.set_fallback(FakeResponse::json(
        StatusCode::GONE,
        &serde_json::json!({"reason": "Unregistered"}),
    ));
    let server = TestServer::builder().apns_url(apns.url()).build().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(apple.id(), "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);

    device.token_update(&[]).await.assert_status(StatusCode::OK);

    eventually("push token cleared", || async {
        device.record().await.push_token.is_none().then_some(())
    })
    .await;
    assert_eq!(apns.requests().len(), 1, "a rejected token is not retried");
}

#[tokio::test]
async fn transient_apns_failures_are_retried() {
    let apns = FakeHttp::start().await;
    apns.enqueue(FakeResponse::status(StatusCode::INTERNAL_SERVER_ERROR));
    let server = TestServer::builder().apns_url(apns.url()).build().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(apple.id(), "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);

    device.token_update(&[]).await.assert_status(StatusCode::OK);

    eventually("push retried", || async {
        (apns.requests().len() >= 2).then_some(())
    })
    .await;
    assert!(device.record().await.push_token.is_some());
}

#[tokio::test]
async fn mdm_requests_are_accepted_over_put_too() {
    let server = TestServer::new().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "macOS", false)
        .await;
    let body = plist_xml(vec![("Status", pstr("Idle")), ("UDID", pstr("UDID-1"))]);

    server
        .put(MDM_PATH)
        .header("content-type", "application/xml")
        .header(
            "mdm-signature",
            mdm_signature(&body, &device.certificate, &device.key),
        )
        .body(body)
        .send()
        .await
        .assert_status(StatusCode::OK);
}
