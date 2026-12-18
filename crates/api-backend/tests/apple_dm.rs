//! Simulated Apple MDM client test against a fake APNs server.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use apple_dm_policy::{ApplePolicyKind, PolicyConditions};
use base64::Engine as _;
use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use mttx_api::Scope;
use mttx_api_backend::apple_deploy::{prepare_apple_compilation, store_apple_compilation};
use mttx_api_backend::apple_device;
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::state::ApiState;
use mttx_config_schema::{
    AppleApns, AppleConfig, AppleEnrollment, ApplePolicy, ApplePolicyContent, ConfigSecretRef,
    PolicyEntry, ResolvedConfig, TenantConfig,
};
use mttx_depot::{
    AppleDeviceFilter, AppleDeviceState, Depot, NewAppleApnsRequest, NewAppleCommand,
    NewAppleEnrollment, NewDeployment, NewSession, NewTenant,
};
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::{
    Actor, Email, SecretName, SecretRef, SessionKind, SessionPrincipal, Sha256, TenantId, Timestamp,
};
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mattrax-apple-dm-{tag}-{}-{}",
        std::process::id(),
        Timestamp::now().unix_timestamp()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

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

fn secret_name(value: &str) -> SecretName {
    SecretName::parse(value).expect("secret name")
}

async fn spawn_fake_apns() -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake apns");
    let addr = listener.local_addr().expect("addr");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let requests = Arc::clone(&captured);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let Ok(n) = socket.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    let text = String::from_utf8_lossy(&buf);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let headers = &text[..end];
                        let content_length = headers
                            .lines()
                            .find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                key.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + content_length {
                            break;
                        }
                    }
                }
                requests
                    .lock()
                    .expect("lock")
                    .push(String::from_utf8_lossy(&buf).into_owned());
                let _ = socket
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .await;
            });
        }
    });
    (format!("http://{addr}"), requests, handle)
}

struct Setup {
    state: Arc<ApiState>,
    router: ruse::Router,
    tenant: TenantId,
    token: String,
}

async fn spawn_fake_services(
    body: String,
) -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake services");
    let addr = listener.local_addr().expect("addr");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let requests = Arc::clone(&captured);
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                loop {
                    let Ok(n) = socket.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                requests
                    .lock()
                    .expect("lock")
                    .push(String::from_utf8_lossy(&buf).into_owned());
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}"), requests, handle)
}

async fn setup(apns_url: String) -> Setup {
    setup_with_services(apns_url, "http://services.test".to_owned()).await
}

