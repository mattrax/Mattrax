mod common;

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use http::StatusCode;
use mttx_api::Registration;
use mttx_api_backend::crypto;
use mttx_api_backend::state::config_key;
use mttx_config_schema::{
    AppleApns, AppleConfig, AppleEnrollment, ConfigSecretRef, ResolvedConfig, TenantConfig, Text,
};
use mttx_depot::{DeploymentApprove, DeploymentCreate, NewDeployment};
use mttx_domain::{Actor, Email, SecretName, SecretRef, Sha256, TenantId};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use common::*;

const SCOPES: &str = "tenants:read tenants:write devices:read devices:manage enrollments:create secrets:read secrets:write";

struct FakeServicesState {
    fail_create: bool,
    fail_poll: bool,
    link_status: Value,
    create_requests: Vec<Value>,
    poll_paths: Vec<String>,
}

struct FakeServices {
    url: String,
    state: Arc<Mutex<FakeServicesState>>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for FakeServices {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_fake_services() -> FakeServices {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake services");
    let addr = listener.local_addr().expect("services addr");
    let state = Arc::new(Mutex::new(FakeServicesState {
        fail_create: false,
        fail_poll: false,
        link_status: json!({
            "id": "link-1",
            "state": "pending",
            "tenant_name": "Apple Tenant",
            "server_origin": "http://mattrax.test",
            "csr_fingerprint": "fingerprint",
            "verified_email": null,
            "expires_at": 1_800_000_000,
            "plist": null
        }),
        create_requests: Vec::new(),
        poll_paths: Vec::new(),
    }));
    let captured = Arc::clone(&state);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let state = Arc::clone(&captured);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut content_length = 0usize;
                let mut header_end = None;
                loop {
                    let Ok(n) = socket.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        content_length = headers
                            .lines()
                            .find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                key.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + content_length
                    {
                        break;
                    }
                }
                let end = header_end.unwrap_or(buf.len());
                let headers = String::from_utf8_lossy(&buf[..end]);
                let mut lines = headers.lines();
                let request_line = lines.next().unwrap_or_default();
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or_default();
                let path = parts.next().unwrap_or_default().to_owned();
                let body = String::from_utf8_lossy(&buf[end..]).into_owned();

                let (status, response) = {
                    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                    if method == "POST" && path == "/v1/apns/links" {
                        let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                        state.create_requests.push(value);
                        if state.fail_create {
                            (
                                500,
                                json!({ "code": "internal", "message": "create failed" }),
                            )
                        } else {
                            (
                                200,
                                json!({
                                    "link_id": "link-1",
                                    "poll_token": "poll-1",
                                    "verification_url": "https://services.test/verify/link-1",
                                    "expires_at": 1_800_000_000
                                }),
                            )
                        }
                    } else if method == "GET" && path.starts_with("/v1/apns/links/link-1") {
                        state.poll_paths.push(path.clone());
                        if state.fail_poll {
                            (500, json!({ "code": "internal", "message": "poll failed" }))
                        } else {
                            (200, state.link_status.clone())
                        }
                    } else {
                        (404, json!({ "code": "not-found", "message": path }))
                    }
                };
                let body = response.to_string();
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    FakeServices {
        url: format!("http://{addr}"),
        state,
        handle,
    }
}

async fn create_tenant(app: &TestApp, token: &str) -> String {
    let (status, _, body) = post_json(
        app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {token}"))],
        json!({ "name": "Apple Tenant", "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    json(&body)["tenant"]["id"]
        .as_str()
        .expect("tenant id")
        .to_owned()
}

fn fake_apns_material(not_after_days: i64) -> (apple_certs::Certificate, String) {
    let key = apple_certs::PrivateKey::generate_rsa_2048().expect("generate APNs key");
    let now = fixed_time().unix_timestamp();
    let cert = apple_certs::Certificate::self_signed_with_uid(
        &key,
        "Fake APNs",
        "com.apple.mgmt.test",
        now - 60,
        now + not_after_days * 24 * 60 * 60,
    )
    .expect("self-signed APNs cert");
    let key_pem = key.to_pkcs8_pem().expect("pkcs8 PEM");
    (cert, key_pem)
}

async fn put_secret(app: &TestApp, auth: &str, tenant: &str, name: &str, value: &str) -> u32 {
    let (status, _, body) = send(
        app,
        "PUT",
        &format!("/api/v1/tenants/{tenant}/secrets/{name}"),
        &[
            ("authorization", auth),
            ("content-type", "application/json"),
        ],
        Some(json!({ "value": value }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    json(&body)["version"].as_u64().expect("secret version") as u32
}

async fn seed_active_apple_deployment(
    app: &TestApp,
    tenant: &TenantId,
    owner: &Email,
    cert_ref: SecretRef,
    key_ref: SecretRef,
    enrollment: Option<AppleEnrollment>,
) -> ResolvedConfig {
    let config = ResolvedConfig {
        tenant: TenantConfig {
            id: Some(tenant.clone()),
            server: Some("http://mattrax.test".to_owned()),
            name: "Apple Tenant".to_owned(),
            icon: None,
            domain: None,
            support: None,
            ci: None,
            sso: None,
            apple: Some(AppleConfig {
                enrollment,
                apns: Some(AppleApns {
                    apple_id: "it@example.test".to_owned(),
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
        accounts: Vec::new(),
        policies: Vec::new(),
    };
    let bytes = serde_json::to_vec(&config).expect("serialize config");
    let sha = Sha256::from_bytes(&bytes);
    app.state
        .storage
        .put(&config_key(tenant, &sha), &bytes)
        .await
        .expect("store config");
    let actor = Actor::Account {
        email: owner.clone(),
    };
    let created = app
        .state
        .depot
        .deployment_create(
            tenant,
            NewDeployment {
                config: sha,
                message: Some("apple config".to_owned()),
                secrets: vec![cert_ref, key_ref],
                files: Vec::new(),
                accounts: vec![owner.clone()],
            },
            &actor,
        )
        .await
        .expect("create deployment");
    let version = match created {
        DeploymentCreate::Created(deployment) => deployment.version,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    match app
        .state
        .depot
        .deployment_approve(tenant, version, true, &actor)
        .await
        .expect("approve deployment")
    {
        DeploymentApprove::Approved(_) => {}
        other => panic!("unexpected approval outcome: {other:?}"),
    }
    config
}

#[tokio::test]
async fn apple_apns_requests_polling_import_validation_and_status() {
    let services = spawn_fake_services().await;
    let app = setup_with_urls(
        Registration::Open,
        None,
        false,
        fixed_time(),
        services.url.clone(),
        "http://127.0.0.1:1".to_owned(),
    )
    .await;
    let alice = insert_access_token(&app, "alice@example.com", SCOPES).await;
    let bob = insert_access_token(&app, "bob@example.com", SCOPES).await;
    let tenant_text = create_tenant(&app, &alice).await;
    let tenant = TenantId::parse(&tenant_text).unwrap();
    let auth = format!("Bearer {alice}");
    let bob_auth = format!("Bearer {bob}");

    // Starting a request calls the signing service and persists encrypted key material.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests"),
        &[("authorization", &auth)],
        json!({ "apple_id": "it@example.test" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let started = json(&body);
    let request_id = started["id"].as_str().expect("request id").to_owned();
    assert!(request_id.starts_with("aar_"));
    assert_eq!(
        started["verification_url"],
        "https://services.test/verify/link-1"
    );
    assert_eq!(
        started["csr_fingerprint"]
            .as_str()
            .expect("fingerprint")
            .len(),
        64
    );
    {
        let state = services.state.lock().unwrap();
        assert_eq!(state.create_requests.len(), 1);
        let request = &state.create_requests[0];
        assert_eq!(request["tenant_name"], "Apple Tenant");
        assert_eq!(request["server_origin"], "http://mattrax.test");
        let csr = base64::engine::general_purpose::STANDARD
            .decode(request["csr_der"].as_str().expect("csr der"))
            .expect("base64 CSR");
        assert!(!csr.is_empty());
    }
    let record = app
        .state
        .depot
        .apple_apns_request_get(&tenant, &request_id)
        .await
        .unwrap()
        .expect("stored request");
    assert_eq!(record.state, "pending");
    assert_eq!(record.link_id, "link-1");
    assert_eq!(record.poll_token, "poll-1");
    assert_eq!(record.certificate_secret_name.as_str(), "apple-apns-cert");
    assert_eq!(record.private_key_secret_name.as_str(), "apple-apns-key");
    assert!(!record.encrypted_key.contains("BEGIN PRIVATE KEY"));
    assert!(
        app.state
            .crypto
            .decrypt_bytes(
                &format!("mattrax apple apns request {tenant} {request_id}"),
                &record.encrypted_key
            )
            .unwrap()
            .starts_with(b"-----BEGIN PRIVATE KEY-----")
    );

    // Other owners cannot see or start APNs requests in this tenant.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests/{request_id}"),
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests"),
        &[("authorization", &bob_auth)],
        json!({ "apple_id": "it@example.test" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Polling a pending request queries the service with its token.
    let request_path = format!("/api/v1/tenants/{tenant_text}/apple/apns/requests/{request_id}");
    let (status, _, body) = get_headers(&app, &request_path, &[("authorization", &auth)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let pending = json(&body);
    assert_eq!(pending["state"], "pending");
    assert_eq!(pending["plist"], Value::Null);
    assert_eq!(
        services.state.lock().unwrap().poll_paths,
        vec!["/v1/apns/links/link-1?poll_token=poll-1".to_owned()]
    );

    // A signed response stores and returns the base64 plist once.
    let plist_bytes = b"<plist>signed certificate</plist>".to_vec();
    let plist_b64 = base64::engine::general_purpose::STANDARD.encode(&plist_bytes);
    services.state.lock().unwrap().link_status = json!({
        "id": "link-1",
        "state": "signed",
        "tenant_name": "Apple Tenant",
        "server_origin": "http://mattrax.test",
        "csr_fingerprint": "fingerprint",
        "verified_email": "it@example.test",
        "expires_at": 1_800_000_000,
        "plist": plist_b64
    });
    let (status, _, body) = get_headers(&app, &request_path, &[("authorization", &auth)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let signed = json(&body);
    assert_eq!(signed["state"], "signed");
    assert_eq!(signed["plist"], plist_b64);
    let record = app
        .state
        .depot
        .apple_apns_request_get(&tenant, &request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, "signed");
    assert_eq!(record.plist, Some(plist_bytes));
    // Signed requests are no longer polled on subsequent reads.
    let polls = services.state.lock().unwrap().poll_paths.len();
    let (status, _, body) = get_headers(&app, &request_path, &[("authorization", &auth)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["plist"], plist_b64);
    assert_eq!(services.state.lock().unwrap().poll_paths.len(), polls);

    // Expired/denied signing links update the stored state without a plist.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests"),
        &[("authorization", &auth)],
        json!({ "apple_id": "it@example.test" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let expired_id = json(&body)["id"].as_str().unwrap().to_owned();
    services.state.lock().unwrap().link_status = json!({
        "id": "link-1",
        "state": "expired",
        "tenant_name": "Apple Tenant",
        "server_origin": "http://mattrax.test",
        "csr_fingerprint": "fingerprint",
        "verified_email": null,
        "expires_at": 1_800_000_000,
        "plist": null
    });
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests/{expired_id}"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["state"], "expired");
    assert_eq!(json(&body)["plist"], Value::Null);

    // Polling failures return 502 and leave the request pending for retry.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests"),
        &[("authorization", &auth)],
        json!({ "apple_id": "it@example.test" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let failing_id = json(&body)["id"].as_str().unwrap().to_owned();
    services.state.lock().unwrap().fail_poll = true;
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests/{failing_id}"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(json(&body)["code"], "services-unavailable");
    services.state.lock().unwrap().fail_poll = false;
    let record = app
        .state
        .depot
        .apple_apns_request_get(&tenant, &failing_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, "pending");
    app.state
        .depot
        .apple_apns_request_delete(&tenant, &failing_id)
        .await
        .unwrap();

    // Missing request ids are 404 and service failures return 502.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests/aar_missing"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(json(&body)["code"], "request-not-found");

    services.state.lock().unwrap().fail_create = true;
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/requests"),
        &[("authorization", &auth)],
        json!({ "apple_id": "it@example.test" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(json(&body)["code"], "services-unavailable");
    services.state.lock().unwrap().fail_create = false;

    // Import rejects malformed and non-matching certificates.
    let (import_cert, _) = fake_apns_material(365);
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/import"),
        &[("authorization", &auth)],
        json!({ "certificate": "not a certificate" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(json(&body)["code"], "invalid-certificate");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/import"),
        &[("authorization", &auth)],
        json!({ "certificate": import_cert.to_pem() }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(json(&body)["code"], "invalid-certificate");
    assert!(body.contains("private key does not match"), "{body}");

    // With no pending request the import endpoint reports a conflict.
    app.state
        .depot
        .apple_apns_request_delete(&tenant, &request_id)
        .await
        .unwrap();
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns/import"),
        &[("authorization", &auth)],
        json!({ "certificate": import_cert.to_pem() }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "no-apns-request");

    // Seeding an active deployment with matching secrets makes status report
    // the active certificate and expiry warning; a history entry that differs
    // from the active reference triggers an additional warning.
    let (active_cert, active_key) = fake_apns_material(10);
    let cert_name = SecretName::parse("apple-apns-cert").unwrap();
    let key_name = SecretName::parse("apple-apns-key").unwrap();
    let cert_version = put_secret(
        &app,
        &auth,
        &tenant_text,
        "apple-apns-cert",
        &active_cert.to_pem(),
    )
    .await;
    let key_version = put_secret(&app, &auth, &tenant_text, "apple-apns-key", &active_key).await;
    let cert_ref = SecretRef {
        name: cert_name.clone(),
        version: cert_version,
    };
    let key_ref = SecretRef {
        name: key_name.clone(),
        version: key_version,
    };
    let config = seed_active_apple_deployment(
        &app,
        &tenant,
        &Email::parse("alice@example.com").unwrap(),
        cert_ref.clone(),
        key_ref.clone(),
        None,
    )
    .await;
    assert_eq!(
        config
            .tenant
            .apple
            .as_ref()
            .unwrap()
            .apns
            .as_ref()
            .unwrap()
            .certificate
            .version,
        cert_version
    );
    let now = fixed_time();
    app.state
        .depot
        .apple_apns_request_create(mttx_depot::NewAppleApnsRequest {
            id: "aar_history".to_owned(),
            tenant_id: tenant.clone(),
            apple_id: "it@example.test".to_owned(),
            certificate_secret_name: SecretName::parse("old-apns-cert").unwrap(),
            private_key_secret_name: SecretName::parse("old-apns-key").unwrap(),
            encrypted_key: "unused".to_owned(),
            csr_der: Vec::new(),
            link_id: "old-link".to_owned(),
            poll_token: "old-poll".to_owned(),
            verification_url: "https://services.test/old".to_owned(),
            created_at: now.add_seconds(1),
        })
        .await
        .unwrap();
    app.state
        .depot
        .apple_apns_request_complete(
            &tenant,
            "aar_history",
            "com.apple.mgmt.old",
            "old-fingerprint",
            now.add_seconds(1),
            now.add_days(365),
            1,
            1,
            now.add_seconds(1),
        )
        .await
        .unwrap();

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/apple/apns"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let apns = json(&body);
    assert_eq!(apns["active"]["topic"], "com.apple.mgmt.test");
    assert_eq!(apns["active"]["certificate"], "apple-apns-cert@1");
    assert_eq!(apns["active"]["private_key"], "apple-apns-key@1");
    assert_eq!(apns["pending"], Value::Null);
    assert_eq!(apns["history"].as_array().unwrap().len(), 1);
    assert_eq!(apns["history"][0]["topic"], "com.apple.mgmt.old");
    let warnings = apns["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("within 30 days")),
        "{apns}"
    );
    assert!(
        warnings.iter().any(|warning| warning
            .as_str()
            .unwrap()
            .contains("not in the active deployment")),
        "{apns}"
    );

    // Tenant without any APNs setup reports an empty status.
    let other_tenant = create_tenant(&app, &bob).await;
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{other_tenant}/apple/apns"),
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        json(&body),
        json!({
            "active": null,
            "pending": null,
            "history": [],
            "warnings": []
        })
    );

    // Apple enrollment links require an active deployment enabling enrollment.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/enrollments/apple"),
        &[("authorization", &auth)],
        json!({ "expires_in_seconds": 7200 }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "apple-enrollment-disabled");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{other_tenant}/enrollments/apple"),
        &[("authorization", &bob_auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let enrollment = AppleEnrollment {
        code: Some(Text::Plain("1234".to_owned())),
        max_devices: Some(5),
        asset_tag: Some(false),
    };
    let second_cert = SecretName::parse("apple-apns-cert-2").unwrap();
    let second_key = SecretName::parse("apple-apns-key-2").unwrap();
    let (cert2, key2) = fake_apns_material(365);
    let cert_v = put_secret(
        &app,
        &auth,
        &tenant_text,
        "apple-apns-cert-2",
        &cert2.to_pem(),
    )
    .await;
    let key_v = put_secret(&app, &auth, &tenant_text, "apple-apns-key-2", &key2).await;
    seed_active_apple_deployment(
        &app,
        &tenant,
        &Email::parse("alice@example.com").unwrap(),
        SecretRef {
            name: second_cert,
            version: cert_v,
        },
        SecretRef {
            name: second_key,
            version: key_v,
        },
        Some(enrollment),
    )
    .await;

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/enrollments/apple"),
        &[("authorization", &auth)],
        json!({ "expires_in_seconds": 7200 }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created = json(&body);
    let token = created["token"]
        .as_str()
        .expect("enrollment token")
        .to_owned();
    assert!(token.starts_with("aple_"));
    assert_eq!(
        created["expires_at"],
        fixed_time().add_minutes(120).to_string()
    );
    assert_eq!(
        created["enroll_url"],
        format!("http://mattrax.test/enroll/apple/{token}")
    );
    assert_eq!(
        created["profile_url"],
        format!("http://mattrax.test/enroll/apple/{token}/profile")
    );
    assert_eq!(created["code_required"], true);
    assert_eq!(created["max_devices"], 5);
    let stored = app
        .state
        .depot
        .apple_enrollment_get_by_token(&crypto::hash_secret(&token))
        .await
        .unwrap()
        .expect("stored apple enrollment");
    assert_eq!(stored.tenant_id, tenant);
    assert_eq!(stored.max_devices, Some(5));
    assert_eq!(stored.created_at, fixed_time());
    assert_eq!(stored.expires_at, fixed_time().add_minutes(120));

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/enrollments/apple"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        json(&body)["expires_at"],
        fixed_time().add_minutes(60).to_string()
    );
}
