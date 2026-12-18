//! Simulated Apple MDM client test against a fake APNs server.

#![allow(clippy::unwrap_used)]

use apple_dm_policy::{ApplePolicyKind, PolicyConditions};
use base64::Engine as _;
use http::{Method, StatusCode};
use mttx_api::Scope;
use mttx_api_backend::apple_deploy::{prepare_apple_compilation, store_apple_compilation};
use mttx_config_schema::{
    AppleConfig, AppleEnrollment, ApplePolicy, ApplePolicyContent, PolicyEntry,
};
use mttx_depot::{
    AppleApnsImport, AppleDeviceFilter, AppleDeviceState, NewAppleApnsRequest, NewAppleCommand,
    NewAppleEnrollment, NewDeployment, NewTenant,
};
use mttx_domain::{Actor, Email, Sha256, TenantId, Timestamp};
use mttx_testkit::{FakeHttp, FakeResponse, TestResponse, TestServer, TestTenant};

const CHECKIN_TYPE: &str = "application/x-apple-aspen-mdm-checkin";
const XML: &str = "application/xml";

fn profile_plist() -> Vec<u8> {
    r#"<?xml version="1.0" encoding="UTF-8"?>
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
        .as_bytes()
        .to_vec()
}

struct Setup {
    server: TestServer,
    tenant: TestTenant,
    enrollment_token: String,
}

async fn setup(apns_url: String) -> Setup {
    setup_with_services(apns_url, "http://services.test".to_owned()).await
}

async fn setup_with_services(apns_url: String, services_url: String) -> Setup {
    let server = TestServer::builder()
        .without_mail()
        .services_url(services_url)
        .apns_url(apns_url)
        .build()
        .await;
    let state = &server.state;
    let owner = Email::parse("owner@acme.example").unwrap();
    let tenant_id = TenantId::generate();
    state
        .depot
        .tenant_create(
            NewTenant {
                id: tenant_id.clone(),
                name: "Acme".to_owned(),
                created_at: Timestamp::now(),
            },
            &owner,
        )
        .await
        .unwrap();
    let admin_token = server.token_for(&owner, &mttx_testkit::all_scopes()).await;
    let tenant = TestTenant {
        id: tenant_id.clone(),
        owner: owner.clone(),
        token: admin_token,
    };

    let now = Timestamp::now();
    let apns_key = apple_certs::PrivateKey::generate_rsa_2048().expect("apns key");
    let apns_cert = apple_certs::Certificate::self_signed_with_uid(
        &apns_key,
        "Fake APNs",
        "com.apple.mgmt.test",
        now.unix_timestamp() - 60,
        now.unix_timestamp() + 3600,
    )
    .expect("apns cert");
    let owner_actor = Actor::Account {
        email: owner.clone(),
    };
    let encrypted_key = state
        .crypto
        .encrypt_bytes(
            &mttx_api_backend::apple_push::key_purpose(&tenant_id, "apple-apns-setup"),
            apns_key.to_pkcs8_pem().unwrap().as_bytes(),
        )
        .unwrap();
    state
        .depot
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-apns-setup".to_owned(),
            tenant_id: tenant_id.clone(),
            apple_id: "it@acme.example".to_owned(),
            encrypted_key,
            csr_der: None,
            link_id: None,
            poll_token: None,
            verification_url: None,
            created_by: owner_actor.clone(),
            created_at: now,
        })
        .await
        .unwrap();
    state
        .depot
        .apple_apns_request_complete(
            &tenant_id,
            "apple-apns-setup",
            AppleApnsImport {
                certificate_pem: apns_cert.to_pem(),
                topic: "com.apple.mgmt.test".to_owned(),
                fingerprint: apns_cert.fingerprint_sha256(),
                not_before: now.add_seconds(-60),
                not_after: now.add_seconds(3600),
                imported_by: owner_actor,
                imported_at: now,
            },
        )
        .await
        .unwrap();

    let mut config = mttx_testkit::minimal_config(&tenant_id, &owner);
    config.tenant.server = Some("http://mattrax.test".to_owned());
    config.tenant.apple = Some(AppleConfig {
        enrollment: Some(AppleEnrollment {
            code: None,
            max_devices: None,
            asset_tag: None,
        }),
    });
    config.policies = vec![PolicyEntry::Apple(ApplePolicy {
        source: "policies/apple/wifi.mobileconfig".to_owned(),
        kind: ApplePolicyKind::Profile,
        raw: false,
        conditions: Some(PolicyConditions {
            os: Some(apple_dm_policy::Os::Macos),
            os_version: Some(">= 17".to_owned()),
        }),
        content: ApplePolicyContent::from_bytes(profile_plist()),
    })];
    let config_bytes = serde_json::to_vec(&config).unwrap();
    let config_sha = Sha256::from_bytes(&config_bytes);
    state
        .storage
        .put(
            &mttx_api_backend::state::config_key(&tenant_id, &config_sha),
            &config_bytes,
        )
        .await
        .unwrap();
    let prepared = prepare_apple_compilation(state, &tenant_id, &config, "http://mattrax.test")
        .await
        .expect("compile apple policies");
    let actor = Actor::Account {
        email: owner.clone(),
    };
    let version = match state
        .depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: config_sha,
                message: Some("apple test".to_owned()),
                secrets: Vec::new(),
                files: Vec::new(),
                accounts: vec![owner],
                warnings: vec![],
            },
            &actor,
        )
        .await
        .unwrap()
    {
        mttx_depot::DeploymentCreate::Created(deployment) => deployment.version,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    store_apple_compilation(state, &tenant_id, version, &prepared)
        .await
        .unwrap();
    state
        .depot
        .deployment_approve(&tenant_id, version, true, &actor)
        .await
        .unwrap();

    let enrollment_token = format!("aple_test_{}", ulid::Ulid::generate());
    state
        .depot
        .apple_enrollment_create(NewAppleEnrollment {
            id: format!("aen_{}", ulid::Ulid::generate()),
            tenant_id,
            token_sha256: mttx_api_backend::crypto::hash_secret(&enrollment_token),
            expires_at: now.add_minutes(60),
            max_devices: None,
            created_at: now,
        })
        .await
        .unwrap();
    Setup {
        server,
        tenant,
        enrollment_token,
    }
}

async fn get_json<T: serde::de::DeserializeOwned>(setup: &Setup, token: &str, path: &str) -> T {
    setup.server.get(path).bearer(token).ok().await.json()
}

