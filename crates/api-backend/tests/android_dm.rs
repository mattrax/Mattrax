//! Integration tests for the Android device management channel.

#![allow(clippy::unwrap_used)]

use android_dm_policy::{Conditions, PolicyDocument, PolicyPayload, PolicyPlatform};
use android_dm_protocol::{
    CommandAck, CommandOutcome, ConfirmCertificateRequest, EnrollmentCompleteRequest,
    EnrollmentCompleteResponse, EnrollmentStartRequest, EnrollmentStartResponse, ManifestChange,
    RenewCertificateRequest, RenewCertificateResponse, SyncRequest, SyncResponse,
};
use base64::Engine as _;
use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use mttx_api::Scope;
use mttx_api_backend::android_deploy::{prepare_android_compilation, store_android_compilation};
use mttx_api_backend::management::{ListenerKind, handle_request};
use mttx_api_backend::state::ApiState;
use mttx_config_schema::{AndroidConfig, AndroidEnrollment, AndroidEnrollmentMode};
use mttx_depot::{DeviceSyncUpdate, NewDeployment, NewEnrollmentToken, NewTenant};
use mttx_domain::{Actor, Email, Sha256, TenantId, Timestamp};
use mttx_testkit::TestServer;
use serde::de::DeserializeOwned;

struct Setup {
    server: TestServer,
    tenant: TenantId,
    owner: Email,
}

impl Setup {
    fn state(&self) -> &ApiState {
        &self.server.state
    }
    async fn token(&self, scopes: &str) -> String {
        self.server.token_for(&self.owner, scopes).await
    }
    async fn get_json<T: DeserializeOwned>(&self, token: &str, path: &str) -> T {
        self.server.get(path).bearer(token).ok().await.json()
    }
    async fn post_json<T: DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
        body: serde_json::Value,
    ) -> T {
        self.server
            .post(path)
            .bearer(token)
            .json(&body)
            .created()
            .await
            .json()
    }

    async fn raw(
        &self,
        kind: ListenerKind,
        peer: Option<&[Vec<u8>]>,
        method: Method,
        path: &str,
        body: &impl serde::Serialize,
    ) -> (StatusCode, Bytes) {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            "application/json".parse().unwrap(),
        );
        let uri: http::Uri = format!("https://mdm.test{path}").parse().unwrap();
        let body = Bytes::from(serde_json::to_vec(body).unwrap());
        let response =
            handle_request(self.state(), kind, peer, &method, &uri, &headers, body).await;
        let status = response.status();
        let bytes = http_body_util::BodyExt::collect(response.into_body())
            .await
            .unwrap()
            .to_bytes();
        (status, bytes)
    }

    async fn expect_json<T: DeserializeOwned>(
        &self,
        expected: StatusCode,
        kind: ListenerKind,
        peer: Option<&[Vec<u8>]>,
        method: Method,
        path: &str,
        body: &impl serde::Serialize,
    ) -> T {
        let (status, bytes) = self.raw(kind, peer, method.clone(), path, body).await;
        assert_eq!(
            status,
            expected,
            "{method} {path}: {}",
            String::from_utf8_lossy(&bytes)
        );
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {path} ({status}) invalid JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    }

    async fn post_ok<T: DeserializeOwned>(
        &self,
        peer: Option<&[Vec<u8>]>,
        path: &str,
        body: &impl serde::Serialize,
    ) -> T {
        self.expect_json(
            StatusCode::OK,
            ListenerKind::Normal,
            peer,
            Method::POST,
            path,
            body,
        )
        .await
    }
    async fn post_created<T: DeserializeOwned>(
        &self,
        peer: Option<&[Vec<u8>]>,
        path: &str,
        body: &impl serde::Serialize,
    ) -> T {
        self.expect_json(
            StatusCode::CREATED,
            ListenerKind::Normal,
            peer,
            Method::POST,
            path,
            body,
        )
        .await
    }
    async fn post_status(
        &self,
        peer: Option<&[Vec<u8>]>,
        path: &str,
        body: &impl serde::Serialize,
    ) -> StatusCode {
        self.raw(ListenerKind::Normal, peer, Method::POST, path, body)
            .await
            .0
    }
    async fn call_ok<T: DeserializeOwned>(
        &self,
        kind: ListenerKind,
        peer: Option<&[Vec<u8>]>,
        method: Method,
        path: &str,
        body: &impl serde::Serialize,
    ) -> T {
        self.expect_json(StatusCode::OK, kind, peer, method, path, body)
            .await
    }
    async fn call_status(
        &self,
        kind: ListenerKind,
        peer: Option<&[Vec<u8>]>,
        method: Method,
        path: &str,
        body: &impl serde::Serialize,
    ) -> StatusCode {
        self.raw(kind, peer, method, path, body).await.0
    }
}

