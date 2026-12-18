//! Simulated Apple MDM client test against a fake APNs server.

#![allow(clippy::unwrap_used)]

use apple_certs::*;
use apple_dm_policy::{ApplePolicyKind, PolicyConditions};
use apple_dm_protocol::*;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http::{Method, StatusCode as Code};
use mttx_api::*;
use mttx_api::{
    AppleApnsRequestState as ApnsState, AppleApnsStatus as ApnsStatus, DeviceAction as DA,
    DeviceActionKind as AK, DeviceActionType as AT, DeviceDetail as DD, DevicePlatform as DP,
    EnrollmentCreated as Created, Problem as ApiProblem,
};
use mttx_api_backend::apple_deploy::{prepare_apple_compilation, store_apple_compilation};
use mttx_config_schema::{
    AppleConfig, AppleEnrollment, ApplePolicy, ApplePolicyContent, PolicyEntry,
};
use mttx_depot::AppleDeviceState::{
    Enrolled as AED, Enrolling as AE, Unenrolled as AUN, Unenrolling as AU,
};
use mttx_depot::*;
use mttx_domain::{Actor, Email, Sha256, TenantId, Timestamp};
use mttx_testkit::{FakeHttp, FakeResponse, TestResponse, TestServer, TestTenant, eventually};
use serde_json::{Value, json, to_value, to_vec};

fn ts() -> Timestamp {
    Timestamp::now()
}

const CHECKIN_TYPE: &str = "application/x-apple-aspen-mdm-checkin";
const XML: &str = "application/xml";

fn profile_plist() -> Vec<u8> {
    r#"<plist version="1.0"><dict><key>PayloadContent</key><array><dict><key>PayloadType</key><string>com.apple.wifi.managed</string><key>SSID_STR</key><string>Acme</string></dict></array><key>PayloadDisplayName</key><string>Wi-Fi</string><key>PayloadIdentifier</key><string>com.acme.wifi</string><key>PayloadType</key><string>Configuration</string><key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABC</string><key>PayloadVersion</key><integer>1</integer></dict></plist>"#.as_bytes().to_vec()
}

fn filter(state: Option<AppleDeviceState>, search: Option<&str>) -> AppleDeviceFilter {
    AppleDeviceFilter {
        state,
        search: search.map(str::to_owned),
        limit: 10,
        cursor: None,
    }
}

struct Setup {
    srv: TestServer,
    tenant: TestTenant,
    enrollment_token: String,
}

impl Setup {
    fn depot(&self) -> &dyn Depot {
        self.srv.state.depot.as_ref()
    }