async fn post_json<T: serde::de::DeserializeOwned>(
    setup: &Setup,
    token: &str,
    path: &str,
    body: serde_json::Value,
) -> T {
    setup
        .server
        .post(path)
        .bearer(token)
        .json(&body)
        .created()
        .await
        .json()
}

async fn wait_for_action(
    setup: &Setup,
    token: &str,
    actions_path: &str,
    action_id: &str,
    done: impl Fn(&mttx_api::DeviceAction) -> bool,
) -> mttx_api::DeviceAction {
    mttx_testkit::eventually(&format!("action {action_id} state"), || async {
        let action: mttx_api::DeviceAction =
            get_json(setup, token, &format!("{actions_path}/{action_id}")).await;
        done(&action).then_some(action)
    })
    .await
}

fn plist_body(value: &plist::Value) -> Vec<u8> {
    let mut out = Vec::new();
    plist::to_writer_xml(&mut out, value).unwrap();
    out
}

fn checkin_value(entries: Vec<(&str, plist::Value)>) -> plist::Value {
    let mut dict = plist::Dictionary::new();
    for (key, value) in entries {
        dict.insert(key.to_owned(), value);
    }
    plist::Value::Dictionary(dict)
}

fn string(value: &str) -> plist::Value {
    plist::Value::String(value.to_owned())
}

async fn signed_mdm(
    setup: &Setup,
    method: Method,
    path: &str,
    body: Vec<u8>,
    cert: &apple_certs::Certificate,
    key: &apple_certs::PrivateKey,
    content_type: &str,
) -> TestResponse {
    let signature = apple_certs::cms_sign_with_attributes(&body, cert, key, &[], false)
        .expect("sign mdm request");
    setup
        .server
        .request(method, path)
        .header("content-type", content_type)
        .header(
            "mdm-signature",
            base64::engine::general_purpose::STANDARD.encode(signature),
        )
        .body(body)
        .send()
        .await
}

async fn mdm_plist(
    setup: &Setup,
    cert: &apple_certs::Certificate,
    key: &apple_certs::PrivateKey,
    content_type: &str,
    entries: Vec<(&str, plist::Value)>,
) -> TestResponse {
    let body = plist_body(&checkin_value(entries));
    signed_mdm(
        setup,
        Method::POST,
        "/mdm/apple/mdm",
        body,
        cert,
        key,
        content_type,
    )
    .await
}