async fn setup_with_services(apns_url: String, services_url: String) -> Setup {
    let dir = temp_dir("test");
    let storage: Arc<dyn Storage> =
        Arc::new(FsStorage::from_url(&format!("fs://{}", dir.join("storage").display())).unwrap());
    let depot: Arc<dyn Depot> = Arc::new(SqliteDepot::connect("sqlite::memory:").await.unwrap());
    let state = ApiState::new_with_urls(
        storage,
        depot,
        SecretCrypto::new([5u8; 32]),
        None,
        Some("http://mattrax.test".to_owned()),
        None,
        mttx_api::Registration::Disabled,
        services_url,
        apns_url,
    );
    let owner = Email::parse("owner@acme.example").unwrap();
    let tenant = TenantId::generate();
    state
        .depot
        .tenant_create(
            NewTenant {
                id: tenant.clone(),
                name: "Acme".to_owned(),
                created_at: Timestamp::now(),
            },
            &owner,
        )
        .await
        .unwrap();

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
    let cert_name = secret_name("apple-apns-cert");
    let key_name = secret_name("apple-apns-key");
    let cert_envelope = state
        .crypto
        .encrypt(&tenant, &cert_name, &apns_cert.to_pem())
        .unwrap();
    let key_envelope = state
        .crypto
        .encrypt(&tenant, &key_name, &apns_key.to_pkcs8_pem().unwrap())
        .unwrap();
    let cert_version = state
        .depot
        .secret_create(&tenant, &cert_name, &cert_envelope)
        .await
        .unwrap();
    let key_version = state
        .depot
        .secret_create(&tenant, &key_name, &key_envelope)
        .await
        .unwrap();
    let cert_ref = SecretRef {
        name: cert_name.clone(),
        version: cert_version.version,
    };
    let key_ref = SecretRef {
        name: key_name.clone(),
        version: key_version.version,
    };

    let config = ResolvedConfig {
        tenant: TenantConfig {
            id: Some(tenant.clone()),
            server: Some("http://mattrax.test".to_owned()),
            name: "Acme".to_owned(),
            icon: None,
            domain: None,
            support: None,
            ci: None,
            sso: None,
            android: None,
            apple: Some(AppleConfig {
                enrollment: Some(AppleEnrollment {
                    code: None,
                    max_devices: None,
                    asset_tag: None,
                }),
                apns: Some(AppleApns {
                    apple_id: "it@acme.example".to_owned(),
                    certificate: ConfigSecretRef {
                        name: cert_ref.name.clone(),
                        version: cert_ref.version,
                    },
                    private_key: ConfigSecretRef {
                        name: key_ref.name.clone(),
                        version: key_ref.version,
                    },
                }),
            }),
        },
        accounts: vec![mttx_config_schema::ConfigAccount {
            name: None,
            email: mttx_config_schema::Text::Plain("owner@acme.example".to_owned()),
        }],
        policies: vec![PolicyEntry::Apple(ApplePolicy {
            source: "policies/apple/wifi.mobileconfig".to_owned(),
            kind: ApplePolicyKind::Profile,
            raw: false,
            conditions: Some(PolicyConditions {
                os: Some(apple_dm_policy::Os::Macos),
                os_version: Some(">= 17".to_owned()),
            }),
            content: ApplePolicyContent::from_bytes(profile_plist()),
        })],
    };
    let config_bytes = serde_json::to_vec(&config).unwrap();
    let config_sha = Sha256::from_bytes(&config_bytes);
    state
        .storage
        .put(
            &mttx_api_backend::state::config_key(&tenant, &config_sha),
            &config_bytes,
        )
        .await
        .unwrap();
    let prepared = prepare_apple_compilation(&state, &tenant, &config, "http://mattrax.test")
        .await
        .expect("compile apple policies");
    let actor = Actor::Account {
        email: owner.clone(),
    };
    let created = state
        .depot
        .deployment_create(
            &tenant,
            NewDeployment {
                config: config_sha,
                message: Some("apple test".to_owned()),
                secrets: vec![cert_ref, key_ref],
                files: Vec::new(),
                accounts: vec![owner],
                warnings: vec![],
            },
            &actor,
        )
        .await
        .unwrap();
    let version = match created {
        mttx_depot::DeploymentCreate::Created(deployment) => deployment.version,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    store_apple_compilation(&state, &tenant, version, &prepared)
        .await
        .unwrap();
    state
        .depot
        .deployment_approve(&tenant, version, true, &actor)
        .await
        .unwrap();

    let token = format!("aple_test_{}", ulid::Ulid::generate());
    let enrollment_id = format!("aen_{}", ulid::Ulid::generate());
    state
        .depot
        .apple_enrollment_create(NewAppleEnrollment {
            id: enrollment_id.clone(),
            tenant_id: tenant.clone(),
            token_sha256: mttx_api_backend::crypto::hash_secret(&token),
            expires_at: now.add_minutes(60),
            max_devices: None,
            created_at: now,
        })
        .await
        .unwrap();

    let mut router = mttx_api_backend::router(Arc::clone(&state));
    for endpoint in apple_device::routes(Arc::clone(&state)) {
        router = router.with(endpoint);
    }
    Setup {
        state,
        router,
        tenant,
        token,
    }
}

async fn issue_access_token(state: &ApiState, email: &Email, scopes: &str) -> String {
    let session_id = mttx_domain::SessionId::generate();
    let token_id = mttx_domain::TokenId::generate();
    let secret = format!("test-secret-{}", ulid::Ulid::generate());
    let access_token = mttx_api_backend::crypto::format_token(
        mttx_api_backend::crypto::TokenPrefix::Access,
        &token_id,
        &secret,
    );
    let now = Timestamp::now();
    state
        .depot
        .session_create(NewSession {
            email: email.clone(),
            session_id,
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: scopes.to_owned(),
            idp: None,
            refresh_id: None,
            refresh_secret_sha256: None,
            access_id: Some(token_id),
            access_secret_sha256: Some(mttx_api_backend::crypto::hash_secret(&secret)),
            created_at: now,
            session_expires_at: now.add_days(1),
            access_expires_at: Some(now.add_minutes(60)),
        })
        .await
        .unwrap();
    access_token
}

async fn call(
    router: &ruse::Router,
    method: Method,
    path: &str,
    headers: HeaderMap,
    body: Vec<u8>,
) -> (StatusCode, HeaderMap, Bytes) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("http://mattrax.test{path}"));
    for (name, value) in &headers {
        builder = builder.header(name, value);
    }
    let request = builder
        .body(http_body_util::Full::new(Bytes::from(body)))
        .unwrap();
    let response = router.handle(request).await;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.expect("collect body");
    (status, headers, body)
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

