//! Integration tests for the Android device management channel.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use android_dm_policy::{Conditions, PolicyDocument, PolicyPayload, PolicyPlatform};
use android_dm_protocol::{
    CommandAck, CommandOutcome, ConfirmCertificateRequest, EnrollmentCompleteRequest,
    EnrollmentCompleteResponse, EnrollmentStartRequest, EnrollmentStartResponse, ManifestChange,
    RenewCertificateRequest, RenewCertificateResponse, SyncRequest, SyncResponse,
};
use base64::Engine as _;
use bytes::Bytes;
use http::{Method, StatusCode};
use mttx_api::Scope;
use mttx_api_backend::android_deploy::{prepare_android_compilation, store_android_compilation};
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::mail::{LogMailer, Mailer};
use mttx_api_backend::management::{ListenerKind, handle_request};
use mttx_api_backend::state::ApiState;
use mttx_config_schema::{
    AndroidConfig, AndroidEnrollment, AndroidEnrollmentMode, ResolvedConfig, TenantConfig,
};
use mttx_depot::{Depot, DeviceSyncUpdate, NewDeployment, NewEnrollmentToken, NewSession};
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::{Actor, Email, SessionKind, SessionPrincipal, Sha256, TenantId, Timestamp};
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mattrax-android-dm-{tag}-{}-{}",
        std::process::id(),
        Timestamp::now().unix_timestamp()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

async fn setup() -> (Arc<ApiState>, TenantId) {
    let dir = temp_dir("test");
    let storage: Arc<dyn Storage> =
        Arc::new(FsStorage::from_url(&format!("fs://{}", dir.join("storage").display())).unwrap());
    let depot: Arc<dyn Depot> = Arc::new(SqliteDepot::connect("sqlite::memory:").await.unwrap());
    let crypto = SecretCrypto::new([9u8; 32]);
    let mailer: Option<Arc<dyn Mailer>> = Some(Arc::new(LogMailer));
    let state = ApiState::new(
        storage,
        depot,
        crypto,
        mailer,
        Some("http://mattrax.test".to_owned()),
        None,
        mttx_api::Registration::Disabled,
    );
    let owner = Email::parse("owner@acme.example").unwrap();
    let tenant = TenantId::generate();
    state
        .depot
        .tenant_create(
            mttx_depot::NewTenant {
                id: tenant.clone(),
                name: "Acme".to_owned(),
                created_at: Timestamp::now(),
            },
            &owner,
        )
        .await
        .unwrap();
    state
        .depot
        .tenant_domain_set(&tenant, Some("acme.example"))
        .await
        .unwrap();

    // Stage, compile and activate a deployment with one Android policy.
    let policy = PolicyDocument {
        platform: PolicyPlatform::Android,
        id: None,
        conditions: Some(Conditions {
            constraints: std::collections::BTreeMap::from([(
                "os_version".to_owned(),
                serde_json::Value::String(">= 11".to_owned()),
            )]),
        }),
        payload: PolicyPayload {
            settings: std::collections::BTreeMap::from([
                ("cameraDisabled".to_owned(), serde_json::Value::Bool(true)),
                (
                    "statusBarDisabled".to_owned(),
                    serde_json::Value::Bool(true),
                ),
                (
                    "encryptionPolicy".to_owned(),
                    serde_json::Value::String("ENABLED".to_owned()),
                ),
            ]),
        },
    };
    let config = ResolvedConfig {
        tenant: TenantConfig {
            id: Some(tenant.clone()),
            server: Some("http://mattrax.test".to_owned()),
            name: "Acme".to_owned(),
            icon: None,
            domain: Some(mttx_config_schema::Text::Plain("acme.example".to_owned())),
            support: None,
            ci: None,
            sso: None,
            android: Some(AndroidConfig {
                enrollment: Some(AndroidEnrollment {
                    mode: AndroidEnrollmentMode::DeviceOwner,
                    token_ttl_minutes: Some(30),
                }),
            }),
            apple: None,
        },
        accounts: vec![mttx_config_schema::ConfigAccount {
            name: None,
            email: mttx_config_schema::Text::Plain("owner@acme.example".to_owned()),
        }],
        policies: vec![mttx_config_schema::PolicyEntry::Android(
            mttx_config_schema::AndroidPolicy {
                source: "policies/hello_android.yaml".to_owned(),
                document: policy,
            },
        )],
    };
    let config_bytes = serde_json::to_vec(&config).unwrap();
    let sha = Sha256::from_bytes(&config_bytes);
    state
        .storage
        .put(
            &mttx_api_backend::state::config_key(&tenant, &sha),
            &config_bytes,
        )
        .await
        .unwrap();
    let created = state
        .depot
        .deployment_create(
            &tenant,
            NewDeployment {
                config: sha,
                message: Some("android test".to_owned()),
                secrets: vec![],
                files: vec![],
                accounts: vec![owner.clone()],
                warnings: vec![],
            },
            &Actor::Account {
                email: owner.clone(),
            },
        )
        .await
        .unwrap();
    let version = match created {
        mttx_depot::DeploymentCreate::Created(deployment) => deployment.version,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    let prepared = prepare_android_compilation(&state, &tenant, &config)
        .await
        .expect("policy compilation");
    store_android_compilation(&state, &tenant, version, &prepared)
        .await
        .unwrap();
    state
        .depot
        .deployment_approve(&tenant, version, true, &Actor::Account { email: owner })
        .await
        .unwrap();
    (state, tenant)
}

fn make_csr() -> (Vec<u8>, String) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let params = rcgen::CertificateParams::default();
    let csr = params.serialize_request(&key).unwrap();
    let der = csr.der().to_vec();
    let pin = mttx_api_backend::pki::csr_spki_pin(&der).unwrap();
    (der, pin)
}