#[tokio::test]
async fn simulated_apple_client_flow() {
    let apns = FakeHttp::start().await;
    let setup = setup(apns.url().to_owned()).await;
    let tenant = setup.tenant.id.clone();

    // 1. Enrollment page and signed profile.
    let page = setup
        .server
        .get(format!("/enroll/apple/{}", setup.enrollment_token))
        .ok()
        .await;
    assert!(page.text().contains("Download enrollment profile"));
    let profile = setup
        .server
        .get(format!("/enroll/apple/{}/profile", setup.enrollment_token))
        .ok()
        .await;
    assert_eq!(
        profile.header("content-type"),
        Some("application/x-apple-aspen-config")
    );
    let parsed_profile = apple_certs::cms_parse_signed_data(&profile.body).expect("parse profile");
    let enrollment_plist = parsed_profile.content.expect("profile content");
    let profile_value: plist::Value = plist::from_bytes(&enrollment_plist).expect("profile plist");
    let payload_content = profile_value
        .as_dictionary()
        .and_then(|dict| dict.get("PayloadContent"))
        .and_then(|value| value.as_array())
        .expect("payload content");
    let scep_payload = payload_content[0].as_dictionary().unwrap();
    let mdm_payload = payload_content[1].as_dictionary().unwrap();
    assert_eq!(
        scep_payload.get("PayloadType").and_then(|v| v.as_string()),
        Some("com.apple.security.scep")
    );
    let challenge = scep_payload
        .get("Challenge")
        .and_then(|v| v.as_string())
        .expect("challenge")
        .to_owned();
    let scep_url = scep_payload
        .get("URL")
        .and_then(|v| v.as_string())
        .expect("scep url")
        .to_owned();
    assert_eq!(
        mdm_payload.get("Topic").and_then(|v| v.as_string()),
        Some("com.apple.mgmt.test")
    );
    assert_eq!(
        mdm_payload.get("ServerURL").and_then(|v| v.as_string()),
        Some("http://mattrax.test/mdm/apple/mdm")
    );
    let scep_path = scep_url
        .strip_prefix("http://mattrax.test")
        .expect("scep path");
    let signer = parsed_profile.signer_certificate.expect("signer");
    let ca_record = setup
        .server
        .state
        .depot
        .apple_ca_current(&tenant)
        .await
        .unwrap()
        .expect("tenant ca");
    let ca_cert = apple_certs::Certificate::from_pem(&ca_record.cert_pem).unwrap();
    assert!(signer.verify_signed_by(&ca_cert).is_ok());

    // 2. SCEP GetCACert + PKIOperation with the one-time challenge.
    let ca_body = setup
        .server
        .get(format!("{scep_path}?operation=GetCACert"))
        .ok()
        .await
        .body;
    assert_eq!(ca_body.as_ref(), ca_cert.to_der());

    let now = Timestamp::now().unix_timestamp();
    let device_key = apple_certs::PrivateKey::generate_rsa_2048().expect("device key");
    let csr = apple_certs::generate_csr_with_challenge(
        &device_key,
        Some("Acme Device"),
        Some(tenant.as_str()),
        Some(&challenge),
    )
    .expect("csr");
    assert_eq!(
        scep::csr_challenge_password(&csr).as_deref(),
        Some(challenge.as_str())
    );
    let temp_cert =
        apple_certs::Certificate::self_signed_ca(&device_key, "scep-device", now - 60, now + 3600)
            .expect("temp cert");
    let encrypted = apple_certs::cms_enveloped_encrypt(&csr, &ca_cert).expect("encrypt csr");
    let nonce = vec![7u8; 16];
    let attributes = vec![
        (scep::OID_SCEP_TRANSACTION_ID.to_vec(), der_utf8("tx-1")),
        (scep::OID_SCEP_MESSAGE_TYPE.to_vec(), der_printable("19")),
        (scep::OID_SCEP_SENDER_NONCE.to_vec(), der_octet(&nonce)),
    ];
    let scep_request = apple_certs::cms_sign_with_attributes(
        &encrypted,
        &temp_cert,
        &device_key,
        &attributes,
        true,
    )
    .expect("sign scep request");
    let scep_operation = |body: Vec<u8>| {
        setup
            .server
            .post(format!("{scep_path}?operation=PKIOperation"))
            .header("content-type", "application/x-pki-message")
            .body(body)
            .ok()
    };
    let scep_response = scep_operation(scep_request.clone()).await.body;
    let parsed_response = apple_certs::cms_parse_signed_data(&scep_response).expect("parse rep");
    assert_eq!(
        attr_string(&parsed_response.attributes, &scep::OID_SCEP_PKI_STATUS).as_deref(),
        Some("0")
    );
    let inner = apple_certs::cms_enveloped_decrypt(
        &parsed_response.content.expect("enveloped content"),
        &temp_cert,
        &device_key,
    )
    .expect("decrypt response");
    let degenerate = apple_certs::cms_parse_signed_data(&inner).expect("parse degenerate");
    let issued_cert = degenerate
        .certificates
        .first()
        .cloned()
        .expect("issued certificate");
    assert!(issued_cert.verify_signed_by(&ca_cert).is_ok());
    assert!(issued_cert.matches_private_key(&device_key));

    // Reusing the challenge fails with a CertRep failure.
    let reused = apple_certs::cms_parse_signed_data(&scep_operation(scep_request).await.body)
        .expect("parse failure");
    assert_eq!(
        attr_string(&reused.attributes, &scep::OID_SCEP_PKI_STATUS).as_deref(),
        Some("2")
    );

    // 3. Authenticate.
    mdm_plist(
        &setup,
        &issued_cert,
        &device_key,
        CHECKIN_TYPE,
        vec![
            ("MessageType", string("Authenticate")),
            ("UDID", string("UDID-1")),
            ("DeviceName", string("Test Mac")),
            ("Model", string("MacBookPro18,1")),
            ("ModelName", string("MacBook Pro")),
            ("OSVersion", string("16.0")),
            ("BuildVersion", string("21A")),
            ("ProductName", string("macOS")),
            ("SerialNumber", string("SERIAL1")),
            ("Topic", string("com.apple.mgmt.test")),
            ("EnrollmentID", string("ENR-1")),
        ],
    )
    .await
    .ok();
    let page = setup
        .server
        .state
        .depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: None,
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    let device = page.items[0].clone();
    assert_eq!(device.udid, "UDID-1");
    assert_eq!(device.state, AppleDeviceState::Enrolling);

    // 4. TokenUpdate stores push credentials and sends a push.
    mdm_plist(
        &setup,
        &issued_cert,
        &device_key,
        CHECKIN_TYPE,
        vec![
            ("MessageType", string("TokenUpdate")),
            ("UDID", string("UDID-1")),
            ("Topic", string("com.apple.mgmt.test")),
            ("Token", plist::Value::Data(vec![1u8, 2, 3, 4])),
            ("PushMagic", string("magic-1")),
        ],
    )
    .await
    .ok();
    let device = setup
        .server
        .state
        .depot
        .apple_device_get(&tenant, &device.id)
        .await
        .unwrap()
        .expect("device");
    assert_eq!(device.state, AppleDeviceState::Enrolled);
    assert_eq!(device.push_magic.as_deref(), Some("magic-1"));
    let push = mttx_testkit::eventually("push to fake APNs", || async {
        apns.requests().into_iter().next()
    })
    .await;
    assert_eq!(push.method, Method::POST);
    assert!(
        push.path.starts_with("/3/device/01020304"),
        "unexpected APNs path: {}",
        push.path
    );
    assert!(
        String::from_utf8_lossy(&push.body).contains(r#"{"mdm":"magic-1"}"#),
        "unexpected APNs body: {}",
        String::from_utf8_lossy(&push.body)
    );

    // 5. DDM tokens/declaration-items before the condition matches.
    let dm_message = |endpoint: &str, data: Option<plist::Value>| {
        let mut entries = vec![
            ("MessageType", string("DeclarativeManagement")),
            ("UDID", string("UDID-1")),
            ("Endpoint", string(endpoint)),
        ];
        if let Some(data) = data {
            entries.push(("Data", data));
        }
        entries
    };
    let tokens1: apple_dm_protocol::TokensResponse = mdm_plist(
        &setup,
        &issued_cert,
        &device_key,
        CHECKIN_TYPE,
        dm_message("tokens", None),
    )
    .await
    .ok()
    .json();
    let token1 = tokens1.sync_tokens.declarations_token;
    let items1: apple_dm_protocol::DeclarationItemsResponse = mdm_plist(
        &setup,
        &issued_cert,
        &device_key,
        CHECKIN_TYPE,
        dm_message("declaration-items", None),
    )
    .await
    .ok()
    .json();
    assert_eq!(items1.declarations.configurations.len(), 1);

    // 6. Status report changes facts; the policy now matches.
    let status_report = serde_json::json!({
        "StatusItems": {
            "device": {
                "operating-system": { "version": "18.0", "marketing-name": "macOS" },
                "model": { "marketing-name": "MacBook Pro" },
                "identifier": { "serial-number": "SERIAL1", "udid": "UDID-1" }
            }
        }
    });
    mdm_plist(
        &setup,
        &issued_cert,
        &device_key,
        CHECKIN_TYPE,
        dm_message(
            "status",
            Some(plist::Value::Data(
                serde_json::to_vec(&status_report).unwrap(),
            )),
        ),
    )
    .await
    .ok();

    let tokens2: apple_dm_protocol::TokensResponse = mdm_plist(
        &setup,
        &issued_cert,
        &device_key,
        CHECKIN_TYPE,
        dm_message("tokens", None),
    )
    .await
    .ok()
    .json();
    let token2 = tokens2.sync_tokens.declarations_token;
    assert_ne!(
        token1, token2,
        "manifest token should change when facts change"
    );

    let items2: apple_dm_protocol::DeclarationItemsResponse = mdm_plist(
        &setup,
        &issued_cert,
        &device_key,
        CHECKIN_TYPE,
        dm_message("declaration-items", None),
    )
    .await
    .ok()
    .json();
    assert_eq!(items2.declarations.configurations.len(), 2);
    let policy_id = items2
        .declarations
        .configurations
        .iter()
        .find(|item| item.identifier != "13DE3EE0-D5A8-46E9-B967-27E56A4D918F")
        .expect("policy declaration")
        .identifier
        .clone();
    let declaration_path = format!("declaration/configuration/{policy_id}");
    let declaration: apple_dm_protocol::DeclarationResponse = mdm_plist(
        &setup,
        &issued_cert,
        &device_key,
        CHECKIN_TYPE,
        dm_message(&declaration_path, None),
    )
    .await
    .ok()
    .json();
    assert_eq!(declaration.ty, "com.apple.configuration.legacy");
    let profile_url = declaration.payload["ProfileURL"]
        .as_str()
        .expect("profile url")
        .to_owned();
    assert_eq!(
        declaration.payload["Authentication"]["Type"].as_str(),
        Some("MDM")
    );

    // 7. Asset route requires the MDM signature and serves the signed profile.
    let asset_path = profile_url
        .strip_prefix("http://mattrax.test")
        .expect("asset path")
        .to_owned();
    setup
        .server
        .get(&asset_path)
        .status(StatusCode::BAD_REQUEST)
        .await;
    let asset = signed_mdm(
        &setup,
        Method::GET,
        &asset_path,
        Vec::new(),
        &issued_cert,
        &device_key,
        "application/octet-stream",
    )
    .await
    .ok();
    assert_eq!(
        asset.header("content-type"),
        Some("application/x-apple-aspen-config")
    );
    let asset_parsed = apple_certs::cms_parse_signed_data(&asset.body).expect("asset cms");
    assert_eq!(
        asset_parsed.content.as_deref(),
        Some(profile_plist().as_slice())
    );

    // 8. DeviceInformation queued at TokenUpdate is answered, then the queued
    // unenroll command is delivered once and completes the device.
    acknowledge_device_information(&setup, "UDID-1", &issued_cert, &device_key, false).await;
    let command_id = format!("acmd_{}", ulid::Ulid::generate());
    setup
        .server
        .state
        .depot
        .apple_command_queue(NewAppleCommand {
            id: command_id.clone(),
            tenant_id: tenant.clone(),
            device_id: device.id.clone(),
            user_id: None,
            command_type: "unenroll".to_owned(),
            payload: "{}".to_owned(),
            created_at: Timestamp::now(),
        })
        .await
        .unwrap();
    setup
        .server
        .state
        .depot
        .apple_device_set_state(
            &tenant,
            &device.id,
            AppleDeviceState::Unenrolling,
            Timestamp::now(),
        )
        .await
        .unwrap();
    let idle = send_apple_idle(&setup, "UDID-1", &issued_cert, &device_key).await;
    let dict = idle.as_dictionary().unwrap();
    assert_eq!(
        dict.get("CommandUUID").and_then(|v| v.as_string()),
        Some(command_id.as_str())
    );
    assert_eq!(
        command_of(&idle)
            .get("RequestType")
            .and_then(|v| v.as_string()),
        Some("RemoveProfile")
    );
    let result = || {
        mdm_plist(
            &setup,
            &issued_cert,
            &device_key,
            XML,
            vec![
                ("UDID", string("UDID-1")),
                ("CommandUUID", string(&command_id)),
                ("Status", string("Acknowledged")),
            ],
        )
    };
    result().await.ok();
    // Recording the result twice is safe.
    result().await.ok();
    let device = setup
        .server
        .state
        .depot
        .apple_device_get(&tenant, &device.id)
        .await
        .unwrap()
        .expect("device");
    assert_eq!(device.state, AppleDeviceState::Unenrolled);
    // Command is delivered only once.
    let idle = send_apple_idle(&setup, "UDID-1", &issued_cert, &device_key).await;
    assert_ne!(
        idle.as_dictionary()
            .and_then(|dict| dict.get("Command"))
            .and_then(|v| v.as_dictionary())
            .and_then(|command| command.get("RequestType"))
            .and_then(|v| v.as_string()),
        Some("RemoveProfile")
    );
}

fn der_utf8(value: &str) -> Vec<u8> {
    der_tlv(0x0c, value.as_bytes())
}
fn der_printable(value: &str) -> Vec<u8> {
    der_tlv(0x13, value.as_bytes())
}
fn der_octet(value: &[u8]) -> Vec<u8> {
    der_tlv(0x04, value)
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len < 0x100 {
        out.extend([0x81, len as u8]);
    } else {
        out.extend([0x82, (len >> 8) as u8, len as u8]);
    }
    out.extend_from_slice(content);
    out
}

fn der_tlv_parse(input: &[u8]) -> Option<(u8, &[u8])> {
    if input.len() < 2 {
        return None;
    }
    let tag = input[0];
    let mut len = input[1] as usize;
    let mut offset = 2;
    if len & 0x80 != 0 {
        let count = len & 0x7f;
        if count == 0 || count > 4 || input.len() < 2 + count {
            return None;
        }
        len = 0;
        for byte in &input[2..2 + count] {
            len = (len << 8) | (*byte as usize);
        }
        offset = 2 + count;
    }
    input
        .get(offset..offset + len)
        .map(|content| (tag, content))
}

fn attr_string(attributes: &[(Vec<u64>, Vec<u8>)], oid: &[u64]) -> Option<String> {
    let (_, value) = attributes
        .iter()
        .find(|(found, _)| found.as_slice() == oid)?;
    let (_, content) = der_tlv_parse(value)?;
    Some(String::from_utf8_lossy(content).into_owned())
}

#[tokio::test]
async fn admin_device_actions_for_apple_device() {
    let apns = FakeHttp::start().await;
    let setup = setup(apns.url().to_owned()).await;
    let tenant = setup.tenant.id.clone();
    let owner = setup.tenant.owner.clone();
    let now = Timestamp::now();
    let device = setup
        .server
        .state
        .depot
        .apple_device_authenticate(mttx_depot::AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-action-device".to_owned(),
            udid: "UDID-ACTION".to_owned(),
            certificate_id: "cert-action".to_owned(),
            enrollment_id: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        })
        .await
        .unwrap();
    let token = setup.tenant.token.clone();
    let actions_path = format!("/api/v1/tenants/{tenant}/devices/{}/actions", device.id);

    setup
        .server
        .post(&actions_path)
        .bearer(&token)
        .json(&serde_json::json!({"type":"wipe"}))
        .error(StatusCode::CONFLICT, "action-unsupported")
        .await;

    let action: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &actions_path,
        serde_json::json!({"type":"unenroll"}),
    )
    .await;
    assert_eq!(action.action_type, mttx_api::DeviceActionType::Unenroll);
    assert!(action.requested_at.is_some());
    assert!(action.delivered_at.is_none());
    assert_eq!(action.requested_by, Actor::Account { email: owner });

    setup
        .server
        .post(&actions_path)
        .bearer(&token)
        .json(&serde_json::json!({"type":"unenroll"}))
        .error(StatusCode::CONFLICT, "action-pending")
        .await;

    let detail: mttx_api::DeviceDetail = get_json(
        &setup,
        &token,
        &format!("/api/v1/tenants/{tenant}/devices/{}", device.id),
    )
    .await;
    assert_eq!(detail.summary.actions.len(), 1);
    assert_eq!(detail.summary.actions[0].id, action.id);
    assert!(detail.available_actions.is_empty());

    let action_path = format!("{actions_path}/{}", action.id);
    let fetched: mttx_api::DeviceAction = get_json(&setup, &token, &action_path).await;
    assert_eq!(fetched.id, action.id);
    let cancelled: mttx_api::DeviceAction = setup
        .server
        .delete(&action_path)
        .bearer(&token)
        .ok()
        .await
        .json();
    assert_eq!(cancelled.id, action.id);
    assert!(cancelled.cancelled_at.is_some());

    let second: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &actions_path,
        serde_json::json!({"type":"unenroll"}),
    )
    .await;
    assert_ne!(second.id, action.id);
    let next = setup
        .server
        .state
        .depot
        .apple_command_next(&tenant, &device.id, now.add_seconds(1))
        .await
        .unwrap()
        .expect("delivered command");
    assert_eq!(next.id, second.id);
    setup
        .server
        .delete(format!("{actions_path}/{}", second.id))
        .bearer(&token)
        .error(StatusCode::CONFLICT, "action-already-delivered")
        .await;
}