async fn setup() -> Setup {
    let server = TestServer::new().await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let tenant = TenantId::generate();
    let state = &server.state;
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
    let mut config = mttx_testkit::minimal_config(&tenant, &owner);
    config.tenant.server = Some("http://mattrax.test".to_owned());
    config.tenant.domain = Some(mttx_config_schema::Text::Plain("acme.example".to_owned()));
    config.tenant.android = Some(AndroidConfig {
        enrollment: Some(AndroidEnrollment {
            mode: AndroidEnrollmentMode::DeviceOwner,
            token_ttl_minutes: Some(30),
        }),
    });
    config.policies = vec![mttx_config_schema::PolicyEntry::Android(
        mttx_config_schema::AndroidPolicy {
            source: "policies/hello_android.yaml".to_owned(),
            document: policy,
        },
    )];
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
    let version = match state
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
        .unwrap()
    {
        mttx_depot::DeploymentCreate::Created(deployment) => deployment.version,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    let prepared = prepare_android_compilation(state, &tenant, &config)
        .await
        .expect("policy compilation");
    store_android_compilation(state, &tenant, version, &prepared)
        .await
        .unwrap();
    state
        .depot
        .deployment_approve(
            &tenant,
            version,
            true,
            &Actor::Account {
                email: owner.clone(),
            },
        )
        .await
        .unwrap();
    Setup {
        server,
        tenant,
        owner,
    }
}

fn make_csr() -> (Vec<u8>, String) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let csr = rcgen::CertificateParams::default()
        .serialize_request(&key)
        .unwrap();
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
    pem_to_der(&format!("{first}-----END CERTIFICATE-----"))
}