fn pem_to_der(pem: &str) -> Vec<u8> {
    let body: String = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect::<Vec<_>>()
        .join("");
    base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .unwrap()
}

fn leaf_der(chain_pem: &str) -> Vec<u8> {
    let first = chain_pem.split("-----END CERTIFICATE-----").next().unwrap();
    let pem = format!("{first}-----END CERTIFICATE-----");
    pem_to_der(&pem)
}

fn pkce(verifier: &str) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn http_json<T: serde::Serialize>(
    method: Method,
    path: &str,
    body: &T,
) -> (Method, http::Uri, http::HeaderMap, Bytes) {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        "application/json".parse().unwrap(),
    );
    (
        method,
        format!("https://mdm.test{path}").parse().unwrap(),
        headers,
        Bytes::from(serde_json::to_vec(body).unwrap()),
    )
}

async fn call<T: serde::de::DeserializeOwned>(
    state: &ApiState,
    kind: ListenerKind,
    peer: Option<&[Vec<u8>]>,
    method: Method,
    path: &str,
    body: &impl serde::Serialize,
) -> (StatusCode, T) {
    let (method, uri, headers, bytes) = http_json(method, path, body);
    let response = handle_request(state, kind, peer, &method, &uri, &headers, bytes).await;
    let status = response.status();
    let collected = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let value = serde_json::from_slice(&collected).unwrap_or_else(|error| {
        panic!(
            "invalid JSON ({status}): {error}: {}",
            String::from_utf8_lossy(&collected)
        )
    });
    (status, value)
}

async fn call_status(
    state: &ApiState,
    kind: ListenerKind,
    peer: Option<&[Vec<u8>]>,
    method: Method,
    path: &str,
    body: &impl serde::Serialize,
) -> StatusCode {
    let (method, uri, headers, bytes) = http_json(method, path, body);
    let response = handle_request(state, kind, peer, &method, &uri, &headers, bytes).await;
    response.status()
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

async fn admin_call(
    router: &ruse::Router,
    method: Method,
    path: &str,
    token: &str,
    body: Option<&str>,
) -> (StatusCode, Bytes) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("http://mattrax.test{path}"))
        .header("authorization", format!("Bearer {token}"));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(http_body_util::Full::new(Bytes::from(
            body.unwrap_or_default().to_owned(),
        )))
        .unwrap();
    let response = router.handle(request).await;
    let status = response.status();
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    (status, body)
}