#[tokio::test]
async fn admin_enrollment_creates_apple_link_from_config() {
    let apns = FakeHttp::start().await;
    let setup = setup(apns.url().to_owned()).await;
    let tenant = setup.tenant.id.clone();
    let token = setup
        .server
        .token_for(&setup.tenant.owner, mttx_api::EnrollmentsCreate::NAME)
        .await;
    let created: mttx_api::EnrollmentCreated = setup
        .server
        .post(format!("/api/v1/tenants/{tenant}/enrollments"))
        .bearer(&token)
        .json(&serde_json::json!({"platform":"apple","expires_in_seconds":3600}))
        .created()
        .await
        .json();
    assert_eq!(created.platform, mttx_api::DevicePlatform::Apple);
    assert!(created.token.starts_with("aple_"));
    assert!(created.url.contains("/enroll/apple/"));
    assert!(created.android.is_none());
    let apple = created.apple.expect("apple details");
    assert!(apple.profile_url.ends_with("/profile"));
    assert!(!apple.code_required);
    assert_eq!(apple.max_devices, None);
    assert!(created.expires_at > Timestamp::now());
}

#[tokio::test]
async fn apple_apns_status_polls_signing_service() {
    let apns = FakeHttp::start().await;
    let plist_bytes = b"<plist><dict/></plist>".to_vec();
    let encoded_plist = base64::engine::general_purpose::STANDARD.encode(&plist_bytes);
    let response = services_api::LinkStatusResponse {
        id: "link-test".to_owned(),
        state: "signed".to_owned(),
        tenant_name: "Acme".to_owned(),
        server_origin: "http://mattrax.test".to_owned(),
        csr_fingerprint: "fingerprint".to_owned(),
        verified_email: Some("owner@acme.example".to_owned()),
        expires_at: Timestamp::now().unix_timestamp() + 600,
        plist: Some(encoded_plist.clone()),
    };
    let services = FakeHttp::start().await;
    services.set_fallback(FakeResponse::json(
        StatusCode::OK,
        &serde_json::to_value(&response).unwrap(),
    ));
    let setup = setup_with_services(apns.url().to_owned(), services.url().to_owned()).await;
    let tenant = setup.tenant.id.clone();
    let owner = setup.tenant.owner.clone();
    let now = Timestamp::now();
    setup
        .server
        .state
        .depot
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-apns-test".to_owned(),
            tenant_id: tenant.clone(),
            apple_id: "it@acme.example".to_owned(),
            encrypted_key: "encrypted-key".to_owned(),
            csr_der: Some(vec![0x30, 0x82, 0x01]),
            link_id: Some("link-test".to_owned()),
            poll_token: Some("poll-test".to_owned()),
            verification_url: Some("https://services.test/link/link-test".to_owned()),
            created_by: Actor::Account {
                email: owner.clone(),
            },
            created_at: now,
        })
        .await
        .unwrap();
    let status_path = format!("/api/v1/tenants/{tenant}/apple/apns");

    let devices_token = setup.server.token_for(&owner, "devices:read").await;
    setup
        .server
        .get(&status_path)
        .bearer(&devices_token)
        .error(StatusCode::FORBIDDEN, "insufficient-scope")
        .await;

    let manage_token = setup
        .server
        .token_for(&owner, "devices:read devices:manage")
        .await;
    for (path, payload) in [
        (
            format!("/api/v1/tenants/{tenant}/apple/apns/requests"),
            serde_json::json!({"apple_id":"it@acme.example"}),
        ),
        (
            format!("/api/v1/tenants/{tenant}/apple/apns/import"),
            serde_json::json!({"certificate":"certificate"}),
        ),
    ] {
        setup
            .server
            .post(&path)
            .bearer(&manage_token)
            .json(&payload)
            .error(StatusCode::FORBIDDEN, "insufficient-scope")
            .await;
    }
    assert!(services.requests().is_empty());

    let apns_token = setup.server.token_for(&owner, "apns:read").await;
    let status: mttx_api::AppleApnsStatus = setup
        .server
        .get(&status_path)
        .bearer(&apns_token)
        .ok()
        .await
        .json();
    let pending = status.pending.expect("pending request");
    assert_eq!(pending.id, "apple-apns-test");
    assert_eq!(pending.state, mttx_api::AppleApnsRequestState::Signed);
    assert_eq!(pending.plist, Some(encoded_plist));
    assert_eq!(pending.error, None);
    let requests = services.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, Method::GET);
    assert_eq!(
        requests[0].path,
        "/v1/apns/links/link-test?poll_token=poll-test"
    );
    let record = setup
        .server
        .state
        .depot
        .apple_apns_request_get(&tenant, "apple-apns-test")
        .await
        .unwrap()
        .expect("stored APNs request");
    assert_eq!(record.state, "signed");
    assert_eq!(record.plist, Some(plist_bytes));
}