fn pkce(verifier: &str) -> String {
    use sha2::Digest as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()))
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[tokio::test]
async fn token_enrollment_sync_renewal_unenroll_flow() {
    let setup = setup().await;
    let state = setup.state();
    let tenant = setup.tenant.clone();

    // Discovery
    let (status, body) = setup
        .raw(
            ListenerKind::Normal,
            None,
            Method::GET,
            "/.well-known/mattrax-android-enrollment?domain=acme.example",
            &(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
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
    let start_response: EnrollmentStartResponse = setup
        .post_created(None, "/mdm/v1/enroll/sessions", &start)
        .await;
    let code = start_response
        .code
        .clone()
        .expect("token flow returns code");
    // Repeating start with the same token and key is idempotent.
    let repeat: EnrollmentStartResponse = setup
        .post_created(None, "/mdm/v1/enroll/sessions", &start)
        .await;
    assert_eq!(repeat.session_id, start_response.session_id);
    assert_eq!(repeat.code, start_response.code);

    let complete = EnrollmentCompleteRequest {
        code,
        pkce_verifier: verifier.to_owned(),
    };
    let complete_path = format!(
        "/mdm/v1/enroll/sessions/{}/complete",
        start_response.session_id
    );
    let enrolled: EnrollmentCompleteResponse = setup.post_ok(None, &complete_path, &complete).await;
    assert_eq!(enrolled.tenant_id, tenant);
    assert_eq!(
        enrolled.mode,
        android_dm_policy::ManagementMode::DeviceOwner
    );
    let repeated: EnrollmentCompleteResponse = setup.post_ok(None, &complete_path, &complete).await;
    assert_eq!(repeated.device_id, enrolled.device_id);
    assert_eq!(repeated.certificate_id, enrolled.certificate_id);

    // First sync gets the manifest and all declarations.
    let peer = vec![leaf_der(&enrolled.certificate_chain_pem)];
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
    let sync: SyncResponse = setup.post_ok(Some(&peer), "/mdm/v1/sync", &sync_req).await;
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
    let sync2: SyncResponse = setup.post_ok(Some(&peer), "/mdm/v1/sync", &sync_req2).await;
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
    let pending: RenewCertificateResponse = setup
        .call_ok(
            ListenerKind::Renewal,
            Some(&peer),
            Method::POST,
            "/mdm/v1/certificates/renew",
            &renew,
        )
        .await;

    // Renewal listener exposes no normal routes.
    assert_eq!(
        setup
            .call_status(
                ListenerKind::Renewal,
                Some(&peer),
                Method::POST,
                "/mdm/v1/sync",
                &sync_req2
            )
            .await,
        StatusCode::NOT_FOUND
    );

    // Confirm using the pending certificate; confirmation is idempotent.
    let pending_peer = vec![leaf_der(&pending.certificate_chain_pem)];
    let confirm = ConfirmCertificateRequest {
        certificate_id: pending.certificate_id.clone(),
    };
    let confirmed: android_dm_protocol::ConfirmCertificateResponse = setup
        .post_ok(
            Some(&pending_peer),
            "/mdm/v1/certificates/confirm",
            &confirm,
        )
        .await;
    assert_eq!(confirmed.certificate_id, pending.certificate_id);
    let _: android_dm_protocol::ConfirmCertificateResponse = setup
        .post_ok(
            Some(&pending_peer),
            "/mdm/v1/certificates/confirm",
            &confirm,
        )
        .await;

    // The old certificate is retired and rejected; the new one works.
    assert_eq!(
        setup
            .post_status(Some(&peer), "/mdm/v1/sync", &sync_req2)
            .await,
        StatusCode::FORBIDDEN
    );
    let _: SyncResponse = setup
        .post_ok(Some(&pending_peer), "/mdm/v1/sync", &sync_req2)
        .await;

    // Server-initiated actions are created, listed and cancelled through the admin API.
    let device_id = enrolled.device_id.clone();
    let token = setup.token("devices:read devices:manage").await;
    let device_path = format!("/api/v1/tenants/{tenant}/devices/{device_id}");
    let actions_path = format!("{device_path}/actions");
    let wipe: mttx_api::DeviceAction = setup
        .post_json(&token, &actions_path, serde_json::json!({"type":"wipe"}))
        .await;
    assert_eq!(wipe.action_type, mttx_api::DeviceActionType::Wipe);
    assert!(wipe.requested_at.is_some());
    assert!(wipe.delivered_at.is_none());

    let detail: mttx_api::DeviceDetail = setup.get_json(&token, &device_path).await;
    assert_eq!(detail.summary.actions.len(), 1);
    assert_eq!(detail.summary.actions[0].id, wipe.id);
    assert_eq!(
        detail.summary.actions[0].action_type,
        mttx_api::DeviceActionType::Wipe
    );
    let cancelled: mttx_api::DeviceAction = setup
        .server
        .delete(format!("{actions_path}/{}", wipe.id))
        .bearer(&token)
        .ok()
        .await
        .json();
    assert_eq!(cancelled.id, wipe.id);
    assert!(cancelled.cancelled_at.is_some());

    let queued_action: mttx_api::DeviceAction = setup
        .post_json(
            &token,
            &actions_path,
            serde_json::json!({"type":"unenroll"}),
        )
        .await;
    assert_eq!(
        queued_action.action_type,
        mttx_api::DeviceActionType::Unenroll
    );
    assert_ne!(queued_action.id, wipe.id);
    let sync4: SyncResponse = setup
        .post_ok(Some(&pending_peer), "/mdm/v1/sync", &sync_req2)
        .await;
    let command_id = sync4.commands.first().expect("queued command").id().clone();
    assert_eq!(command_id.as_str(), queued_action.id);
    setup
        .server
        .delete(format!("{actions_path}/{}", queued_action.id))
        .bearer(&token)
        .error(StatusCode::CONFLICT, "action-already-delivered")
        .await;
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
    let _: SyncResponse = setup
        .post_ok(Some(&pending_peer), "/mdm/v1/sync", &ack)
        .await;
    let device = state
        .depot
        .device_get(&tenant, &device_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(device.state, mttx_depot::DeviceState::Unenrolling);

    let report: android_dm_protocol::UnenrollResponse = setup
        .post_ok(
            Some(&pending_peer),
            "/mdm/v1/unenroll/report",
            &serde_json::json!({"reason": "cleanup complete"}),
        )
        .await;
    assert_eq!(report.state, "unenrolled");

    let detail: mttx_api::DeviceDetail = setup.get_json(&token, &device_path).await;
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
    let setup = setup().await;
    let state = setup.state();
    let token = "mtenr_reject_test";
    state
        .depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: mttx_api_backend::crypto::hash_secret(token),
            tenant_id: setup.tenant.clone(),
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
        csr_public_key_sha256: csr_pin,
        pkce_challenge: pkce(verifier),
        state: "s".to_owned(),
        token: Some(token.to_owned()),
        email: None,
    };
    // Wrong mode for token configured for device owner is rejected.
    // mode was None on the token so this is accepted; continue with wrong key.
    let _: EnrollmentStartResponse = setup
        .post_created(None, "/mdm/v1/enroll/sessions", &start)
        .await;
    start.state = "s2".to_owned();
    start.csr_public_key_sha256 = b64url(&[0u8; 32]);
    assert_eq!(
        setup
            .post_status(None, "/mdm/v1/enroll/sessions", &start)
            .await,
        StatusCode::BAD_REQUEST
    );

    // No cert means no sync.
    let sync = SyncRequest {
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: Default::default(),
        command_acks: vec![],
    };
    assert_eq!(
        setup.post_status(None, "/mdm/v1/sync", &sync).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn email_discovery_enrollment_requires_approval_and_browser_code() {
    let setup = setup().await;
    let state = setup.state();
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
    let response: EnrollmentStartResponse = setup
        .post_created(None, "/mdm/v1/enroll/sessions", &start)
        .await;
    assert!(response.authorization_url.is_some());
    assert!(response.code.is_none());
    let session_id = response.session_id.clone();
    let code = mttx_api_backend::enrollment::enrollment_code(state, &session_id);

    // Completing before approval is refused.
    let complete = EnrollmentCompleteRequest {
        code: code.clone(),
        pkce_verifier: verifier.to_owned(),
    };
    let complete_path = format!("/mdm/v1/enroll/sessions/{session_id}/complete");
    assert_eq!(
        setup.post_status(None, &complete_path, &complete).await,
        StatusCode::FORBIDDEN
    );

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
        code,
        pkce_verifier: "wrong-verifier".to_owned(),
    };
    assert_eq!(
        setup.post_status(None, &complete_path, &bad).await,
        StatusCode::BAD_REQUEST
    );

    let enrolled: EnrollmentCompleteResponse = setup.post_ok(None, &complete_path, &complete).await;
    assert_eq!(enrolled.tenant_id, setup.tenant);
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
        setup
            .post_status(None, "/mdm/v1/enroll/sessions", &unknown)
            .await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn admin_enrollment_uses_merged_endpoint_and_config() {
    let setup = setup().await;
    let tenant = setup.tenant.clone();
    let access_token = setup.token(mttx_api::EnrollmentsCreate::NAME).await;
    let path = format!("/api/v1/tenants/{tenant}/enrollments");

    let created: mttx_api::EnrollmentCreated = setup
        .post_json(
            &access_token,
            &path,
            serde_json::json!({"platform":"android"}),
        )
        .await;
    assert_eq!(created.platform, mttx_api::DevicePlatform::Android);
    assert!(created.token.starts_with("mtenr_"));
    assert!(created.url.contains("mode=device_owner"));
    assert!(created.expires_at > Timestamp::now());
    let android = created.android.expect("android details");
    assert_eq!(android.mode, mttx_api::DeviceMode::DeviceOwner);
    assert_eq!(
        android.provisioning_extras.get("mode").map(String::as_str),
        Some("device_owner")
    );
    assert!(created.apple.is_none());

    setup
        .server
        .post(&path)
        .bearer(&access_token)
        .json(&serde_json::json!({"platform":"apple"}))
        .status(StatusCode::CONFLICT)
        .await;
}

async fn enroll_android_device(setup: &Setup) -> String {
    enroll_android_device_in_mode(setup, android_dm_policy::ManagementMode::DeviceOwner).await
}

async fn enroll_android_device_in_mode(
    setup: &Setup,
    mode: android_dm_policy::ManagementMode,
) -> String {
    let now = Timestamp::now();
    let session_id = android_dm_protocol::EnrollmentSessionId::generate();
    let csr = format!("csr-{session_id}");
    setup
        .state()
        .depot
        .enrollment_session_create(mttx_depot::NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: setup.tenant.clone(),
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
        tenant_id: setup.tenant.clone(),
        device_id: Some(device_id.clone()),
        serial: format!("serial-{}", android_dm_protocol::CertificateId::generate()),
        issuer_id: format!("issuer-{}", setup.tenant),
        kind: mttx_depot::CertificateKind::Device,
        certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
            .to_owned(),
        csr_public_key_sha256: Some(csr.clone()),
        issued_at: now,
        expires_at: now.add_days(90),
        activated_at: Some(now),
    };
    let outcome = setup
        .state()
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

async fn create_apple_device(setup: &Setup, id: &str, name: &str) -> String {
    setup
        .state()
        .depot
        .apple_device_authenticate(mttx_depot::AppleAuthenticateInput {
            tenant_id: setup.tenant.clone(),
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
    let setup = setup().await;
    let state = setup.state();
    let tenant = setup.tenant.clone();
    let android1 = enroll_android_device(&setup).await;
    let android2 = enroll_android_device(&setup).await;
    let apple_before = create_apple_device(&setup, "aaa-device", "Before").await;
    let apple_between = create_apple_device(&setup, "mmm-device", "Middle").await;
    let apple_after = create_apple_device(&setup, "zzz-device", "After").await;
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

    let token = setup.token("devices:read").await;
    let mut expected = vec![
        apple_before.clone(),
        apple_between.clone(),
        apple_after,
        android1,
        android2,
    ];
    expected.sort();
    let mut got = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(cursor) => format!("/api/v1/tenants/{tenant}/devices?limit=1&cursor={cursor}"),
            None => format!("/api/v1/tenants/{tenant}/devices?limit=1"),
        };
        let page: mttx_api::DeviceList = setup.get_json(&token, &path).await;
        got.extend(page.items.into_iter().map(|device| device.id));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(got, expected);

    // Apple reports enrolling and unenrolled; Android has neither of those
    // states and Apple has no unenroll-unconfirmed state.
    let page: mttx_api::DeviceList = setup
        .get_json(
            &token,
            &format!("/api/v1/tenants/{tenant}/devices?state=enrolling"),
        )
        .await;
    let mut ids: Vec<_> = page.items.into_iter().map(|device| device.id).collect();
    ids.sort();
    let mut enrolling = vec![apple_before, apple_between];
    enrolling.sort();
    assert_eq!(ids, enrolling);

    let page: mttx_api::DeviceList = setup
        .get_json(
            &token,
            &format!("/api/v1/tenants/{tenant}/devices?state=unenroll_unconfirmed"),
        )
        .await;
    assert!(page.items.is_empty());
}

#[tokio::test]
async fn android_device_actions_capabilities_queue_and_delete() {
    let setup = setup().await;
    let state = setup.state();
    let tenant = setup.tenant.clone();
    let device_id = enroll_android_device(&setup).await;
    let token = setup.token("devices:read devices:manage").await;
    let device_path = format!("/api/v1/tenants/{tenant}/devices/{device_id}");
    let actions_path = format!("{device_path}/actions");

    let detail: mttx_api::DeviceDetail = setup.get_json(&token, &device_path).await;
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

    let problem: mttx_api::Problem = setup
        .server
        .post(&actions_path)
        .bearer(&token)
        .json(&serde_json::json!({"type":"shutdown"}))
        .error(StatusCode::CONFLICT, "action-unsupported")
        .await
        .json();
    assert!(problem.detail.contains("shutdown"));

    setup
        .server
        .post(&actions_path)
        .bearer(&token)
        .json(&serde_json::json!({"type":"lock","message":"Lost"}))
        .error(StatusCode::CONFLICT, "action-unsupported")
        .await;

    let lock: mttx_api::DeviceAction = setup
        .post_json(&token, &actions_path, serde_json::json!({"type":"lock"}))
        .await;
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
            email: setup.owner.clone()
        }
    );
    assert!(lock.pin.is_none());

    setup
        .server
        .post(&actions_path)
        .bearer(&token)
        .json(&serde_json::json!({"type":"lock"}))
        .error(StatusCode::CONFLICT, "action-pending")
        .await;

    let sync: mttx_api::DeviceAction = setup
        .post_json(&token, &actions_path, serde_json::json!({"type":"sync"}))
        .await;
    assert_eq!(sync.action_type, mttx_api::DeviceActionType::Sync);

    let restart: mttx_api::DeviceAction = setup
        .post_json(&token, &actions_path, serde_json::json!({"type":"restart"}))
        .await;
    let cancelled: mttx_api::DeviceAction = setup
        .server
        .delete(format!("{actions_path}/{}", restart.id))
        .bearer(&token)
        .ok()
        .await
        .json();
    assert!(cancelled.cancelled_at.is_some());

    let now = Timestamp::now();
    let device_key = android_dm_protocol::DeviceId::new(&device_id);
    let sync_update = |now: Timestamp, acks: Vec<CommandAck>| DeviceSyncUpdate {
        tenant_id: tenant.clone(),
        device_id: device_key.clone(),
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: android_dm_policy::DeviceFacts::default(),
        command_acks: acks,
        last_error: None,
        now,
    };
    let outcome = state
        .depot
        .device_sync(sync_update(now, Vec::new()))
        .await
        .unwrap()
        .expect("sync outcome");
    assert_eq!(
        outcome.commands,
        vec![
            android_dm_protocol::Command::Lock {
                id: android_dm_protocol::CommandId::new(&lock.id)
            },
            android_dm_protocol::Command::Sync {
                id: android_dm_protocol::CommandId::new(&sync.id)
            },
        ]
    );

    let synced: mttx_api::DeviceAction = setup
        .get_json(&token, &format!("{actions_path}/{}", sync.id))
        .await;
    assert!(synced.delivered_at.is_some());
    assert!(
        synced.completed_at.is_none(),
        "sync completes when the device acknowledges it"
    );
    state
        .depot
        .device_sync(sync_update(
            now,
            vec![CommandAck {
                id: android_dm_protocol::CommandId::new(&sync.id),
                outcome: CommandOutcome::Completed,
                detail: None,
            }],
        ))
        .await
        .unwrap();
    let synced: mttx_api::DeviceAction = setup
        .get_json(&token, &format!("{actions_path}/{}", sync.id))
        .await;
    assert!(synced.completed_at.is_some());

    state
        .depot
        .device_sync(sync_update(
            now.add_seconds(1),
            vec![CommandAck {
                id: android_dm_protocol::CommandId::new(&lock.id),
                outcome: CommandOutcome::Received,
                detail: None,
            }],
        ))
        .await
        .unwrap();
    state
        .depot
        .device_sync(sync_update(
            now.add_seconds(2),
            vec![CommandAck {
                id: android_dm_protocol::CommandId::new(&lock.id),
                outcome: CommandOutcome::Completed,
                detail: None,
            }],
        ))
        .await
        .unwrap();
    let locked: mttx_api::DeviceAction = setup
        .get_json(&token, &format!("{actions_path}/{}", lock.id))
        .await;
    assert!(locked.acknowledged_at.is_some());
    assert!(locked.completed_at.is_some());

    setup
        .server
        .delete(&device_path)
        .bearer(&token)
        .error(StatusCode::CONFLICT, "device-still-managed")
        .await;

    state
        .depot
        .device_report_unenrolled(&tenant, &device_key, Some("done"), now.add_seconds(3))
        .await
        .unwrap();
    setup
        .server
        .delete(&device_path)
        .bearer(&token)
        .no_content()
        .await;
    setup
        .server
        .get(&device_path)
        .bearer(&token)
        .status(StatusCode::NOT_FOUND)
        .await;
    setup
        .server
        .get(format!("{actions_path}/{}", lock.id))
        .bearer(&token)
        .status(StatusCode::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn android_work_profile_actions_allow_lock_and_wipe_not_restart() {
    let setup = setup().await;
    let tenant = setup.tenant.clone();
    let device_id =
        enroll_android_device_in_mode(&setup, android_dm_policy::ManagementMode::WorkProfile).await;
    let token = setup.token("devices:read devices:manage").await;
    let device_path = format!("/api/v1/tenants/{tenant}/devices/{device_id}");
    let actions_path = format!("{device_path}/actions");

    let detail: mttx_api::DeviceDetail = setup.get_json(&token, &device_path).await;
    assert_eq!(
        detail.available_actions,
        vec![
            mttx_api::DeviceActionKind::Sync,
            mttx_api::DeviceActionKind::Lock,
            mttx_api::DeviceActionKind::Wipe,
            mttx_api::DeviceActionKind::Unenroll,
        ]
    );

    setup
        .server
        .post(&actions_path)
        .bearer(&token)
        .json(&serde_json::json!({"type":"restart"}))
        .status(StatusCode::CONFLICT)
        .await;
    let _: mttx_api::DeviceAction = setup
        .post_json(&token, &actions_path, serde_json::json!({"type":"lock"}))
        .await;
}