fn mdm_headers(signature: Option<&[u8]>, content_type: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        content_type.parse().expect("content type"),
    );
    if let Some(signature) = signature {
        headers.insert(
            "mdm-signature",
            base64::engine::general_purpose::STANDARD
                .encode(signature)
                .parse()
                .expect("signature header"),
        );
    }
    headers
}

fn signed_mdm_headers(
    body: &[u8],
    cert: &apple_certs::Certificate,
    key: &apple_certs::PrivateKey,
    content_type: &str,
) -> HeaderMap {
    let signature = apple_certs::cms_sign_with_attributes(body, cert, key, &[], false)
        .expect("sign mdm request");
    mdm_headers(Some(&signature), content_type)
}

#[tokio::test]
async fn simulated_apple_client_flow() {
    let (apns_url, apns_requests, _apns_handle) = spawn_fake_apns().await;
    let setup = setup(apns_url).await;
    let router = &setup.router;
    let tenant = setup.tenant.clone();

    // 1. Enrollment page and signed profile.
    let (status, _, body) = call(
        router,
        Method::GET,
        &format!("/enroll/apple/{}", setup.token),
        HeaderMap::new(),
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("Download enrollment profile"));

    let (status, headers, profile_cms) = call(
        router,
        Method::GET,
        &format!("/enroll/apple/{}/profile", setup.token),
        HeaderMap::new(),
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(http::header::CONTENT_TYPE).unwrap(),
        "application/x-apple-aspen-config"
    );
    let parsed_profile = apple_certs::cms_parse_signed_data(&profile_cms).expect("parse profile");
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
        .state
        .depot
        .apple_ca_current(&tenant)
        .await
        .unwrap()
        .expect("tenant ca");
    let ca_cert = apple_certs::Certificate::from_pem(&ca_record.cert_pem).unwrap();
    assert!(signer.verify_signed_by(&ca_cert).is_ok());

    // 2. SCEP GetCACert + PKIOperation with the one-time challenge.
    let (status, _, ca_body) = call(
        router,
        Method::GET,
        &format!("{scep_path}?operation=GetCACert"),
        HeaderMap::new(),
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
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
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        "application/x-pki-message".parse().unwrap(),
    );
    let (status, _, scep_response) = call(
        router,
        Method::POST,
        &format!("{scep_path}?operation=PKIOperation"),
        headers.clone(),
        scep_request.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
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
    let (_, _, reused) = call(
        router,
        Method::POST,
        &format!("{scep_path}?operation=PKIOperation"),
        headers,
        scep_request,
    )
    .await;
    let reused = apple_certs::cms_parse_signed_data(&reused).expect("parse failure");
    assert_eq!(
        attr_string(&reused.attributes, &scep::OID_SCEP_PKI_STATUS).as_deref(),
        Some("2")
    );

    // 3. Authenticate.
    let checkin_type = "application/x-apple-aspen-mdm-checkin";
    let authenticate = plist_body(&checkin_value(vec![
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
    ]));
    let authenticate_headers =
        signed_mdm_headers(&authenticate, &issued_cert, &device_key, checkin_type);
    let (status, _, _) = call(
        router,
        Method::POST,
        "/mdm/apple/mdm",
        authenticate_headers,
        authenticate,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page = setup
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
    let token_update = plist_body(&checkin_value(vec![
        ("MessageType", string("TokenUpdate")),
        ("UDID", string("UDID-1")),
        ("Topic", string("com.apple.mgmt.test")),
        ("Token", plist::Value::Data(vec![1u8, 2, 3, 4])),
        ("PushMagic", string("magic-1")),
    ]));
    let token_headers = signed_mdm_headers(&token_update, &issued_cert, &device_key, checkin_type);
    let (status, _, _) = call(
        router,
        Method::POST,
        "/mdm/apple/mdm",
        token_headers,
        token_update,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let device = setup
        .state
        .depot
        .apple_device_get(&tenant, &device.id)
        .await
        .unwrap()
        .expect("device");
    assert_eq!(device.state, AppleDeviceState::Enrolled);
    assert_eq!(device.push_magic.as_deref(), Some("magic-1"));
    let mut saw_push = false;
    for _ in 0..60 {
        if !apns_requests.lock().unwrap().is_empty() {
            saw_push = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(saw_push, "expected a push to fake APNs");
    let push = apns_requests.lock().unwrap()[0].clone();
    assert!(push.contains("POST /3/device/01020304"));
    assert!(push.contains("{\"mdm\":\"magic-1\"}"));

    // 5. DDM tokens/declaration-items before the condition matches.
    let dm_tokens = plist_body(&checkin_value(vec![
        ("MessageType", string("DeclarativeManagement")),
        ("UDID", string("UDID-1")),
        ("Endpoint", string("tokens")),
    ]));
    let headers = signed_mdm_headers(&dm_tokens, &issued_cert, &device_key, checkin_type);
    let (status, _, body) = call(router, Method::POST, "/mdm/apple/mdm", headers, dm_tokens).await;
    assert_eq!(status, StatusCode::OK);
    let tokens1: apple_dm_protocol::TokensResponse =
        serde_json::from_slice(&body).expect("tokens json");
    let token1 = tokens1.sync_tokens.declarations_token;

    let dm_items = plist_body(&checkin_value(vec![
        ("MessageType", string("DeclarativeManagement")),
        ("UDID", string("UDID-1")),
        ("Endpoint", string("declaration-items")),
    ]));
    let headers = signed_mdm_headers(&dm_items, &issued_cert, &device_key, checkin_type);
    let (status, _, body) = call(router, Method::POST, "/mdm/apple/mdm", headers, dm_items).await;
    assert_eq!(status, StatusCode::OK);
    let items1: apple_dm_protocol::DeclarationItemsResponse =
        serde_json::from_slice(&body).expect("items json");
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
    let dm_status = plist_body(&checkin_value(vec![
        ("MessageType", string("DeclarativeManagement")),
        ("UDID", string("UDID-1")),
        ("Endpoint", string("status")),
        (
            "Data",
            plist::Value::Data(serde_json::to_vec(&status_report).unwrap()),
        ),
    ]));
    let headers = signed_mdm_headers(&dm_status, &issued_cert, &device_key, checkin_type);
    let (status, _, _) = call(router, Method::POST, "/mdm/apple/mdm", headers, dm_status).await;
    assert_eq!(status, StatusCode::OK);

    let dm_tokens = plist_body(&checkin_value(vec![
        ("MessageType", string("DeclarativeManagement")),
        ("UDID", string("UDID-1")),
        ("Endpoint", string("tokens")),
    ]));
    let headers = signed_mdm_headers(&dm_tokens, &issued_cert, &device_key, checkin_type);
    let (status, _, body) = call(router, Method::POST, "/mdm/apple/mdm", headers, dm_tokens).await;
    assert_eq!(status, StatusCode::OK);
    let tokens2: apple_dm_protocol::TokensResponse =
        serde_json::from_slice(&body).expect("tokens json");
    let token2 = tokens2.sync_tokens.declarations_token;
    assert_ne!(
        token1, token2,
        "manifest token should change when facts change"
    );

    let dm_items = plist_body(&checkin_value(vec![
        ("MessageType", string("DeclarativeManagement")),
        ("UDID", string("UDID-1")),
        ("Endpoint", string("declaration-items")),
    ]));
    let headers = signed_mdm_headers(&dm_items, &issued_cert, &device_key, checkin_type);
    let (status, _, body) = call(router, Method::POST, "/mdm/apple/mdm", headers, dm_items).await;
    assert_eq!(status, StatusCode::OK);
    let items2: apple_dm_protocol::DeclarationItemsResponse =
        serde_json::from_slice(&body).expect("items json");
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
    let dm_decl = plist_body(&checkin_value(vec![
        ("MessageType", string("DeclarativeManagement")),
        ("UDID", string("UDID-1")),
        ("Endpoint", string(&declaration_path)),
    ]));
    let headers = signed_mdm_headers(&dm_decl, &issued_cert, &device_key, checkin_type);
    let (status, _, body) = call(router, Method::POST, "/mdm/apple/mdm", headers, dm_decl).await;
    assert_eq!(status, StatusCode::OK);
    let declaration: apple_dm_protocol::DeclarationResponse =
        serde_json::from_slice(&body).expect("declaration json");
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
    let (status, _, _) = call(
        router,
        Method::GET,
        &asset_path,
        HeaderMap::new(),
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let asset_headers =
        signed_mdm_headers(&[], &issued_cert, &device_key, "application/octet-stream");
    let (status, headers, asset_body) =
        call(router, Method::GET, &asset_path, asset_headers, Vec::new()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(http::header::CONTENT_TYPE).unwrap(),
        "application/x-apple-aspen-config"
    );
    let asset_parsed = apple_certs::cms_parse_signed_data(&asset_body).expect("asset cms");
    assert_eq!(
        asset_parsed.content.as_deref(),
        Some(profile_plist().as_slice())
    );

    // 8. Queued unenroll command is delivered once and completes the device.
    let command_id = format!("acmd_{}", ulid::Ulid::generate());
    setup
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
    let idle = plist_body(&checkin_value(vec![
        ("Status", string("Idle")),
        ("UDID", string("UDID-1")),
    ]));
    let headers = signed_mdm_headers(&idle, &issued_cert, &device_key, "application/xml");
    let (status, _, body) = call(router, Method::POST, "/mdm/apple/mdm", headers, idle).await;
    assert_eq!(status, StatusCode::OK);
    let command_value: plist::Value = plist::from_bytes(&body).expect("command plist");
    let dict = command_value.as_dictionary().unwrap();
    assert_eq!(
        dict.get("CommandUUID").and_then(|v| v.as_string()),
        Some(command_id.as_str())
    );
    assert_eq!(
        dict.get("Command")
            .and_then(|v| v.as_dictionary())
            .and_then(|command| command.get("RequestType"))
            .and_then(|v| v.as_string()),
        Some("RemoveProfile")
    );
    let result = plist_body(&checkin_value(vec![
        ("UDID", string("UDID-1")),
        ("CommandUUID", string(&command_id)),
        ("Status", string("Acknowledged")),
    ]));
    let headers = signed_mdm_headers(&result, &issued_cert, &device_key, "application/xml");
    let (status, _, _) = call(
        router,
        Method::POST,
        "/mdm/apple/mdm",
        headers,
        result.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Recording the result twice is safe.
    let headers = signed_mdm_headers(&result, &issued_cert, &device_key, "application/xml");
    let (status, _, _) = call(router, Method::POST, "/mdm/apple/mdm", headers, result).await;
    assert_eq!(status, StatusCode::OK);
    let device = setup
        .state
        .depot
        .apple_device_get(&tenant, &device.id)
        .await
        .unwrap()
        .expect("device");
    assert_eq!(device.state, AppleDeviceState::Unenrolled);
    // Command is delivered only once.
    let idle = plist_body(&checkin_value(vec![
        ("Status", string("Idle")),
        ("UDID", string("UDID-1")),
    ]));
    let headers = signed_mdm_headers(&idle, &issued_cert, &device_key, "application/xml");
    let (_, _, body) = call(router, Method::POST, "/mdm/apple/mdm", headers, idle).await;
    let value: plist::Value = plist::from_bytes(&body).expect("command plist");
    assert_ne!(
        value
            .as_dictionary()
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
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push(len as u8);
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
    let (apns_url, _apns_requests, _apns_handle) = spawn_fake_apns().await;
    let setup = setup(apns_url).await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let now = Timestamp::now();
    let device = setup
        .state
        .depot
        .apple_device_authenticate(mttx_depot::AppleAuthenticateInput {
            tenant_id: setup.tenant.clone(),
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
    let token = issue_access_token(&setup.state, &owner, "devices:read devices:manage").await;
    let mut headers = HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
    headers.insert("content-type", "application/json".parse().unwrap());
    let actions_path = format!("/tenants/{}/devices/{}/actions", setup.tenant, device.id);

    let (status, _, body) = call(
        &setup.router,
        Method::POST,
        &actions_path,
        headers.clone(),
        br#"{"type":"wipe"}"#.to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "action-unsupported");

    let (status, _, body) = call(
        &setup.router,
        Method::POST,
        &actions_path,
        headers.clone(),
        br#"{"type":"unenroll"}"#.to_vec(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let action: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert_eq!(action.action_type, mttx_api::DeviceActionType::Unenroll);
    assert!(action.requested_at.is_some());
    assert!(action.delivered_at.is_none());

    let (status, _, body) = call(
        &setup.router,
        Method::GET,
        &format!("/tenants/{}/devices/{}", setup.tenant, device.id),
        headers.clone(),
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let detail: mttx_api::DeviceDetail = serde_json::from_slice(&body).unwrap();
    assert_eq!(detail.summary.actions.len(), 1);
    assert_eq!(detail.summary.actions[0].id, action.id);

    let action_path = format!("{actions_path}/{}", action.id);
    let (status, _, body) = call(
        &setup.router,
        Method::DELETE,
        &action_path,
        headers.clone(),
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "action-not-cancellable");

    setup
        .state
        .depot
        .apple_command_next(&setup.tenant, &device.id, now.add_seconds(1))
        .await
        .unwrap()
        .expect("delivered command");
    let (status, _, body) = call(
        &setup.router,
        Method::DELETE,
        &action_path,
        headers,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "action-already-delivered");
}

#[tokio::test]
async fn admin_enrollment_creates_apple_link_from_config() {
    let apns = spawn_fake_apns().await;
    let setup = setup(apns.0).await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let session_id = mttx_domain::SessionId::generate();
    let token_id = mttx_domain::TokenId::generate();
    let secret = "apple-enrollment-test-secret";
    let access_token = mttx_api_backend::crypto::format_token(
        mttx_api_backend::crypto::TokenPrefix::Access,
        &token_id,
        secret,
    );
    let now = Timestamp::now();
    setup
        .state
        .depot
        .session_create(NewSession {
            email: owner,
            session_id,
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: mttx_api::EnrollmentsCreate::NAME.to_owned(),
            idp: None,
            refresh_id: None,
            refresh_secret_sha256: None,
            access_id: Some(token_id),
            access_secret_sha256: Some(mttx_api_backend::crypto::hash_secret(secret)),
            created_at: now,
            session_expires_at: now.add_days(1),
            access_expires_at: Some(now.add_minutes(60)),
        })
        .await
        .unwrap();
    let request = http::Request::builder()
        .method(Method::POST)
        .uri(format!(
            "http://mattrax.test/tenants/{}/enrollments",
            setup.tenant
        ))
        .header("authorization", format!("Bearer {access_token}"))
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(Bytes::from_static(
            br#"{"platform":"apple","expires_in_seconds":3600}"#,
        )))
        .unwrap();
    let response = setup.router.handle(request).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let created: mttx_api::EnrollmentCreated = serde_json::from_slice(&body).unwrap();
    assert_eq!(created.platform, mttx_api::DevicePlatform::Apple);
    assert!(created.token.starts_with("aple_"));
    assert!(created.url.contains("/enroll/apple/"));
    assert!(created.android.is_none());
    let apple = created.apple.expect("apple details");
    assert!(apple.profile_url.ends_with("/profile"));
    assert!(!apple.code_required);
    assert_eq!(apple.max_devices, None);
    assert!(created.expires_at > now);
}

#[tokio::test]
async fn apple_apns_status_polls_signing_service() {
    let (apns_url, _apns_requests, _apns_handle) = spawn_fake_apns().await;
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
    let (services_url, services_requests, _services_handle) =
        spawn_fake_services(serde_json::to_string(&response).unwrap()).await;
    let setup = setup_with_services(apns_url, services_url).await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let now = Timestamp::now();
    setup
        .state
        .depot
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-apns-test".to_owned(),
            tenant_id: setup.tenant.clone(),
            apple_id: "it@acme.example".to_owned(),
            certificate_secret_name: secret_name("apple-apns-cert"),
            private_key_secret_name: secret_name("apple-apns-key"),
            encrypted_key: "encrypted-key".to_owned(),
            csr_der: vec![0x30, 0x82, 0x01],
            link_id: "link-test".to_owned(),
            poll_token: "poll-test".to_owned(),
            verification_url: "https://services.test/link/link-test".to_owned(),
            created_at: now,
        })
        .await
        .unwrap();
    let status_path = format!("/tenants/{}/apple/apns", setup.tenant);

    let devices_token = issue_access_token(&setup.state, &owner, "devices:read").await;
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        format!("Bearer {devices_token}").parse().unwrap(),
    );
    let (status, _, body) = call(
        &setup.router,
        Method::GET,
        &status_path,
        headers,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "insufficient-scope");

    let manage_token =
        issue_access_token(&setup.state, &owner, "devices:read devices:manage").await;
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        format!("Bearer {manage_token}").parse().unwrap(),
    );
    headers.insert("content-type", "application/json".parse().unwrap());
    for (path, payload) in [
        (
            format!("/tenants/{}/apple/apns/requests", setup.tenant),
            r#"{"apple_id":"it@acme.example"}"#,
        ),
        (
            format!("/tenants/{}/apple/apns/import", setup.tenant),
            r#"{"certificate":"certificate"}"#,
        ),
    ] {
        let (status, _, body) = call(
            &setup.router,
            Method::POST,
            &path,
            headers.clone(),
            payload.as_bytes().to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
        assert_eq!(problem.code, "insufficient-scope");
    }
    assert!(services_requests.lock().unwrap().is_empty());

    let secrets_token = issue_access_token(&setup.state, &owner, "secrets:read").await;
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        format!("Bearer {secrets_token}").parse().unwrap(),
    );
    let (status, _, body) = call(
        &setup.router,
        Method::GET,
        &status_path,
        headers,
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let status: mttx_api::AppleApnsStatus = serde_json::from_slice(&body).unwrap();
    let pending = status.pending.expect("pending request");
    assert_eq!(pending.id, "apple-apns-test");
    assert_eq!(pending.state, mttx_api::AppleApnsRequestState::Signed);
    assert_eq!(pending.plist, Some(encoded_plist));
    assert_eq!(pending.error, None);
    {
        let requests = services_requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0]
                .starts_with("GET /v1/apns/links/link-test?poll_token=poll-test HTTP/1.1\r\n"),
            "unexpected services request: {}",
            requests[0]
        );
    }
    let record = setup
        .state
        .depot
        .apple_apns_request_get(&setup.tenant, "apple-apns-test")
        .await
        .unwrap()
        .expect("stored APNs request");
    assert_eq!(record.state, "signed");
    assert_eq!(record.plist, Some(plist_bytes));
}