async fn enroll_signed_apple_device(
    setup: &Setup,
    udid: &str,
    product_name: &str,
    unlock_token: Option<Vec<u8>>,
    complete_token_update: bool,
) -> (
    mttx_depot::AppleDeviceRecord,
    apple_certs::Certificate,
    apple_certs::PrivateKey,
) {
    let key = apple_certs::PrivateKey::generate_rsa_2048().expect("device key");
    let csr = apple_certs::generate_csr(&key, Some("Acme"), Some("Device")).expect("csr");
    let issued = setup
        .server
        .state
        .apple_pki
        .issue_certificate(&setup.tenant.id, &csr)
        .await
        .expect("issue certificate");
    let cert = apple_certs::Certificate::parse_pem_chain(&issued.certificate_chain_pem)
        .expect("chain")[0]
        .clone();
    mdm_plist(
        setup,
        &cert,
        &key,
        CHECKIN_TYPE,
        vec![
            ("MessageType", string("Authenticate")),
            ("UDID", string(udid)),
            ("DeviceName", string("Test Device")),
            ("Model", string("MacBookPro18,1")),
            ("ModelName", string("MacBook Pro")),
            ("OSVersion", string("15.0")),
            ("BuildVersion", string("24A")),
            ("ProductName", string(product_name)),
            ("SerialNumber", string(&format!("SER-{udid}"))),
            ("Topic", string("com.apple.mgmt.test")),
        ],
    )
    .await
    .ok();
    if complete_token_update {
        let mut entries = vec![
            ("MessageType", string("TokenUpdate")),
            ("UDID", string(udid)),
            ("Topic", string("com.apple.mgmt.test")),
            ("Token", plist::Value::Data(vec![1u8, 2, 3, 4])),
            ("PushMagic", string(&format!("magic-{udid}"))),
        ];
        if let Some(token) = unlock_token {
            entries.push(("UnlockToken", plist::Value::Data(token)));
        }
        mdm_plist(setup, &cert, &key, CHECKIN_TYPE, entries)
            .await
            .ok();
    }
    let device = setup
        .server
        .state
        .depot
        .apple_device_get_by_udid(&setup.tenant.id, udid)
        .await
        .unwrap()
        .expect("enrolled device");
    (device, cert, key)
}