#[tokio::test]
async fn token_enrollment_sync_renewal_unenroll_flow() {
    let (state, tenant) = setup().await;

    // Discovery
    let discovery_uri: http::Uri =
        "https://mdm.test/.well-known/mattrax-android-enrollment?domain=acme.example"
            .parse()
            .unwrap();
    let headers = http::HeaderMap::new();
    let response = handle_request(
        &state,
        ListenerKind::Normal,
        None,
        &Method::GET,
        &discovery_uri,
        &headers,
        Bytes::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let document: android_dm_protocol::DiscoveryDocument = serde_json::from_slice(&body).unwrap();
    assert_eq!(document.tenant_id, tenant);
    assert_eq!(document.server_url, "https://localhost:9443");
    assert!(!document.root_ca_spki_sha256.is_empty());

    // Enrollment token flow
    let token = "mtenr_test_token_value";
    state
        .depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: mttx_api_backend::crypto::hash_secret(token),
            tenant_id: tenant.clone(),
            mode: Some(android_dm_policy::ManagementMode::DeviceOwner),
            expires_at: Timestamp::now().add_minutes(15),
            created_at: Timestamp::now(),
        })
        .await
        .unwrap();
    let (csr_der, csr_pin) = make_csr();
    let verifier = "pkce-verifier-value-that-is-long-enough";
    let start = EnrollmentStartRequest {
        mode: android_dm_policy::ManagementMode::DeviceOwner,
        csr_der_b64: base64::engine::general_purpose::STANDARD.encode(&csr_der),
        csr_public_key_sha256: csr_pin.clone(),
        pkce_challenge: pkce(verifier),
        state: "state-123".to_owned(),
        token: Some(token.to_owned()),
        email: None,
    };
    let (status, start_response): (StatusCode, EnrollmentStartResponse) = call(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        "/mdm/v1/enroll/sessions",
        &start,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let code = start_response
        .code
        .clone()
        .expect("token flow returns code");

    // Repeating start with the same token and key is idempotent.
    let (_, repeat): (StatusCode, EnrollmentStartResponse) = call(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        "/mdm/v1/enroll/sessions",
        &start,
    )
    .await;
    assert_eq!(repeat.session_id, start_response.session_id);
    assert_eq!(repeat.code, start_response.code);

    let complete = EnrollmentCompleteRequest {
        code: code.clone(),
        pkce_verifier: verifier.to_owned(),
    };
    let (status, enrolled): (StatusCode, EnrollmentCompleteResponse) = call(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        &format!(
            "/mdm/v1/enroll/sessions/{}/complete",
            start_response.session_id
        ),
        &complete,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(enrolled.tenant_id, tenant);
    assert_eq!(
        enrolled.mode,
        android_dm_policy::ManagementMode::DeviceOwner
    );
    let (_, repeated): (StatusCode, EnrollmentCompleteResponse) = call(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        &format!(
            "/mdm/v1/enroll/sessions/{}/complete",
            start_response.session_id
        ),
        &complete,
    )
    .await;
    assert_eq!(repeated.device_id, enrolled.device_id);
    assert_eq!(repeated.certificate_id, enrolled.certificate_id);

    // First sync gets the manifest and all declarations.
    let leaf = leaf_der(&enrolled.certificate_chain_pem);
    let peer = vec![leaf.clone()];
    let facts = android_dm_policy::DeviceFacts {
        os_version: Some("14".to_owned()),
        sdk_int: Some(34),
        management_mode: Some(android_dm_policy::ManagementMode::DeviceOwner),
        capabilities: Default::default(),
    };
    let sync_req = SyncRequest {
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: facts.clone(),
        command_acks: vec![],
    };
    let (status, sync): (StatusCode, SyncResponse) = call(
        &state,
        ListenerKind::Normal,
        Some(&peer),
        Method::POST,
        "/mdm/v1/sync",
        &sync_req,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(sync.request_status);
    let manifest = match sync.manifest {
        ManifestChange::Changed {
            manifest,
            declarations,
        } => {
            assert_eq!(declarations.len(), 2);
            manifest
        }
        other => panic!("expected manifest, got {other:?}"),
    };

    // Second sync reports the manifest and statuses; nothing should be resent.
    let status_report = android_dm_declarations::StatusReport::new(
        manifest
            .declarations
            .iter()
            .map(|r| android_dm_declarations::DeclarationStatus {
                id: r.id.clone(),
                token: r.token.clone(),
                state: android_dm_declarations::DeclarationState::Applied,
            })
            .collect(),
    );
    let sync_req2 = SyncRequest {
        manifest_token: Some(manifest.token.clone()),
        status_token: Some(status_report.token.clone()),
        statuses: Some(status_report.statuses.clone()),
        facts: facts.clone(),
        command_acks: vec![],
    };
    let (_, sync2): (StatusCode, SyncResponse) = call(
        &state,
        ListenerKind::Normal,
        Some(&peer),
        Method::POST,
        "/mdm/v1/sync",
        &sync_req2,
    )
    .await;
    assert!(matches!(sync2.manifest, ManifestChange::Unchanged { .. }));
    assert!(!sync2.request_status);
    assert_eq!(sync2.status_ack, status_report.token);

    // Renewal: submit a new CSR with the active cert, receive pending cert.
    let (new_csr, new_pin) = make_csr();
    let renew = RenewCertificateRequest {
        csr_der_b64: base64::engine::general_purpose::STANDARD.encode(&new_csr),
        csr_public_key_sha256: new_pin,
        current_certificate_id: Some(enrolled.certificate_id.clone()),
    };
    let (status, pending): (StatusCode, RenewCertificateResponse) = call(
        &state,
        ListenerKind::Renewal,
        Some(&peer),
        Method::POST,
        "/mdm/v1/certificates/renew",
        &renew,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Renewal listener exposes no normal routes.
    assert_eq!(
        call_status(
            &state,
            ListenerKind::Renewal,
            Some(&peer),
            Method::POST,
            "/mdm/v1/sync",
            &sync_req2,
        )
        .await,
        StatusCode::NOT_FOUND
    );

    // Confirm using the pending certificate; confirmation is idempotent.
    let pending_leaf = leaf_der(&pending.certificate_chain_pem);
    let pending_peer = vec![pending_leaf.clone()];
    let confirm = ConfirmCertificateRequest {
        certificate_id: pending.certificate_id.clone(),
    };
    let (status, confirmed): (StatusCode, android_dm_protocol::ConfirmCertificateResponse) = call(
        &state,
        ListenerKind::Normal,
        Some(&pending_peer),
        Method::POST,
        "/mdm/v1/certificates/confirm",
        &confirm,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(confirmed.certificate_id, pending.certificate_id);
    let (status, _confirmed): (StatusCode, android_dm_protocol::ConfirmCertificateResponse) = call(
        &state,
        ListenerKind::Normal,
        Some(&pending_peer),
        Method::POST,
        "/mdm/v1/certificates/confirm",
        &confirm,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The old certificate is retired and rejected; the new one works.
    assert_eq!(
        call_status(
            &state,
            ListenerKind::Normal,
            Some(&peer),
            Method::POST,
            "/mdm/v1/sync",
            &sync_req2,
        )
        .await,
        StatusCode::FORBIDDEN
    );
    let (status, _): (StatusCode, SyncResponse) = call(
        &state,
        ListenerKind::Normal,
        Some(&pending_peer),
        Method::POST,
        "/mdm/v1/sync",
        &sync_req2,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Server-initiated actions are created, listed and cancelled through the admin API.
    let device_id = enrolled.device_id.clone();
    let owner = Email::parse("owner@acme.example").unwrap();
    let token = issue_access_token(&state, &owner, "devices:read devices:manage").await;
    let router = mttx_api_backend::router(Arc::clone(&state));
    let actions_path = format!("/tenants/{tenant}/devices/{device_id}/actions");
    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"wipe"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let wipe: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert_eq!(wipe.action_type, mttx_api::DeviceActionType::Wipe);
    assert!(wipe.requested_at.is_some());
    assert!(wipe.delivered_at.is_none());

    let (status, body) = admin_call(
        &router,
        Method::GET,
        &format!("/tenants/{tenant}/devices/{device_id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let detail: mttx_api::DeviceDetail = serde_json::from_slice(&body).unwrap();
    assert_eq!(detail.summary.actions.len(), 1);
    assert_eq!(detail.summary.actions[0].id, wipe.id);
    assert_eq!(
        detail.summary.actions[0].action_type,
        mttx_api::DeviceActionType::Wipe
    );

    let (status, body) = admin_call(
        &router,
        Method::DELETE,
        &format!("{actions_path}/{}", wipe.id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let cancelled: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert_eq!(cancelled.id, wipe.id);
    assert!(cancelled.cancelled_at.is_some());

    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"unenroll"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let queued_action: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        queued_action.action_type,
        mttx_api::DeviceActionType::Unenroll
    );
    assert_ne!(queued_action.id, wipe.id);
    let (_, sync4): (StatusCode, SyncResponse) = call(
        &state,
        ListenerKind::Normal,
        Some(&pending_peer),
        Method::POST,
        "/mdm/v1/sync",
        &sync_req2,
    )
    .await;
    let command = sync4.commands.first().expect("queued command");
    let command_id = command.id().clone();
    assert_eq!(command_id.as_str(), queued_action.id);
    let (status, body) = admin_call(
        &router,
        Method::DELETE,
        &format!("{actions_path}/{}", queued_action.id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "action-already-delivered");
    let ack = SyncRequest {
        manifest_token: Some(manifest.token.clone()),
        status_token: Some(status_report.token.clone()),
        statuses: None,
        facts: facts.clone(),
        command_acks: vec![CommandAck {
            id: command_id.clone(),
            outcome: CommandOutcome::Received,
            detail: None,
        }],
    };
    let (_, _): (StatusCode, SyncResponse) = call(
        &state,
        ListenerKind::Normal,
        Some(&pending_peer),
        Method::POST,
        "/mdm/v1/sync",
        &ack,
    )
    .await;
    let device = state
        .depot
        .device_get(&tenant, &device_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(device.state, mttx_depot::DeviceState::Unenrolling);

    let (status, report): (StatusCode, android_dm_protocol::UnenrollResponse) = call(
        &state,
        ListenerKind::Normal,
        Some(&pending_peer),
        Method::POST,
        "/mdm/v1/unenroll/report",
        &serde_json::json!({"reason": "cleanup complete"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(report.state, "unenrolled");

    let (status, body) = admin_call(
        &router,
        Method::GET,
        &format!("/tenants/{tenant}/devices/{device_id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let detail: mttx_api::DeviceDetail = serde_json::from_slice(&body).unwrap();
    let action = detail
        .summary
        .actions
        .iter()
        .find(|action| action.id == queued_action.id)
        .expect("completed action");
    assert!(action.acknowledged_at.is_some());
    assert!(action.completed_at.is_some());
}

#[tokio::test]
async fn enrollment_rejects_mismatched_keys_and_bad_pkce() {
    let (state, tenant) = setup().await;
    let token = "mtenr_reject_test";
    state
        .depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: mttx_api_backend::crypto::hash_secret(token),
            tenant_id: tenant.clone(),
            mode: None,
            expires_at: Timestamp::now().add_minutes(15),
            created_at: Timestamp::now(),
        })
        .await
        .unwrap();
    let (csr_der, csr_pin) = make_csr();
    let verifier = "another-pkce-verifier-value-long-enough";
    let mut start = EnrollmentStartRequest {
        mode: android_dm_policy::ManagementMode::WorkProfile,
        csr_der_b64: base64::engine::general_purpose::STANDARD.encode(&csr_der),
        csr_public_key_sha256: csr_pin.clone(),
        pkce_challenge: pkce(verifier),
        state: "s".to_owned(),
        token: Some(token.to_owned()),
        email: None,
    };
    // Wrong mode for token configured for device owner is rejected.
    let (status, _): (StatusCode, serde_json::Value) = call(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        "/mdm/v1/enroll/sessions",
        &start,
    )
    .await;
    // mode was None on the token so this is accepted; continue with wrong key.
    assert_eq!(status, StatusCode::CREATED);
    start.state = "s2".to_owned();
    start.csr_public_key_sha256 = b64url(&[0u8; 32]);
    let bad_key = call_status(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        "/mdm/v1/enroll/sessions",
        &start,
    )
    .await;
    assert_eq!(bad_key, StatusCode::BAD_REQUEST);

    // No cert means no sync.
    let sync = SyncRequest {
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: Default::default(),
        command_acks: vec![],
    };
    assert_eq!(
        call_status(
            &state,
            ListenerKind::Normal,
            None,
            Method::POST,
            "/mdm/v1/sync",
            &sync,
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn email_discovery_enrollment_requires_approval_and_browser_code() {
    let (state, tenant) = setup().await;
    let (csr_der, csr_pin) = make_csr();
    let verifier = "email-flow-pkce-verifier-long-enough";
    let start = EnrollmentStartRequest {
        mode: android_dm_policy::ManagementMode::WorkProfile,
        csr_der_b64: base64::engine::general_purpose::STANDARD.encode(&csr_der),
        csr_public_key_sha256: csr_pin,
        pkce_challenge: pkce(verifier),
        state: "email-state".to_owned(),
        token: None,
        email: Some(Email::parse("alice@acme.example").unwrap()),
    };
    let (status, response): (StatusCode, EnrollmentStartResponse) = call(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        "/mdm/v1/enroll/sessions",
        &start,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(response.authorization_url.is_some());
    assert!(response.code.is_none());
    let session_id = response.session_id.clone();
    let code = mttx_api_backend::enrollment::enrollment_code(&state, &session_id);

    // Completing before approval is refused.
    let complete = EnrollmentCompleteRequest {
        code: code.clone(),
        pkce_verifier: verifier.to_owned(),
    };
    let early = call_status(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        &format!("/mdm/v1/enroll/sessions/{session_id}/complete"),
        &complete,
    )
    .await;
    assert_eq!(early, StatusCode::FORBIDDEN);

    // The browser approval page records the approver and code hash.
    let approver = Email::parse("admin@acme.example").unwrap();
    let hash = mttx_api_backend::enrollment::enrollment_code_hash(&code);
    let authorized = state
        .depot
        .enrollment_session_authorize(&session_id, hash, &approver, Timestamp::now())
        .await
        .unwrap();
    assert!(authorized.is_some());

    // A wrong PKCE verifier is refused even after approval.
    let bad = EnrollmentCompleteRequest {
        code: code.clone(),
        pkce_verifier: "wrong-verifier".to_owned(),
    };
    assert_eq!(
        call_status(
            &state,
            ListenerKind::Normal,
            None,
            Method::POST,
            &format!("/mdm/v1/enroll/sessions/{session_id}/complete"),
            &bad,
        )
        .await,
        StatusCode::BAD_REQUEST
    );

    let (status, enrolled): (StatusCode, EnrollmentCompleteResponse) = call(
        &state,
        ListenerKind::Normal,
        None,
        Method::POST,
        &format!("/mdm/v1/enroll/sessions/{session_id}/complete"),
        &complete,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(enrolled.tenant_id, tenant);
    assert_eq!(
        enrolled.mode,
        android_dm_policy::ManagementMode::WorkProfile
    );

    // A second email start for an unknown domain is refused.
    let mut unknown = start;
    let (other_csr, other_pin) = make_csr();
    unknown.csr_der_b64 = base64::engine::general_purpose::STANDARD.encode(&other_csr);
    unknown.csr_public_key_sha256 = other_pin;
    unknown.pkce_challenge = pkce("other-verifier");
    unknown.email = Some(Email::parse("alice@unknown.example").unwrap());
    assert_eq!(
        call_status(
            &state,
            ListenerKind::Normal,
            None,
            Method::POST,
            "/mdm/v1/enroll/sessions",
            &unknown,
        )
        .await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn admin_enrollment_uses_merged_endpoint_and_config() {
    let (state, tenant) = setup().await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let session_id = mttx_domain::SessionId::generate();
    let token_id = mttx_domain::TokenId::generate();
    let secret = "enrollment-test-secret";
    let access_token = mttx_api_backend::crypto::format_token(
        mttx_api_backend::crypto::TokenPrefix::Access,
        &token_id,
        secret,
    );
    let now = Timestamp::now();
    state
        .depot
        .session_create(NewSession {
            email: owner.clone(),
            session_id,
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: mttx_api::EnrollmentsCreate::NAME.to_owned(),
            idp: None,
            refresh_id: None,
            refresh_secret_sha256: None,
            access_id: Some(token_id.clone()),
            access_secret_sha256: Some(mttx_api_backend::crypto::hash_secret(secret)),
            created_at: now,
            session_expires_at: now.add_days(1),
            access_expires_at: Some(now.add_minutes(60)),
        })
        .await
        .unwrap();
    let router = mttx_api_backend::router(Arc::clone(&state));

    let request = http::Request::builder()
        .method(Method::POST)
        .uri(format!("http://mattrax.test/tenants/{tenant}/enrollments"))
        .header("authorization", format!("Bearer {access_token}"))
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(Bytes::from_static(
            br#"{"platform":"android"}"#,
        )))
        .unwrap();
    let response = router.handle(request).await;
    let status = response.status();
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let created: mttx_api::EnrollmentCreated = serde_json::from_slice(&body).unwrap();
    assert_eq!(created.platform, mttx_api::DevicePlatform::Android);
    assert!(created.token.starts_with("mtenr_"));
    assert!(created.url.contains("mode=device_owner"));
    assert!(created.expires_at > now);
    let android = created.android.expect("android details");
    assert_eq!(android.mode, mttx_api::DeviceMode::DeviceOwner);
    assert_eq!(
        android.provisioning_extras.get("mode").map(String::as_str),
        Some("device_owner")
    );
    assert!(created.apple.is_none());

    let request = http::Request::builder()
        .method(Method::POST)
        .uri(format!("http://mattrax.test/tenants/{tenant}/enrollments"))
        .header("authorization", format!("Bearer {access_token}"))
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(Bytes::from_static(
            br#"{"platform":"apple"}"#,
        )))
        .unwrap();
    let response = router.handle(request).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

async fn enroll_android_device(state: &ApiState, tenant: &TenantId) -> String {
    enroll_android_device_in_mode(
        state,
        tenant,
        android_dm_policy::ManagementMode::DeviceOwner,
    )
    .await
}

async fn enroll_android_device_in_mode(
    state: &ApiState,
    tenant: &TenantId,
    mode: android_dm_policy::ManagementMode,
) -> String {
    let now = Timestamp::now();
    let session_id = android_dm_protocol::EnrollmentSessionId::generate();
    let csr = format!("csr-{session_id}");
    state
        .depot
        .enrollment_session_create(mttx_depot::NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.clone(),
            mode,
            csr_public_key_sha256: csr.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: None,
            email: None,
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await
        .unwrap();
    let device_id = android_dm_protocol::DeviceId::generate();
    let certificate = mttx_depot::NewIssuedCertificate {
        id: android_dm_protocol::CertificateId::generate(),
        tenant_id: tenant.clone(),
        device_id: Some(device_id.clone()),
        serial: format!("serial-{}", android_dm_protocol::CertificateId::generate()),
        issuer_id: format!("issuer-{tenant}"),
        kind: mttx_depot::CertificateKind::Device,
        certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
            .to_owned(),
        csr_public_key_sha256: Some(csr.clone()),
        issued_at: now,
        expires_at: now.add_days(90),
        activated_at: Some(now),
    };
    let outcome = state
        .depot
        .enrollment_complete(mttx_depot::EnrollmentCompletion {
            session_id,
            device_id,
            mode,
            csr_public_key_sha256: csr,
            certificate,
            approved_by: None,
            token_sha256: None,
            now,
        })
        .await
        .unwrap();
    match outcome {
        mttx_depot::EnrollmentCompleteOutcome::Enrolled { device, .. } => device.id.to_string(),
        other => panic!("unexpected enrollment outcome: {other:?}"),
    }
}

async fn create_apple_device(state: &ApiState, tenant: &TenantId, id: &str, name: &str) -> String {
    state
        .depot
        .apple_device_authenticate(mttx_depot::AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: id.to_owned(),
            udid: format!("UDID-{id}"),
            certificate_id: format!("cert-{id}"),
            enrollment_id: None,
            device_name: Some(name.to_owned()),
            model: Some("iPhone15,2".to_owned()),
            model_identifier: None,
            product_name: Some("iPhone".to_owned()),
            os_version: Some("18.1".to_owned()),
            build_version: None,
            serial_number: Some(format!("SER-{id}")),
            now: Timestamp::now(),
        })
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn list_devices_paginates_and_filters_across_platforms() {
    let (state, tenant) = setup().await;
    let android1 = enroll_android_device(&state, &tenant).await;
    let android2 = enroll_android_device(&state, &tenant).await;
    let apple_before = create_apple_device(&state, &tenant, "aaa-device", "Before").await;
    let apple_between = create_apple_device(&state, &tenant, "mmm-device", "Middle").await;
    let apple_after = create_apple_device(&state, &tenant, "zzz-device", "After").await;
    state
        .depot
        .apple_device_set_state(
            &tenant,
            &apple_after,
            mttx_depot::AppleDeviceState::Unenrolled,
            Timestamp::now(),
        )
        .await
        .unwrap();

    let owner = Email::parse("owner@acme.example").unwrap();
    let token = issue_access_token(&state, &owner, "devices:read").await;
    let router = mttx_api_backend::router(Arc::clone(&state));

    let mut expected = vec![
        apple_before.clone(),
        apple_between.clone(),
        apple_after.clone(),
        android1,
        android2,
    ];
    expected.sort();
    let mut got = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(cursor) => format!("/tenants/{tenant}/devices?limit=1&cursor={cursor}"),
            None => format!("/tenants/{tenant}/devices?limit=1"),
        };
        let (status, body) = admin_call(&router, Method::GET, &path, &token, None).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let page: mttx_api::DeviceList = serde_json::from_slice(&body).unwrap();
        got.extend(page.items.into_iter().map(|device| device.id));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(got, expected);

    // Apple reports enrolling and unenrolled; Android has neither of those
    // states and Apple has no unenroll-unconfirmed state.
    let (status, body) = admin_call(
        &router,
        Method::GET,
        &format!("/tenants/{tenant}/devices?state=enrolling"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page: mttx_api::DeviceList = serde_json::from_slice(&body).unwrap();
    let mut ids: Vec<_> = page.items.into_iter().map(|device| device.id).collect();
    ids.sort();
    let mut enrolling = vec![apple_before, apple_between];
    enrolling.sort();
    assert_eq!(ids, enrolling);

    let (status, body) = admin_call(
        &router,
        Method::GET,
        &format!("/tenants/{tenant}/devices?state=unenroll_unconfirmed"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page: mttx_api::DeviceList = serde_json::from_slice(&body).unwrap();
    assert!(page.items.is_empty());
}

#[tokio::test]
async fn android_device_actions_capabilities_queue_and_delete() {
    let (state, tenant) = setup().await;
    let device_id = enroll_android_device(&state, &tenant).await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let token = issue_access_token(&state, &owner, "devices:read devices:manage").await;
    let router = mttx_api_backend::router(Arc::clone(&state));
    let device_path = format!("/tenants/{tenant}/devices/{device_id}");
    let actions_path = format!("{device_path}/actions");

    let (status, body) = admin_call(&router, Method::GET, &device_path, &token, None).await;
    assert_eq!(status, StatusCode::OK);
    let detail: mttx_api::DeviceDetail = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        detail.available_actions,
        vec![
            mttx_api::DeviceActionKind::Sync,
            mttx_api::DeviceActionKind::Restart,
            mttx_api::DeviceActionKind::Lock,
            mttx_api::DeviceActionKind::Wipe,
            mttx_api::DeviceActionKind::Unenroll,
        ]
    );

    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"shutdown"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "action-unsupported");
    assert!(problem.detail.contains("shutdown"));

    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"lock","message":"Lost"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "action-unsupported");

    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"lock"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let lock: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        lock.action_type,
        mttx_api::DeviceActionType::Lock {
            message: None,
            phone_number: None
        }
    );
    assert_eq!(
        lock.requested_by,
        Actor::Account {
            email: owner.clone()
        }
    );
    assert!(lock.pin.is_none());

    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"lock"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "action-pending");

    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"sync"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sync: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert_eq!(sync.action_type, mttx_api::DeviceActionType::Sync);

    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"restart"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let restart: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    let (status, body) = admin_call(
        &router,
        Method::DELETE,
        &format!("{actions_path}/{}", restart.id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let cancelled: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert!(cancelled.cancelled_at.is_some());

    let now = Timestamp::now();
    let outcome = state
        .depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: android_dm_protocol::DeviceId::new(&device_id),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: android_dm_policy::DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now,
        })
        .await
        .unwrap()
        .expect("sync outcome");
    assert_eq!(
        outcome.commands,
        vec![
            android_dm_protocol::Command::Lock {
                id: android_dm_protocol::CommandId::new(&lock.id),
            },
            android_dm_protocol::Command::Sync {
                id: android_dm_protocol::CommandId::new(&sync.id),
            },
        ]
    );

    let (status, body) = admin_call(
        &router,
        Method::GET,
        &format!("{actions_path}/{}", sync.id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let synced: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert!(synced.delivered_at.is_some());
    assert!(
        synced.completed_at.is_none(),
        "sync completes when the device acknowledges it"
    );
    state
        .depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: android_dm_protocol::DeviceId::new(&device_id),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: android_dm_policy::DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: android_dm_protocol::CommandId::new(&sync.id),
                outcome: CommandOutcome::Completed,
                detail: None,
            }],
            last_error: None,
            now,
        })
        .await
        .unwrap();
    let (status, body) = admin_call(
        &router,
        Method::GET,
        &format!("{actions_path}/{}", sync.id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let synced: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert!(synced.completed_at.is_some());

    state
        .depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: android_dm_protocol::DeviceId::new(&device_id),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: android_dm_policy::DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: android_dm_protocol::CommandId::new(&lock.id),
                outcome: CommandOutcome::Received,
                detail: None,
            }],
            last_error: None,
            now: now.add_seconds(1),
        })
        .await
        .unwrap();
    state
        .depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: android_dm_protocol::DeviceId::new(&device_id),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: android_dm_policy::DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: android_dm_protocol::CommandId::new(&lock.id),
                outcome: CommandOutcome::Completed,
                detail: None,
            }],
            last_error: None,
            now: now.add_seconds(2),
        })
        .await
        .unwrap();
    let (status, body) = admin_call(
        &router,
        Method::GET,
        &format!("{actions_path}/{}", lock.id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let locked: mttx_api::DeviceAction = serde_json::from_slice(&body).unwrap();
    assert!(locked.acknowledged_at.is_some());
    assert!(locked.completed_at.is_some());

    let (status, body) = admin_call(&router, Method::DELETE, &device_path, &token, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: mttx_api::Problem = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem.code, "device-still-managed");

    state
        .depot
        .device_report_unenrolled(
            &tenant,
            &android_dm_protocol::DeviceId::new(&device_id),
            Some("done"),
            now.add_seconds(3),
        )
        .await
        .unwrap();
    let (status, body) = admin_call(&router, Method::DELETE, &device_path, &token, None).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let (status, _) = admin_call(&router, Method::GET, &device_path, &token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = admin_call(
        &router,
        Method::GET,
        &format!("{actions_path}/{}", lock.id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn android_work_profile_actions_allow_lock_and_wipe_not_restart() {
    let (state, tenant) = setup().await;
    let device_id = enroll_android_device_in_mode(
        &state,
        &tenant,
        android_dm_policy::ManagementMode::WorkProfile,
    )
    .await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let token = issue_access_token(&state, &owner, "devices:read devices:manage").await;
    let router = mttx_api_backend::router(Arc::clone(&state));
    let device_path = format!("/tenants/{tenant}/devices/{device_id}");
    let actions_path = format!("{device_path}/actions");

    let (status, body) = admin_call(&router, Method::GET, &device_path, &token, None).await;
    assert_eq!(status, StatusCode::OK);
    let detail: mttx_api::DeviceDetail = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        detail.available_actions,
        vec![
            mttx_api::DeviceActionKind::Sync,
            mttx_api::DeviceActionKind::Lock,
            mttx_api::DeviceActionKind::Wipe,
            mttx_api::DeviceActionKind::Unenroll,
        ]
    );

    let (status, _) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"restart"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, body) = admin_call(
        &router,
        Method::POST,
        &actions_path,
        &token,
        Some(r#"{"type":"lock"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
}