    async fn device(&self, id: &str) -> AppleDeviceRecord {
        self.depot()
            .apple_device_get(&self.tenant.id, id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn pget<T: serde::de::DeserializeOwned>(&self, path: &str) -> T {
        get_json(self, &self.tenant.token, path).await
    }

    async fn ppost<T: serde::de::DeserializeOwned>(&self, path: &str, body: Value) -> T {
        post_json(self, &self.tenant.token, path, body).await
    }

    async fn perror(&self, path: &str, body: Value, status: Code, code: &str) {
        self.srv
            .post(path)
            .bearer(&self.tenant.token)
            .json(&body)
            .error(status, code)
            .await;
    }
}

async fn setup(apns_url: String) -> Setup {
    setup_with_services(apns_url, "http://services.test".into()).await
}

async fn setup_with_services(apns_url: String, services_url: String) -> Setup {
    let srv = TestServer::builder()
        .without_mail()
        .services_url(services_url)
        .apns_url(apns_url)
        .build()
        .await;
    let st = &srv.state;
    let tenant = srv.tenant().await;
    let owner = tenant.owner.clone();
    let now = ts();
    let actor = Actor::Account {
        email: owner.clone(),
    };
    let k = PrivateKey::generate_rsa_2048().unwrap();
    let u = now.unix_timestamp();
    let apns_cert =
        Certificate::self_signed_with_uid(&k, "Fake APNs", "com.apple.mgmt.test", u - 60, u + 3600)
            .unwrap();
    let purpose = mttx_api_backend::apple_push::key_purpose(&tenant.id, "apple-apns-setup");
    let pem = k.to_pkcs8_pem().unwrap();
    let encrypted = st.crypto.encrypt_bytes(&purpose, pem.as_bytes()).unwrap();
    let request = NewAppleApnsRequest {
        id: "apple-apns-setup".into(),
        tenant_id: tenant.id.clone(),
        apple_id: "it@acme.example".into(),
        encrypted_key: encrypted,
        csr_der: None,
        link_id: None,
        poll_token: None,
        verification_url: None,
        created_by: actor.clone(),
        created_at: now,
    };
    let ac = |r| st.depot.apple_apns_request_create(r);
    ac(request).await.unwrap();
    let import = AppleApnsImport {
        certificate_pem: apns_cert.to_pem(),
        topic: "com.apple.mgmt.test".into(),
        fingerprint: apns_cert.fingerprint_sha256(),
        not_before: now.add_seconds(-60),
        not_after: now.add_seconds(3600),
        imported_by: actor.clone(),
        imported_at: now,
    };
    let acd = |i| {
        st.depot
            .apple_apns_request_complete(&tenant.id, "apple-apns-setup", i)
    };
    acd(import).await.unwrap();

    let mut config = mttx_testkit::minimal_config(&tenant.id, &owner);
    config.tenant.server = Some("http://mattrax.test".into());
    config.tenant.apple = Some(AppleConfig {
        enrollment: Some(AppleEnrollment {
            code: None,
            max_devices: None,
            asset_tag: None,
        }),
    });
    config.policies = vec![PolicyEntry::Apple(ApplePolicy {
        source: "policies/apple/wifi.mobileconfig".into(),
        kind: ApplePolicyKind::Profile,
        raw: false,
        conditions: Some(PolicyConditions {
            os: Some(apple_dm_policy::Os::Macos),
            os_version: Some(">= 17".into()),
        }),
        content: ApplePolicyContent::from_bytes(profile_plist()),
    })];
    let config_bytes = to_vec(&config).unwrap();
    let config_sha = Sha256::from_bytes(&config_bytes);
    let key = mttx_api_backend::state::config_key(&tenant.id, &config_sha);
    st.storage.put(&key, &config_bytes).await.unwrap();
    let prepared = prepare_apple_compilation(st, &tenant.id, &config, "http://mattrax.test")
        .await
        .unwrap();
    let deployment = NewDeployment {
        config: config_sha,
        message: Some("apple test".into()),
        secrets: Vec::new(),
        files: Vec::new(),
        accounts: vec![owner],
        warnings: vec![],
    };
    let dc = |dep| st.depot.deployment_create(&tenant.id, dep, &actor);
    let r = dc(deployment).await.unwrap();
    let version = match r {
        DeploymentCreate::Created(deployment) => deployment.version,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    let sc = |v, p| store_apple_compilation(st, &tenant.id, v, p);
    sc(version, &prepared).await.unwrap();
    let ap = |v| st.depot.deployment_approve(&tenant.id, v, true, &actor);
    ap(version).await.unwrap();

    let enrollment_token = format!("aple_test_{}", ulid::Ulid::generate());
    let enrollment = NewAppleEnrollment {
        id: format!("aen_{}", ulid::Ulid::generate()),
        tenant_id: tenant.id.clone(),
        token_sha256: mttx_api_backend::crypto::hash_secret(&enrollment_token),
        expires_at: now.add_minutes(60),
        max_devices: None,
        created_at: now,
    };
    let ec = |e| st.depot.apple_enrollment_create(e);
    ec(enrollment).await.unwrap();
    Setup {
        srv,
        tenant,
        enrollment_token,
    }
}

async fn get_json<T: serde::de::DeserializeOwned>(s: &Setup, token: &str, path: &str) -> T {
    s.srv.get(path).bearer(token).ok().await.json()
}

async fn post_json<T: serde::de::DeserializeOwned>(
    s: &Setup,
    token: &str,
    path: &str,
    body: Value,
) -> T {
    s.srv
        .post(path)
        .bearer(token)
        .json(&body)
        .created()
        .await
        .json()
}

async fn wait_for_action(
    s: &Setup,
    token: &str,
    actions_path: &str,
    action_id: &str,
    done: impl Fn(&DA) -> bool,
) -> DA {
    eventually(&format!("action {action_id} state"), || async {
        let action: DA = get_json(s, token, &format!("{actions_path}/{action_id}")).await;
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
    s: &Setup,
    method: Method,
    path: &str,
    body: Vec<u8>,
    cert: &Certificate,
    key: &PrivateKey,
    content_type: &str,
) -> TestResponse {
    let signature =
        cms_sign_with_attributes(&body, cert, key, &[], false).expect("sign mdm request");
    s.srv
        .request(method, path)
        .header("content-type", content_type)
        .header("mdm-signature", STANDARD.encode(signature))
        .body(body)
        .send()
        .await
}

async fn mdm_plist(
    s: &Setup,
    cert: &Certificate,
    key: &PrivateKey,
    content_type: &str,
    entries: Vec<(&str, plist::Value)>,
) -> TestResponse {
    let body = plist_body(&checkin_value(entries));
    signed_mdm(
        s,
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
    let s = setup(apns.url().to_owned()).await;
    let tenant = s.tenant.id.clone();

    // 1. Enrollment page and signed profile.
    let enroll = format!("/enroll/apple/{}", s.enrollment_token);
    let page = s.srv.get(&enroll).ok().await;
    assert!(page.text().contains("Download enrollment profile"));
    let profile = s.srv.get(format!("{enroll}/profile")).ok().await;
    assert!(profile.header("content-type") == Some("application/x-apple-aspen-config"));
    let parsed = cms_parse_signed_data(&profile.body).unwrap();
    let pv: plist::Value = plist::from_bytes(&parsed.content.unwrap()).unwrap();
    let dict = pv.as_dictionary().unwrap();
    let payload = dict.get("PayloadContent").unwrap().as_array().unwrap();
    let sp = payload[0].as_dictionary().unwrap();
    let mp = payload[1].as_dictionary().unwrap();
    assert!(sp.get("PayloadType").unwrap().as_string() == Some("com.apple.security.scep"));
    let challenge = sp.get("Challenge").unwrap().as_string().unwrap().to_owned();
    let scep_url = sp.get("URL").unwrap().as_string().unwrap().to_owned();
    assert!(mp.get("Topic").unwrap().as_string() == Some("com.apple.mgmt.test"));
    assert!(mp.get("ServerURL").unwrap().as_string() == Some("http://mattrax.test/mdm/apple/mdm"));
    let signer = parsed.signer_certificate.unwrap();
    let ca = s.depot().apple_ca_current(&tenant).await.unwrap().unwrap();
    let ca_cert = Certificate::from_pem(&ca.cert_pem).unwrap();
    assert!(signer.verify_signed_by(&ca_cert).is_ok());

    // 2. SCEP GetCACert + PKIOperation with the one-time challenge.
    let scep_path = scep_url.strip_prefix("http://mattrax.test").unwrap();
    let ca_url = format!("{scep_path}?operation=GetCACert");
    let ca_body = s.srv.get(ca_url).ok().await.body;
    assert_eq!(ca_body.as_ref(), ca_cert.to_der());

    let now = ts().unix_timestamp();
    let dkey = PrivateKey::generate_rsa_2048().unwrap();
    let csr = generate_csr_with_challenge(
        &dkey,
        Some("Acme Device"),
        Some(tenant.as_str()),
        Some(&challenge),
    )
    .unwrap();
    assert!(scep::csr_challenge_password(&csr).as_deref() == Some(challenge.as_str()));
    let temp_cert =
        Certificate::self_signed_ca(&dkey, "scep-device", now - 60, now + 3600).unwrap();
    let encrypted = cms_enveloped_encrypt(&csr, &ca_cert).unwrap();
    let attrs = vec![
        (scep::OID_SCEP_TRANSACTION_ID.to_vec(), der_utf8("tx-1")),
        (scep::OID_SCEP_MESSAGE_TYPE.to_vec(), der_printable("19")),
        (scep::OID_SCEP_SENDER_NONCE.to_vec(), der_octet(&[7u8; 16])),
    ];
    let scep_req = cms_sign_with_attributes(&encrypted, &temp_cert, &dkey, &attrs, true).unwrap();
    let scep_op = |body: Vec<u8>| {
        s.srv
            .post(format!("{scep_path}?operation=PKIOperation"))
            .header("content-type", "application/x-pki-message")
            .body(body)
            .ok()
    };
    let parsed_r = cms_parse_signed_data(&scep_op(scep_req.clone()).await.body).unwrap();
    assert!(attr_string(&parsed_r.attributes, &scep::OID_SCEP_PKI_STATUS).as_deref() == Some("0"));
    let content = parsed_r.content.unwrap();
    let inner = cms_enveloped_decrypt(&content, &temp_cert, &dkey).unwrap();
    let issued = cms_parse_signed_data(&inner).unwrap();
    let icert = issued.certificates.first().cloned().unwrap();
    assert!(icert.verify_signed_by(&ca_cert).is_ok());
    assert!(icert.matches_private_key(&dkey));

    // Reusing the challenge fails with a CertRep failure.
    let reused = cms_parse_signed_data(&scep_op(scep_req).await.body).unwrap();
    assert!(attr_string(&reused.attributes, &scep::OID_SCEP_PKI_STATUS).as_deref() == Some("2"));

    // 3. Authenticate.
    let mdm = |entries| mdm_plist(&s, &icert, &dkey, CHECKIN_TYPE, entries);
    let xml = |entries| mdm_plist(&s, &icert, &dkey, XML, entries);
    let auth = vec![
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
    ];
    mdm(auth).await.ok();
    let page = s
        .depot()
        .apple_device_list(&tenant, filter(None, None))
        .await
        .unwrap();
    assert!(page.items.len() == 1 && page.items[0].udid == "UDID-1" && page.items[0].state == AE);
    let device = page.items[0].clone();

    // 4. TokenUpdate stores push credentials and sends a push.
    let update = vec![
        ("MessageType", string("TokenUpdate")),
        ("UDID", string("UDID-1")),
        ("Topic", string("com.apple.mgmt.test")),
        ("Token", plist::Value::Data(vec![1u8, 2, 3, 4])),
        ("PushMagic", string("magic-1")),
    ];
    mdm(update).await.ok();
    let device = s.device(&device.id).await;
    assert!(device.state == AED && device.push_magic.as_deref() == Some("magic-1"));
    let push = eventually("push to fake APNs", || async {
        apns.requests().into_iter().next()
    })
    .await;
    assert_eq!(push.method, Method::POST);
    assert!(push.path.starts_with("/3/device/01020304"), "{}", push.path);
    let push_body = String::from_utf8_lossy(&push.body);
    assert!(push_body.contains(r#"{"mdm":"magic-1"}"#), "{push_body}");

    // 5. DDM tokens/decl-items before the condition matches.
    let dm = |endpoint: &str, data: Option<plist::Value>| {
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
    let tokens1: TokensResponse = mdm(dm("tokens", None)).await.ok().json();
    let token1 = tokens1.sync_tokens.declarations_token;
    let items1: DeclarationItemsResponse = mdm(dm("declaration-items", None)).await.ok().json();
    assert_eq!(items1.declarations.configurations.len(), 1);

    // 6. Status report changes facts; the policy now matches.
    let status_text = r#"{"StatusItems":{"device":{"operating-system":{"version":"18.0","marketing-name":"macOS"},"model":{"marketing-name":"MacBook Pro"},"identifier":{"serial-number":"SERIAL1","udid":"UDID-1"}}}}"#;
    let status_data =
        plist::Value::Data(to_vec(&serde_json::from_str::<Value>(status_text).unwrap()).unwrap());
    mdm(dm("status", Some(status_data))).await.ok();
    let tokens2: TokensResponse = mdm(dm("tokens", None)).await.ok().json();
    let token2 = tokens2.sync_tokens.declarations_token;
    assert!(
        token1 != token2,
        "manifest token should change when facts change"
    );

    let items2: DeclarationItemsResponse = mdm(dm("declaration-items", None)).await.ok().json();
    assert_eq!(items2.declarations.configurations.len(), 2);
    let policy_id = items2
        .declarations
        .configurations
        .iter()
        .find(|item| item.identifier != "13DE3EE0-D5A8-46E9-B967-27E56A4D918F")
        .unwrap()
        .identifier
        .clone();
    let decl: DeclarationResponse =
        mdm(dm(&format!("declaration/configuration/{policy_id}"), None))
            .await
            .ok()
            .json();
    assert_eq!(decl.ty, "com.apple.configuration.legacy");
    assert_eq!(decl.payload["Authentication"]["Type"].as_str(), Some("MDM"));
    let profile_url = decl.payload["ProfileURL"].as_str().unwrap().to_owned();

    // 7. Asset route requires the MDM signature and serves the signed profile.
    let asset_path = profile_url.strip_prefix("http://mattrax.test").unwrap();
    s.srv.get(asset_path).status(Code::BAD_REQUEST).await;
    let asset = signed_mdm(
        &s,
        Method::GET,
        asset_path,
        Vec::new(),
        &icert,
        &dkey,
        "application/octet-stream",
    )
    .await
    .ok();
    assert!(asset.header("content-type") == Some("application/x-apple-aspen-config"));
    let asset_parsed = cms_parse_signed_data(&asset.body).unwrap();
    assert!(asset_parsed.content.as_deref() == Some(profile_plist().as_slice()));

    // 8. DeviceInformation queued at TokenUpdate is answered, then the queued
    // unenroll command is delivered once and completes the device.
    acknowledge_device_information(&s, "UDID-1", &icert, &dkey, false).await;
    let cmd_id = format!("acmd_{}", ulid::Ulid::generate());
    let command = NewAppleCommand {
        id: cmd_id.clone(),
        tenant_id: tenant.clone(),
        device_id: device.id.clone(),
        user_id: None,
        command_type: "unenroll".into(),
        payload: "{}".into(),
        created_at: ts(),
    };
    s.depot().apple_command_queue(command).await.unwrap();
    s.depot()
        .apple_device_set_state(&tenant, &device.id, AU, ts())
        .await
        .unwrap();
    let idle = send_apple_idle(&s, "UDID-1", &icert, &dkey).await;
    let dict = idle.as_dictionary().unwrap();
    assert!(dict.get("CommandUUID").unwrap().as_string() == Some(cmd_id.as_str()));
    cmd_is(command_of(&idle), "RequestType", "RemoveProfile");
    let result = || {
        xml(vec![
            ("UDID", string("UDID-1")),
            ("CommandUUID", string(&cmd_id)),
            ("Status", string("Acknowledged")),
        ])
    };
    result().await.ok();
    result().await.ok();
    let device = s.device(&device.id).await;
    assert_eq!(device.state, AUN);
    let idle = send_apple_idle(&s, "UDID-1", &icert, &dkey).await;
    let request = idle
        .as_dictionary()
        .and_then(|d| d.get("Command"))
        .and_then(|v| v.as_dictionary())
        .and_then(|c| c.get("RequestType"))
        .and_then(|v| v.as_string());
    assert!(request != Some("RemoveProfile"));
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
    let s = setup(apns.url().to_owned()).await;
    let t = s.tenant.id.clone();
    let owner = s.tenant.owner.clone();
    let now = ts();
    let device = s
        .depot()
        .apple_device_authenticate(AppleAuthenticateInput {
            tenant_id: t.clone(),
            new_device_id: "apple-action-device".into(),
            udid: "UDID-ACTION".into(),
            certificate_id: "cert-action".into(),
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
    let tk = s.tenant.token.clone();
    let ap = format!("/api/v1/tenants/{t}/devices/{}/actions", device.id);
    s.perror(
        &ap,
        json!({"type":"wipe"}),
        Code::CONFLICT,
        "action-unsupported",
    )
    .await;
    let action: DA = s.ppost(&ap, json!({"type":"unenroll"})).await;
    assert!(action.action_type == AT::Unenroll && action.requested_at.is_some());
    assert!(
        action.delivered_at.is_none() && action.requested_by == Actor::Account { email: owner }
    );
    s.perror(
        &ap,
        json!({"type":"unenroll"}),
        Code::CONFLICT,
        "action-pending",
    )
    .await;
    let mp = format!("/api/v1/tenants/{t}/devices/{}", device.id);
    let detail: DD = s.pget(&mp).await;
    assert!(detail.summary.actions.len() == 1 && detail.summary.actions[0].id == action.id);
    assert!(detail.available_actions.is_empty());
    let action_path = format!("{ap}/{}", action.id);
    let fetched: DA = s.pget(&action_path).await;
    assert_eq!(fetched.id, action.id);
    let cancelled: DA = s.srv.delete(&action_path).bearer(&tk).ok().await.json();
    assert!(cancelled.id == action.id && cancelled.cancelled_at.is_some());
    let second: DA = s.ppost(&ap, json!({"type":"unenroll"})).await;
    assert_ne!(second.id, action.id);
    let next = s
        .depot()
        .apple_command_next(&t, &device.id, now.add_seconds(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.id, second.id);
    s.srv
        .delete(&format!("{ap}/{}", second.id))
        .bearer(&tk)
        .error(Code::CONFLICT, "action-already-delivered")
        .await;
}

#[tokio::test]
async fn admin_enrollment_creates_apple_link_from_config() {
    let apns = FakeHttp::start().await;
    let s = setup(apns.url().to_owned()).await;
    let tenant = s.tenant.id.clone();
    let token = s
        .srv
        .token_for(&s.tenant.owner, EnrollmentsCreate::NAME)
        .await;
    let created: Created = s
        .srv
        .post(format!("/api/v1/tenants/{tenant}/enrollments"))
        .bearer(&token)
        .json(&json!({"platform":"apple","expires_in_seconds":3600}))
        .created()
        .await
        .json();
    assert_eq!(created.platform, DP::Apple);
    assert!(created.token.starts_with("aple_"));
    assert!(created.url.contains("/enroll/apple/"));
    assert!(created.android.is_none());
    let apple = created.apple.expect("apple details");
    assert!(apple.profile_url.ends_with("/profile"));
    assert!(!apple.code_required);
    assert_eq!(apple.max_devices, None);
    assert!(created.expires_at > ts());
}

#[tokio::test]
async fn apple_apns_status_polls_signing_service() {
    let apns = FakeHttp::start().await;
    let plist_bytes = b"<plist><dict/></plist>".to_vec();
    let encoded = STANDARD.encode(&plist_bytes);
    let r = services_api::LinkStatusResponse {
        id: "link-test".into(),
        state: "signed".into(),
        tenant_name: "Acme".into(),
        server_origin: "http://mattrax.test".into(),
        csr_fingerprint: "fingerprint".into(),
        verified_email: Some("owner@acme.example".into()),
        expires_at: ts().unix_timestamp() + 600,
        plist: Some(encoded.clone()),
    };
    let services = FakeHttp::start().await;
    services.set_fallback(FakeResponse::json(Code::OK, &to_value(&r).unwrap()));
    let s = setup_with_services(apns.url().to_owned(), services.url().to_owned()).await;
    let t = s.tenant.id.clone();
    let owner = s.tenant.owner.clone();
    let now = ts();
    s.depot()
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-apns-test".into(),
            tenant_id: t.clone(),
            apple_id: "it@acme.example".into(),
            encrypted_key: "encrypted-key".into(),
            csr_der: Some(vec![0x30, 0x82, 0x01]),
            link_id: Some("link-test".into()),
            poll_token: Some("poll-test".into()),
            verification_url: Some("https://services.test/link/link-test".into()),
            created_by: Actor::Account {
                email: owner.clone(),
            },
            created_at: now,
        })
        .await
        .unwrap();
    let path = format!("/api/v1/tenants/{t}/apple/apns");
    let devices = s.srv.token_for(&owner, "devices:read").await;
    s.srv
        .get(&path)
        .bearer(&devices)
        .error(Code::FORBIDDEN, "insufficient-scope")
        .await;
    let manage = s.srv.token_for(&owner, "devices:read devices:manage").await;
    for (path, body) in [
        (
            format!("/api/v1/tenants/{t}/apple/apns/requests"),
            json!({"apple_id":"it@acme.example"}),
        ),
        (
            format!("/api/v1/tenants/{t}/apple/apns/import"),
            json!({"certificate":"certificate"}),
        ),
    ] {
        s.srv
            .post(&path)
            .bearer(&manage)
            .json(&body)
            .error(Code::FORBIDDEN, "insufficient-scope")
            .await;
    }
    assert!(services.requests().is_empty());
    let token = s.srv.token_for(&owner, "apns:read").await;
    let status: ApnsStatus = s.srv.get(&path).bearer(&token).ok().await.json();
    let pending = status.pending.unwrap();
    assert!(pending.id == "apple-apns-test" && pending.state == ApnsState::Signed);
    assert!(pending.plist == Some(encoded) && pending.error.is_none());
    let requests = services.requests();
    assert!(requests.len() == 1 && requests[0].method == Method::GET);
    assert!(requests[0].path == "/v1/apns/links/link-test?poll_token=poll-test");
    let record = s
        .depot()
        .apple_apns_request_get(&t, "apple-apns-test")
        .await
        .unwrap()
        .unwrap();
    assert!(record.state == "signed" && record.plist == Some(plist_bytes));
}

async fn enroll_signed_apple_device(
    s: &Setup,
    udid: &str,
    product_name: &str,
    unlock_token: Option<Vec<u8>>,
    complete_token_update: bool,
) -> (AppleDeviceRecord, Certificate, PrivateKey) {
    let key = PrivateKey::generate_rsa_2048().expect("device key");
    let csr = generate_csr(&key, Some("Acme"), Some("Device")).expect("csr");
    let issued = s
        .srv
        .state
        .apple_pki
        .issue_certificate(&s.tenant.id, &csr)
        .await
        .expect("issue certificate");
    let cert =
        Certificate::parse_pem_chain(&issued.certificate_chain_pem).expect("chain")[0].clone();
    mdm_plist(
        s,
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
        mdm_plist(s, &cert, &key, CHECKIN_TYPE, entries).await.ok();
    }
    let device = s
        .depot()
        .apple_device_get_by_udid(&s.tenant.id, udid)
        .await
        .unwrap()
        .expect("enrolled device");
    (device, cert, key)
}

struct DeviceSession<'a> {
    s: &'a Setup,
    udid: &'a str,
    cert: &'a Certificate,
    key: &'a PrivateKey,
}

impl<'a> DeviceSession<'a> {
    fn new(s: &'a Setup, udid: &'a str, cert: &'a Certificate, key: &'a PrivateKey) -> Self {
        Self { s, udid, cert, key }
    }
    async fn idle(&self) -> plist::Value {
        send_apple_idle(self.s, self.udid, self.cert, self.key).await
    }
    async fn result(&self, id: &str, status: &str) {
        send_apple_result(self.s, self.udid, self.cert, self.key, id, status).await;
    }
    async fn ack(&self, supervised: bool) {
        acknowledge_device_information(self.s, self.udid, self.cert, self.key, supervised).await;
    }
}

async fn send_apple_idle(
    s: &Setup,
    udid: &str,
    cert: &Certificate,
    key: &PrivateKey,
) -> plist::Value {
    let r = mdm_plist(
        s,
        cert,
        key,
        XML,
        vec![("Status", string("Idle")), ("UDID", string(udid))],
    )
    .await
    .ok();
    plist::from_bytes(&r.body).expect("command plist")
}

async fn send_apple_result(
    s: &Setup,
    udid: &str,
    cert: &Certificate,
    key: &PrivateKey,
    cmd_id: &str,
    status: &str,
) {
    mdm_plist(
        s,
        cert,
        key,
        XML,
        vec![
            ("UDID", string(udid)),
            ("CommandUUID", string(cmd_id)),
            ("Status", string(status)),
        ],
    )
    .await
    .ok();
}

async fn send_apple_device_information_result(
    s: &Setup,
    udid: &str,
    cert: &Certificate,
    key: &PrivateKey,
    cmd_id: &str,
    supervised: bool,
) {
    let mut queries = plist::Dictionary::new();
    queries.insert("IsSupervised".into(), plist::Value::Boolean(supervised));
    mdm_plist(
        s,
        cert,
        key,
        XML,
        vec![
            ("UDID", string(udid)),
            ("CommandUUID", string(cmd_id)),
            ("Status", string("Acknowledged")),
            ("QueryResponses", plist::Value::Dictionary(queries)),
        ],
    )
    .await
    .ok();
}

async fn acknowledge_device_information(
    s: &Setup,
    udid: &str,
    cert: &Certificate,
    key: &PrivateKey,
    supervised: bool,
) {
    let idle = send_apple_idle(s, udid, cert, key).await;
    let dict = idle.as_dictionary().expect("command dictionary");
    let command = dict
        .get("Command")
        .and_then(|value| value.as_dictionary())
        .expect("command");
    cmd_is(command, "RequestType", "DeviceInformation");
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
    let cmd_id = dict
        .get("CommandUUID")
        .and_then(|value| value.as_string())
        .expect("command uuid");
    send_apple_device_information_result(s, udid, cert, key, cmd_id, supervised).await;
}

fn command_of(idle: &plist::Value) -> &plist::Dictionary {
    idle.as_dictionary()
        .and_then(|dict| dict.get("Command"))
        .and_then(|value| value.as_dictionary())
        .expect("command dictionary")
}

fn cmd_is(dict: &plist::Dictionary, key: &str, expected: &str) {
    assert_eq!(dict.get(key).and_then(|v| v.as_string()), Some(expected));
}

fn cmd_data(dict: &plist::Dictionary, key: &str, expected: &[u8]) {
    assert_eq!(dict.get(key).and_then(|v| v.as_data()), Some(expected));
}

#[tokio::test]
async fn apple_action_command_mapping_results_pins_and_delete() {
    let apns = FakeHttp::start().await;
    let s = setup(apns.url().to_owned()).await;
    let t = s.tenant.id.clone();
    let tk = s.tenant.token.clone();

    let (mac, mc, mk) =
        enroll_signed_apple_device(&s, "UDID-MAC-ACTIONS", "macOS", Some(vec![9, 8, 7]), true)
            .await;
    let md = DeviceSession::new(&s, "UDID-MAC-ACTIONS", &mc, &mk);
    md.ack(true).await;
    let mp = format!("/api/v1/tenants/{t}/devices/{}", mac.id);
    let ap = format!("{mp}/actions");

    let detail: DD = s.pget(&mp).await;
    assert_eq!(
        detail.available_actions,
        vec![
            AK::Sync,
            AK::Restart,
            AK::Shutdown,
            AK::Lock,
            AK::Wipe,
            AK::Unenroll,
            AK::ClearPasscode
        ]
    );

    // macOS lock includes a generated six-digit PIN in the command and API.
    let lock: DA = s
        .ppost(
            &ap,
            json!({"type":"lock","message":"Lost","phone_number":"123"}),
        )
        .await;
    assert_eq!(
        lock.action_type,
        AT::Lock {
            message: Some("Lost".into()),
            phone_number: Some("123".into())
        }
    );
    let lock_pin = lock.pin.clone().unwrap();
    assert!(lock_pin.len() == 6 && lock_pin.chars().all(|c| c.is_ascii_digit()));
    let fetched: DA = s.pget(&format!("{ap}/{}", lock.id)).await;
    assert_eq!(fetched.pin, Some(lock_pin.clone()));
    let detail: DD = s.pget(&mp).await;
    assert!(detail.summary.actions.iter().all(|a| a.pin.is_none()));

    let idle = md.idle().await;
    assert_eq!(
        idle.as_dictionary()
            .unwrap()
            .get("CommandUUID")
            .unwrap()
            .as_string(),
        Some(lock.id.as_str())
    );
    let command = command_of(&idle);
    cmd_is(command, "RequestType", "DeviceLock");
    assert!(command.get("PIN").unwrap().as_string() == Some(lock_pin.as_str()));
    cmd_is(command, "Message", "Lost");
    cmd_is(command, "PhoneNumber", "123");
    md.result(&lock.id, "Acknowledged").await;
    let done: DA = s.pget(&format!("{ap}/{}", lock.id)).await;
    assert!(done.acknowledged_at.is_some() && done.completed_at.is_some());

    // macOS wipe maps to EraseDevice with its own PIN and records failures.
    let wipe: DA = s.ppost(&ap, json!({"type":"wipe"})).await;
    let wipe_pin = wipe.pin.clone().unwrap();
    assert_ne!(wipe_pin, lock_pin);
    let idle = md.idle().await;
    let command = command_of(&idle);
    cmd_is(command, "RequestType", "EraseDevice");
    assert!(command.get("PIN").unwrap().as_string() == Some(wipe_pin.as_str()));
    md.result(&wipe.id, "Error").await;
    let failed: DA = s.pget(&format!("{ap}/{}", wipe.id)).await;
    assert!(failed.failed_at.is_some() && failed.error.is_some());

    // ClearPasscode uses the stored unlock token.
    let clear: DA = s.ppost(&ap, json!({"type":"clear_passcode"})).await;
    let idle = md.idle().await;
    cmd_is(command_of(&idle), "RequestType", "ClearPasscode");
    cmd_data(command_of(&idle), "UnlockToken", &[9, 8, 7]);
    md.result(&clear.id, "Acknowledged").await;

    // Sync is push-only and completes on the device's next check-in.
    let sync: DA = s.ppost(&ap, json!({"type":"sync"})).await;
    let sa: DA = s.pget(&format!("{ap}/{}", sync.id)).await;
    assert!(sa.completed_at.is_none());
    let delivered = wait_for_action(&s, &tk, &ap, &sync.id, |a| a.delivered_at.is_some()).await;
    assert!(delivered.failed_at.is_none());
    md.ack(true).await;
    let synced: DA = s.pget(&format!("{ap}/{}", sync.id)).await;
    assert!(synced.completed_at.is_some());

    // Without a push token the device cannot be woken, so sync fails.
    s.depot()
        .apple_device_clear_push(&t, &mac.id)
        .await
        .unwrap();
    let unreachable: DA = s.ppost(&ap, json!({"type":"sync"})).await;
    let failed = wait_for_action(&s, &tk, &ap, &unreachable.id, |a| a.failed_at.is_some()).await;
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|e| e.contains("push token")),
        "{:?}",
        failed.error
    );

    // iOS supports lost mode actions but not ClearPasscode without an unlock token.
    let (iphone, ic, ik) =
        enroll_signed_apple_device(&s, "UDID-IPHONE-ACTIONS", "iPhone", None, true).await;
    let id = DeviceSession::new(&s, "UDID-IPHONE-ACTIONS", &ic, &ik);
    id.ack(true).await;
    let ip = format!("/api/v1/tenants/{t}/devices/{}", iphone.id);
    let ia = format!("{ip}/actions");
    let detail: DD = s.pget(&ip).await;
    assert!(detail.available_actions.contains(&AK::EnableLostMode));
    assert!(!detail.available_actions.contains(&AK::ClearPasscode));
    let problem: ApiProblem = s
        .srv
        .post(&ia)
        .bearer(&tk)
        .json(&json!({"type":"clear_passcode"}))
        .error(Code::CONFLICT, "action-unsupported")
        .await
        .json();
    assert!(problem.detail.contains("unlock token"));

    let lost: DA = s.ppost(&ia, json!({"type":"enable_lost_mode","message":"Lost","phone_number":"555","footnote":"Call"})).await;
    assert!(lost.pin.is_none());
    let idle = id.idle().await;
    cmd_is(command_of(&idle), "RequestType", "EnableLostMode");
    cmd_is(command_of(&idle), "Footnote", "Call");
    id.result(&lost.id, "Acknowledged").await;

    // Delete rules: enrolled is still managed; unenrolled can be removed.
    s.srv
        .delete(&ip)
        .bearer(&tk)
        .error(Code::CONFLICT, "device-still-managed")
        .await;
    let unenroll: DA = s.ppost(&ia, json!({"type":"unenroll"})).await;
    let idle = id.idle().await;
    cmd_is(command_of(&idle), "RequestType", "RemoveProfile");
    id.result(&unenroll.id, "Acknowledged").await;
    s.srv.delete(&ip).bearer(&tk).no_content().await;
    s.srv.get(&ip).bearer(&tk).status(Code::NOT_FOUND).await;

    // An Apple device that never finished enrolling can be removed.
    let (enrolling, _, _) =
        enroll_signed_apple_device(&s, "UDID-ENROLLING-DELETE", "iPhone", None, false).await;
    let ep = format!("/api/v1/tenants/{t}/devices/{}", enrolling.id);
    s.srv.delete(&ep).bearer(&tk).no_content().await;
}

#[tokio::test]
async fn apple_device_information_records_supervision() {
    let apns = FakeHttp::start().await;
    let s = setup(apns.url().to_owned()).await;
    let t = s.tenant.id.clone();
    let (iphone, cert, key) =
        enroll_signed_apple_device(&s, "UDID-IPHONE-SUPERVISION", "iPhone", None, true).await;
    let dev = DeviceSession::new(&s, "UDID-IPHONE-SUPERVISION", &cert, &key);
    assert_eq!(iphone.supervised, None);
    let path = format!("/api/v1/tenants/{t}/devices/{}", iphone.id);
    let actions = format!("{path}/actions");
    let detail: DD = s.pget(&path).await;
    assert!(detail.facts.supervised.is_none() && detail.available_actions.contains(&AK::Sync));
    for kind in [AK::Restart, AK::Shutdown, AK::EnableLostMode] {
        assert!(!detail.available_actions.contains(&kind));
    }
    s.perror(
        &actions,
        json!({"type":"restart"}),
        Code::CONFLICT,
        "action-unsupported",
    )
    .await;

    dev.ack(true).await;
    assert_eq!(s.device(&iphone.id).await.supervised, Some(true));
    let detail: DD = s.pget(&path).await;
    assert!(
        detail.facts.supervised == Some(true) && detail.available_actions.contains(&AK::Restart)
    );
    assert!(detail.available_actions.contains(&AK::EnableLostMode));

    let _: DA = s.ppost(&actions, json!({"type":"sync"})).await;
    dev.ack(false).await;
    assert_eq!(s.device(&iphone.id).await.supervised, Some(false));
    let detail: DD = s.pget(&path).await;
    assert_eq!(detail.facts.supervised, Some(false));
    for kind in [AK::Restart, AK::EnableLostMode] {
        assert!(!detail.available_actions.contains(&kind));
    }
}