async fn send_apple_idle(
    setup: &Setup,
    udid: &str,
    cert: &apple_certs::Certificate,
    key: &apple_certs::PrivateKey,
) -> plist::Value {
    let response = mdm_plist(
        setup,
        cert,
        key,
        XML,
        vec![("Status", string("Idle")), ("UDID", string(udid))],
    )
    .await
    .ok();
    plist::from_bytes(&response.body).expect("command plist")
}

async fn send_apple_result(
    setup: &Setup,
    udid: &str,
    cert: &apple_certs::Certificate,
    key: &apple_certs::PrivateKey,
    command_id: &str,
    status: &str,
) {
    mdm_plist(
        setup,
        cert,
        key,
        XML,
        vec![
            ("UDID", string(udid)),
            ("CommandUUID", string(command_id)),
            ("Status", string(status)),
        ],
    )
    .await
    .ok();
}

async fn send_apple_device_information_result(
    setup: &Setup,
    udid: &str,
    cert: &apple_certs::Certificate,
    key: &apple_certs::PrivateKey,
    command_id: &str,
    supervised: bool,
) {
    let mut queries = plist::Dictionary::new();
    queries.insert("IsSupervised".to_owned(), plist::Value::Boolean(supervised));
    mdm_plist(
        setup,
        cert,
        key,
        XML,
        vec![
            ("UDID", string(udid)),
            ("CommandUUID", string(command_id)),
            ("Status", string("Acknowledged")),
            ("QueryResponses", plist::Value::Dictionary(queries)),
        ],
    )
    .await
    .ok();
}

async fn acknowledge_device_information(
    setup: &Setup,
    udid: &str,
    cert: &apple_certs::Certificate,
    key: &apple_certs::PrivateKey,
    supervised: bool,
) {
    let idle = send_apple_idle(setup, udid, cert, key).await;
    let dict = idle.as_dictionary().expect("command dictionary");
    let command = dict
        .get("Command")
        .and_then(|value| value.as_dictionary())
        .expect("command");
    assert_eq!(
        command
            .get("RequestType")
            .and_then(|value| value.as_string()),
        Some("DeviceInformation")
    );
    let queries = command
        .get("Queries")
        .and_then(|value| value.as_array())
        .expect("queries");
    for expected in ["IsSupervised", "OSVersion", "Model", "SerialNumber"] {
        assert!(
            queries
                .iter()
                .any(|query| query.as_string() == Some(expected)),
            "missing query {expected}"
        );
    }
    let command_id = dict
        .get("CommandUUID")
        .and_then(|value| value.as_string())
        .expect("command uuid");
    send_apple_device_information_result(setup, udid, cert, key, command_id, supervised).await;
}

fn command_of(idle: &plist::Value) -> &plist::Dictionary {
    idle.as_dictionary()
        .and_then(|dict| dict.get("Command"))
        .and_then(|value| value.as_dictionary())
        .expect("command dictionary")
}

#[tokio::test]
async fn apple_action_command_mapping_results_pins_and_delete() {
    let apns = FakeHttp::start().await;
    let setup = setup(apns.url().to_owned()).await;
    let tenant = setup.tenant.id.clone();
    let token = setup.tenant.token.clone();

    let (mac, mac_cert, mac_key) = enroll_signed_apple_device(
        &setup,
        "UDID-MAC-ACTIONS",
        "macOS",
        Some(vec![9, 8, 7]),
        true,
    )
    .await;
    acknowledge_device_information(&setup, "UDID-MAC-ACTIONS", &mac_cert, &mac_key, true).await;
    let mac_path = format!("/api/v1/tenants/{tenant}/devices/{}", mac.id);
    let mac_actions = format!("{mac_path}/actions");

    let detail: mttx_api::DeviceDetail = get_json(&setup, &token, &mac_path).await;
    assert_eq!(
        detail.available_actions,
        vec![
            mttx_api::DeviceActionKind::Sync,
            mttx_api::DeviceActionKind::Restart,
            mttx_api::DeviceActionKind::Shutdown,
            mttx_api::DeviceActionKind::Lock,
            mttx_api::DeviceActionKind::Wipe,
            mttx_api::DeviceActionKind::Unenroll,
            mttx_api::DeviceActionKind::ClearPasscode,
        ]
    );

    // macOS lock includes a generated six-digit PIN in the command and API.
    let lock: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &mac_actions,
        serde_json::json!({"type":"lock","message":"Lost","phone_number":"123"}),
    )
    .await;
    assert_eq!(
        lock.action_type,
        mttx_api::DeviceActionType::Lock {
            message: Some("Lost".to_owned()),
            phone_number: Some("123".to_owned()),
        }
    );
    let lock_pin = lock.pin.clone().expect("macOS lock pin");
    assert_eq!(lock_pin.len(), 6);
    assert!(lock_pin.chars().all(|character| character.is_ascii_digit()));

    let fetched: mttx_api::DeviceAction =
        get_json(&setup, &token, &format!("{mac_actions}/{}", lock.id)).await;
    assert_eq!(fetched.pin, Some(lock_pin.clone()));
    let detail: mttx_api::DeviceDetail = get_json(&setup, &token, &mac_path).await;
    assert!(
        detail
            .summary
            .actions
            .iter()
            .all(|action| action.pin.is_none())
    );

    let idle = send_apple_idle(&setup, "UDID-MAC-ACTIONS", &mac_cert, &mac_key).await;
    let idle_dict = idle.as_dictionary().unwrap();
    assert_eq!(
        idle_dict
            .get("CommandUUID")
            .and_then(|value| value.as_string()),
        Some(lock.id.as_str())
    );
    let command = command_of(&idle);
    assert_eq!(
        command
            .get("RequestType")
            .and_then(|value| value.as_string()),
        Some("DeviceLock")
    );
    assert_eq!(
        command.get("PIN").and_then(|value| value.as_string()),
        Some(lock_pin.as_str())
    );
    assert_eq!(
        command.get("Message").and_then(|value| value.as_string()),
        Some("Lost")
    );
    assert_eq!(
        command
            .get("PhoneNumber")
            .and_then(|value| value.as_string()),
        Some("123")
    );
    send_apple_result(
        &setup,
        "UDID-MAC-ACTIONS",
        &mac_cert,
        &mac_key,
        &lock.id,
        "Acknowledged",
    )
    .await;
    let completed_lock: mttx_api::DeviceAction =
        get_json(&setup, &token, &format!("{mac_actions}/{}", lock.id)).await;
    assert!(completed_lock.acknowledged_at.is_some());
    assert!(completed_lock.completed_at.is_some());

    // macOS wipe maps to EraseDevice with its own PIN and records failures.
    let wipe: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &mac_actions,
        serde_json::json!({"type":"wipe"}),
    )
    .await;
    let wipe_pin = wipe.pin.clone().expect("macOS wipe pin");
    assert_ne!(wipe_pin, lock_pin);
    let idle = send_apple_idle(&setup, "UDID-MAC-ACTIONS", &mac_cert, &mac_key).await;
    let command = command_of(&idle);
    assert_eq!(
        command
            .get("RequestType")
            .and_then(|value| value.as_string()),
        Some("EraseDevice")
    );
    assert_eq!(
        command.get("PIN").and_then(|value| value.as_string()),
        Some(wipe_pin.as_str())
    );
    send_apple_result(
        &setup,
        "UDID-MAC-ACTIONS",
        &mac_cert,
        &mac_key,
        &wipe.id,
        "Error",
    )
    .await;
    let failed_wipe: mttx_api::DeviceAction =
        get_json(&setup, &token, &format!("{mac_actions}/{}", wipe.id)).await;
    assert!(failed_wipe.failed_at.is_some());
    assert!(failed_wipe.error.is_some());

    // ClearPasscode uses the stored unlock token.
    let clear: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &mac_actions,
        serde_json::json!({"type":"clear_passcode"}),
    )
    .await;
    let idle = send_apple_idle(&setup, "UDID-MAC-ACTIONS", &mac_cert, &mac_key).await;
    let command = command_of(&idle);
    assert_eq!(
        command
            .get("RequestType")
            .and_then(|value| value.as_string()),
        Some("ClearPasscode")
    );
    assert_eq!(
        command.get("UnlockToken").and_then(|value| value.as_data()),
        Some([9u8, 8, 7].as_slice())
    );
    send_apple_result(
        &setup,
        "UDID-MAC-ACTIONS",
        &mac_cert,
        &mac_key,
        &clear.id,
        "Acknowledged",
    )
    .await;

    // Sync is push-only and completes on the device's next check-in.
    let sync: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &mac_actions,
        serde_json::json!({"type":"sync"}),
    )
    .await;
    let sync_action: mttx_api::DeviceAction =
        get_json(&setup, &token, &format!("{mac_actions}/{}", sync.id)).await;
    assert!(sync_action.completed_at.is_none());
    let delivered = wait_for_action(&setup, &token, &mac_actions, &sync.id, |action| {
        action.delivered_at.is_some()
    })
    .await;
    assert!(delivered.failed_at.is_none());
    acknowledge_device_information(&setup, "UDID-MAC-ACTIONS", &mac_cert, &mac_key, true).await;
    let synced: mttx_api::DeviceAction =
        get_json(&setup, &token, &format!("{mac_actions}/{}", sync.id)).await;
    assert!(synced.completed_at.is_some());

    // Without a push token the device cannot be woken, so sync fails.
    let mac_record = setup
        .server
        .state
        .depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: None,
                search: Some("UDID-MAC-ACTIONS".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|device| device.udid == "UDID-MAC-ACTIONS")
        .expect("mac device");
    setup
        .server
        .state
        .depot
        .apple_device_clear_push(&tenant, &mac_record.id)
        .await
        .unwrap();
    let unreachable: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &mac_actions,
        serde_json::json!({"type":"sync"}),
    )
    .await;
    let failed = wait_for_action(&setup, &token, &mac_actions, &unreachable.id, |action| {
        action.failed_at.is_some()
    })
    .await;
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|error| error.contains("push token")),
        "{:?}",
        failed.error
    );

    // iOS supports lost mode actions but not ClearPasscode without an unlock token.
    let (iphone, iphone_cert, iphone_key) =
        enroll_signed_apple_device(&setup, "UDID-IPHONE-ACTIONS", "iPhone", None, true).await;
    acknowledge_device_information(
        &setup,
        "UDID-IPHONE-ACTIONS",
        &iphone_cert,
        &iphone_key,
        true,
    )
    .await;
    let iphone_path = format!("/api/v1/tenants/{tenant}/devices/{}", iphone.id);
    let iphone_actions = format!("{iphone_path}/actions");
    let detail: mttx_api::DeviceDetail = get_json(&setup, &token, &iphone_path).await;
    assert!(
        detail
            .available_actions
            .contains(&mttx_api::DeviceActionKind::EnableLostMode)
    );
    assert!(
        !detail
            .available_actions
            .contains(&mttx_api::DeviceActionKind::ClearPasscode)
    );

    let problem: mttx_api::Problem = setup
        .server
        .post(&iphone_actions)
        .bearer(&token)
        .json(&serde_json::json!({"type":"clear_passcode"}))
        .error(StatusCode::CONFLICT, "action-unsupported")
        .await
        .json();
    assert!(problem.detail.contains("unlock token"));

    let lost: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &iphone_actions,
        serde_json::json!({"type":"enable_lost_mode","message":"Lost","phone_number":"555","footnote":"Call"}),
    )
    .await;
    assert!(lost.pin.is_none());
    let idle = send_apple_idle(&setup, "UDID-IPHONE-ACTIONS", &iphone_cert, &iphone_key).await;
    let command = command_of(&idle);
    assert_eq!(
        command
            .get("RequestType")
            .and_then(|value| value.as_string()),
        Some("EnableLostMode")
    );
    assert_eq!(
        command.get("Footnote").and_then(|value| value.as_string()),
        Some("Call")
    );
    send_apple_result(
        &setup,
        "UDID-IPHONE-ACTIONS",
        &iphone_cert,
        &iphone_key,
        &lost.id,
        "Acknowledged",
    )
    .await;

    // Delete rules: enrolled is still managed; unenrolled can be removed.
    setup
        .server
        .delete(&iphone_path)
        .bearer(&token)
        .error(StatusCode::CONFLICT, "device-still-managed")
        .await;
    let unenroll: mttx_api::DeviceAction = post_json(
        &setup,
        &token,
        &iphone_actions,
        serde_json::json!({"type":"unenroll"}),
    )
    .await;
    let idle = send_apple_idle(&setup, "UDID-IPHONE-ACTIONS", &iphone_cert, &iphone_key).await;
    let command = command_of(&idle);
    assert_eq!(
        command
            .get("RequestType")
            .and_then(|value| value.as_string()),
        Some("RemoveProfile")
    );
    send_apple_result(
        &setup,
        "UDID-IPHONE-ACTIONS",
        &iphone_cert,
        &iphone_key,
        &unenroll.id,
        "Acknowledged",
    )
    .await;
    setup
        .server
        .delete(&iphone_path)
        .bearer(&token)
        .no_content()
        .await;
    setup
        .server
        .get(&iphone_path)
        .bearer(&token)
        .status(StatusCode::NOT_FOUND)
        .await;

    // An Apple device that never finished enrolling can be removed.
    let (enrolling, _cert, _key) =
        enroll_signed_apple_device(&setup, "UDID-ENROLLING-DELETE", "iPhone", None, false).await;
    let enrolling_path = format!("/api/v1/tenants/{tenant}/devices/{}", enrolling.id);
    setup
        .server
        .delete(&enrolling_path)
        .bearer(&token)
        .no_content()
        .await;
}

#[tokio::test]
async fn apple_device_information_records_supervision() {
    let apns = FakeHttp::start().await;
    let setup = setup(apns.url().to_owned()).await;
    let tenant = setup.tenant.id.clone();
    let token = setup.tenant.token.clone();

    let (iphone, cert, key) =
        enroll_signed_apple_device(&setup, "UDID-IPHONE-SUPERVISION", "iPhone", None, true).await;
    assert_eq!(iphone.supervised, None);
    let path = format!("/api/v1/tenants/{tenant}/devices/{}", iphone.id);
    let actions = format!("{path}/actions");

    let detail: mttx_api::DeviceDetail = get_json(&setup, &token, &path).await;
    assert_eq!(detail.facts.supervised, None);
    assert!(
        detail
            .available_actions
            .contains(&mttx_api::DeviceActionKind::Sync)
    );
    for kind in [
        mttx_api::DeviceActionKind::Restart,
        mttx_api::DeviceActionKind::Shutdown,
        mttx_api::DeviceActionKind::EnableLostMode,
    ] {
        assert!(!detail.available_actions.contains(&kind));
    }
    setup
        .server
        .post(&actions)
        .bearer(&token)
        .json(&serde_json::json!({"type":"restart"}))
        .error(StatusCode::CONFLICT, "action-unsupported")
        .await;

    acknowledge_device_information(&setup, "UDID-IPHONE-SUPERVISION", &cert, &key, true).await;
    let device = setup
        .server
        .state
        .depot
        .apple_device_get(&tenant, &iphone.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(device.supervised, Some(true));
    let detail: mttx_api::DeviceDetail = get_json(&setup, &token, &path).await;
    assert_eq!(detail.facts.supervised, Some(true));
    assert!(
        detail
            .available_actions
            .contains(&mttx_api::DeviceActionKind::Restart)
    );
    assert!(
        detail
            .available_actions
            .contains(&mttx_api::DeviceActionKind::EnableLostMode)
    );

    post_json::<mttx_api::DeviceAction>(
        &setup,
        &token,
        &actions,
        serde_json::json!({"type":"sync"}),
    )
    .await;
    acknowledge_device_information(&setup, "UDID-IPHONE-SUPERVISION", &cert, &key, false).await;
    let device = setup
        .server
        .state
        .depot
        .apple_device_get(&tenant, &iphone.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(device.supervised, Some(false));
    let detail: mttx_api::DeviceDetail = get_json(&setup, &token, &path).await;
    assert_eq!(detail.facts.supervised, Some(false));
    for kind in [
        mttx_api::DeviceActionKind::Restart,
        mttx_api::DeviceActionKind::EnableLostMode,
    ] {
        assert!(!detail.available_actions.contains(&kind));
    }
}
