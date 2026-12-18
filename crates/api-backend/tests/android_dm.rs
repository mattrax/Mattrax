//! Integration tests for the Android device management channel.

#![allow(clippy::unwrap_used)]

use android_dm_declarations::{DeclarationState, DeclarationStatus, StatusReport};
use android_dm_policy::ManagementMode::{DeviceOwner as DO, WorkProfile as WP};
use android_dm_policy::{
    Conditions, DeviceFacts, ManagementMode, PolicyDocument, PolicyPayload, PolicyPlatform,
};
use android_dm_protocol::CommandOutcome::{Completed as CCompleted, Received as CReceived};
use android_dm_protocol::*;
use backend::management::ListenerKind::{Normal as LNormal, Renewal as LRenewal};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode as Code};
use mttx_api::*;
use mttx_api::{
    DeviceAction as DA, DeviceActionKind as AK, DeviceActionType as AT, DeviceDetail as DD,
    DevicePlatform as DP,
};
use mttx_api_backend as backend;
use mttx_api_backend::android_deploy::{prepare_android_compilation, store_android_compilation};
use mttx_api_backend::management::{ListenerKind, handle_request};
use mttx_api_backend::state::ApiState;
use mttx_config_schema::*;
use mttx_depot::*;
use mttx_domain::{Actor, Email, Sha256, TenantId, Timestamp};
use mttx_testkit::TestServer;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn ts() -> Timestamp {
    Timestamp::now()
}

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
    async fn get_json<T: DeserializeOwned>(&self, tk: &str, path: &str) -> T {
        self.server.get(path).bearer(tk).ok().await.json()
    }
    async fn post_json<T: DeserializeOwned>(&self, tk: &str, path: &str, body: Value) -> T {
        self.server
            .post(path)
            .bearer(tk)
            .json(&body)
            .created()
            .await
            .json()
    }

    async fn delete(&self, tk: &str, path: &str) -> mttx_testkit::TestResponse {
        self.server.delete(path).bearer(tk).send().await
    }

    async fn post_error(&self, tk: &str, path: &str, body: Value, code: &str) {
        self.server
            .post(path)
            .bearer(tk)
            .json(&body)
            .error(Code::CONFLICT, code)
            .await;
    }

    async fn post_status_error(&self, tk: &str, path: &str, body: Value, status: Code) {
        self.server
            .post(path)
            .bearer(tk)
            .json(&body)
            .status(status)
            .await;
    }

    async fn raw(
        &self,
        kind: ListenerKind,
        peer: Option<&[Vec<u8>]>,
        method: Method,
        path: &str,
        body: &impl serde::Serialize,
    ) -> (Code, Bytes) {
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
        expected: Code,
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
        self.expect_json(Code::OK, LNormal, peer, Method::POST, path, body)
            .await
    }
    async fn post_created<T: DeserializeOwned>(
        &self,
        peer: Option<&[Vec<u8>]>,
        path: &str,
        body: &impl serde::Serialize,
    ) -> T {
        self.expect_json(Code::CREATED, LNormal, peer, Method::POST, path, body)
            .await
    }
    async fn post_status(
        &self,
        peer: Option<&[Vec<u8>]>,
        path: &str,
        body: &impl serde::Serialize,
    ) -> Code {
        self.raw(LNormal, peer, Method::POST, path, body).await.0
    }
    async fn call_ok<T: DeserializeOwned>(
        &self,
        kind: ListenerKind,
        peer: Option<&[Vec<u8>]>,
        method: Method,
        path: &str,
        body: &impl serde::Serialize,
    ) -> T {
        self.expect_json(Code::OK, kind, peer, method, path, body)
            .await
    }
    async fn call_status(
        &self,
        kind: ListenerKind,
        peer: Option<&[Vec<u8>]>,
        method: Method,
        path: &str,
        body: &impl serde::Serialize,
    ) -> Code {
        self.raw(kind, peer, method, path, body).await.0
    }
}

async fn setup() -> Setup {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let (o, t) = (tenant.owner, tenant.id);
    let st = &server.state;
    st.depot
        .tenant_domain_set(&t, Some("acme.example"))
        .await
        .unwrap();

    // Stage, compile and activate a deployment with one Android policy.
    let mut cons = std::collections::BTreeMap::new();
    cons.insert("os_version".into(), Value::String(">= 11".into()));
    let mut settings = std::collections::BTreeMap::new();
    settings.insert("cameraDisabled".into(), Value::Bool(true));
    settings.insert("statusBarDisabled".into(), Value::Bool(true));
    settings.insert("encryptionPolicy".into(), Value::String("ENABLED".into()));
    let policy = PolicyDocument {
        platform: PolicyPlatform::Android,
        id: None,
        conditions: Some(Conditions { constraints: cons }),
        payload: PolicyPayload { settings },
    };
    let mut config = mttx_testkit::minimal_config(&t, &o);
    config.tenant.server = Some("http://mattrax.test".into());
    config.tenant.domain = Some(Text::Plain("acme.example".into()));
    config.tenant.android = Some(AndroidConfig {
        enrollment: Some(AndroidEnrollment {
            mode: AndroidEnrollmentMode::DeviceOwner,
            token_ttl_minutes: Some(30),
        }),
    });
    config.policies = vec![PolicyEntry::Android(AndroidPolicy {
        source: "policies/hello_android.yaml".into(),
        document: policy,
    })];
    let bytes = serde_json::to_vec(&config).unwrap();
    let sha = Sha256::from_bytes(&bytes);
    let key = backend::state::config_key(&t, &sha);
    st.storage.put(&key, &bytes).await.unwrap();
    let actor = Actor::Account { email: o.clone() };
    let deployment = NewDeployment {
        config: sha,
        message: Some("android test".into()),
        secrets: vec![],
        files: vec![],
        accounts: vec![o.clone()],
        warnings: vec![],
    };
    let dc = |dep| st.depot.deployment_create(&t, dep, &actor);
    let r = dc(deployment).await.unwrap();
    let version = match r {
        DeploymentCreate::Created(d) => d.version,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    let prepared = prepare_android_compilation(st, &t, &config).await.unwrap();
    store_android_compilation(st, &t, version, &prepared)
        .await
        .unwrap();
    let ap = |v| st.depot.deployment_approve(&t, v, true, &actor);
    ap(version).await.unwrap();
    Setup {
        server,
        tenant: t,
        owner: o,
    }
}

fn make_csr() -> (Vec<u8>, String) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let csr = rcgen::CertificateParams::default()
        .serialize_request(&key)
        .unwrap();
    let der = csr.der().to_vec();
    let pin = backend::pki::csr_spki_pin(&der).unwrap();
    (der, pin)
}

fn pem_to_der(pem: &str) -> Vec<u8> {
    let body: String = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect::<Vec<_>>()
        .join("");
    STANDARD.decode(body.trim()).unwrap()
}

fn leaf_der(chain_pem: &str) -> Vec<u8> {
    let first = chain_pem.split("-----END CERTIFICATE-----").next().unwrap();
    pem_to_der(&format!("{first}-----END CERTIFICATE-----"))
}

fn pkce(verifier: &str) -> String {
    use sha2::Digest as _;
    URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
}

fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

#[tokio::test]
async fn token_enrollment_sync_renewal_unenroll_flow() {
    let s = setup().await;
    let st = s.state();
    let t = s.tenant.clone();

    // Discovery
    let dpath = "/.well-known/mattrax-android-enrollment?domain=acme.example";
    let (status, body) = s.raw(LNormal, None, Method::GET, dpath, &()).await;
    assert_eq!(status, Code::OK);
    let doc: DiscoveryDocument = serde_json::from_slice(&body).unwrap();
    assert!(doc.tenant_id == t && doc.server_url == "https://localhost:9443");
    assert!(!doc.root_ca_spki_sha256.is_empty());

    // Enrollment token flow
    let tk = "mtenr_test_token_value";
    st.depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: backend::crypto::hash_secret(tk),
            tenant_id: t.clone(),
            mode: Some(DO),
            expires_at: ts().add_minutes(15),
            created_at: ts(),
        })
        .await
        .unwrap();
    let (csr_der, csr_pin) = make_csr();
    let verifier = "pkce-verifier-value-that-is-long-enough";
    let start = EnrollmentStartRequest {
        mode: DO,
        csr_der_b64: STANDARD.encode(&csr_der),
        csr_public_key_sha256: csr_pin.clone(),
        pkce_challenge: pkce(verifier),
        state: "state-123".into(),
        token: Some(tk.to_owned()),
        email: None,
    };
    let spath = "/mdm/v1/enroll/sessions";
    let sresp: EnrollmentStartResponse = s.post_created(None, spath, &start).await;
    let code = sresp.code.clone().unwrap();
    // Repeating start with the same token and key is idempotent.
    let repeat: EnrollmentStartResponse = s.post_created(None, spath, &start).await;
    assert!(repeat.session_id == sresp.session_id && repeat.code == sresp.code);

    let complete = EnrollmentCompleteRequest {
        code,
        pkce_verifier: verifier.to_owned(),
    };
    let cpath = format!("{spath}/{}/complete", sresp.session_id);
    let enrolled: EnrollmentCompleteResponse = s.post_ok(None, &cpath, &complete).await;
    assert!(enrolled.tenant_id == t && enrolled.mode == DO);
    let repeated: EnrollmentCompleteResponse = s.post_ok(None, &cpath, &complete).await;
    assert!(
        repeated.device_id == enrolled.device_id
            && repeated.certificate_id == enrolled.certificate_id
    );

    // First sync gets the manifest and all declarations.
    let syncp = "/mdm/v1/sync";
    let peer = vec![leaf_der(&enrolled.certificate_chain_pem)];
    let facts = DeviceFacts {
        os_version: Some("14".into()),
        sdk_int: Some(34),
        management_mode: Some(DO),
        capabilities: Default::default(),
    };
    let sync_req = SyncRequest {
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: facts.clone(),
        command_acks: vec![],
    };
    let sync: SyncResponse = s.post_ok(Some(&peer), syncp, &sync_req).await;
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
    let sreport = StatusReport::new(
        manifest
            .declarations
            .iter()
            .map(|r| DeclarationStatus {
                id: r.id.clone(),
                token: r.token.clone(),
                state: DeclarationState::Applied,
            })
            .collect(),
    );
    let sync_req2 = SyncRequest {
        manifest_token: Some(manifest.token.clone()),
        status_token: Some(sreport.token.clone()),
        statuses: Some(sreport.statuses.clone()),
        facts: facts.clone(),
        command_acks: vec![],
    };
    let sync2: SyncResponse = s.post_ok(Some(&peer), syncp, &sync_req2).await;
    assert!(matches!(sync2.manifest, ManifestChange::Unchanged { .. }));
    assert!(!sync2.request_status && sync2.status_ack == sreport.token);

    // Renewal: submit a new CSR with the active cert, receive pending cert.
    let (new_csr, new_pin) = make_csr();
    let renew = RenewCertificateRequest {
        csr_der_b64: STANDARD.encode(&new_csr),
        csr_public_key_sha256: new_pin,
        current_certificate_id: Some(enrolled.certificate_id.clone()),
    };
    let rpath = "/mdm/v1/certificates/renew";
    let pending: RenewCertificateResponse = s
        .call_ok(LRenewal, Some(&peer), Method::POST, rpath, &renew)
        .await;

    // Renewal listener exposes no normal routes.
    assert!(
        s.call_status(LRenewal, Some(&peer), Method::POST, syncp, &sync_req2)
            .await
            == Code::NOT_FOUND
    );

    // Confirm using the pending certificate; confirmation is idempotent.
    let ppeer = vec![leaf_der(&pending.certificate_chain_pem)];
    let confirm = ConfirmCertificateRequest {
        certificate_id: pending.certificate_id.clone(),
    };
    let confirmp = "/mdm/v1/certificates/confirm";
    let confirmed: ConfirmCertificateResponse = s.post_ok(Some(&ppeer), confirmp, &confirm).await;
    assert_eq!(confirmed.certificate_id, pending.certificate_id);
    let _: ConfirmCertificateResponse = s.post_ok(Some(&ppeer), confirmp, &confirm).await;

    // The old certificate is retired and rejected; the new one works.
    assert!(s.post_status(Some(&peer), syncp, &sync_req2).await == Code::FORBIDDEN);
    let _: SyncResponse = s.post_ok(Some(&ppeer), syncp, &sync_req2).await;

    // Server-initiated actions are created, listed and cancelled through the admin API.
    let did = enrolled.device_id.clone();
    let tk = s.token("devices:read devices:manage").await;
    let dpath = format!("/api/v1/tenants/{t}/devices/{did}");
    let apath = format!("{dpath}/actions");
    let wipe: DA = s.post_json(&tk, &apath, json!({"type":"wipe"})).await;
    assert!(
        wipe.action_type == AT::Wipe && wipe.requested_at.is_some() && wipe.delivered_at.is_none()
    );
    let detail: DD = s.get_json(&tk, &dpath).await;
    assert!(detail.summary.actions.len() == 1 && detail.summary.actions[0].id == wipe.id);
    assert_eq!(detail.summary.actions[0].action_type, AT::Wipe);
    let wp = format!("{apath}/{}", wipe.id);
    let cancelled: DA = s.delete(&tk, &wp).await.ok().json();
    assert!(cancelled.id == wipe.id && cancelled.cancelled_at.is_some());

    let qact: DA = s.post_json(&tk, &apath, json!({"type":"unenroll"})).await;
    assert!(qact.action_type == AT::Unenroll && qact.id != wipe.id);
    let sync4: SyncResponse = s.post_ok(Some(&ppeer), syncp, &sync_req2).await;
    let command_id = sync4.commands.first().unwrap().id().clone();
    assert_eq!(command_id.as_str(), qact.id);
    let delp = format!("{apath}/{}", qact.id);
    s.delete(&tk, &delp)
        .await
        .assert_error(Code::CONFLICT, "action-already-delivered");
    let ack = SyncRequest {
        manifest_token: Some(manifest.token.clone()),
        status_token: Some(sreport.token.clone()),
        statuses: None,
        facts: facts.clone(),
        command_acks: vec![CommandAck {
            id: command_id.clone(),
            outcome: CReceived,
            detail: None,
        }],
    };
    let _: SyncResponse = s.post_ok(Some(&ppeer), syncp, &ack).await;
    let device = st.depot.device_get(&t, &did).await.unwrap().unwrap();
    assert_eq!(device.state, DeviceState::Unenrolling);

    let report: UnenrollResponse = s
        .post_ok(
            Some(&ppeer),
            "/mdm/v1/unenroll/report",
            &json!({"reason": "cleanup complete"}),
        )
        .await;
    assert_eq!(report.state, "unenrolled");

    let detail: DD = s.get_json(&tk, &dpath).await;
    let action = detail
        .summary
        .actions
        .iter()
        .find(|a| a.id == qact.id)
        .unwrap();
    assert!(action.acknowledged_at.is_some() && action.completed_at.is_some());
}

#[tokio::test]
async fn enrollment_rejects_mismatched_keys_and_bad_pkce() {
    let s = setup().await;
    let st = s.state();
    let tk = "mtenr_reject_test";
    let tok = |t| st.depot.enrollment_token_create(t);
    tok(NewEnrollmentToken {
        token_sha256: backend::crypto::hash_secret(tk),
        tenant_id: s.tenant.clone(),
        mode: None,
        expires_at: ts().add_minutes(15),
        created_at: ts(),
    })
    .await
    .unwrap();
    let (csr_der, csr_pin) = make_csr();
    let verifier = "another-pkce-verifier-value-long-enough";
    let mut start = EnrollmentStartRequest {
        mode: WP,
        csr_der_b64: STANDARD.encode(&csr_der),
        csr_public_key_sha256: csr_pin,
        pkce_challenge: pkce(verifier),
        state: "s".into(),
        token: Some(tk.to_owned()),
        email: None,
    };
    let sp = "/mdm/v1/enroll/sessions";
    let _: EnrollmentStartResponse = s.post_created(None, sp, &start).await;
    start.state = "s2".into();
    start.csr_public_key_sha256 = b64url(&[0u8; 32]);
    assert!(s.post_status(None, sp, &start).await == Code::BAD_REQUEST);

    // No cert means no sync.
    let sync = SyncRequest {
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: Default::default(),
        command_acks: vec![],
    };
    assert!(s.post_status(None, "/mdm/v1/sync", &sync).await == Code::UNAUTHORIZED);
}

#[tokio::test]
async fn email_discovery_enrollment_requires_approval_and_browser_code() {
    let s = setup().await;
    let st = s.state();
    let (csr_der, csr_pin) = make_csr();
    let verifier = "email-flow-pkce-verifier-long-enough";
    let sp = "/mdm/v1/enroll/sessions";
    let start = EnrollmentStartRequest {
        mode: WP,
        csr_der_b64: STANDARD.encode(&csr_der),
        csr_public_key_sha256: csr_pin,
        pkce_challenge: pkce(verifier),
        state: "email-state".into(),
        token: None,
        email: Some(Email::parse("alice@acme.example").unwrap()),
    };
    let response: EnrollmentStartResponse = s.post_created(None, sp, &start).await;
    assert!(response.authorization_url.is_some() && response.code.is_none());
    let session_id = response.session_id.clone();
    let code = backend::enrollment::enrollment_code(st, &session_id);
    let complete = EnrollmentCompleteRequest {
        code: code.clone(),
        pkce_verifier: verifier.to_owned(),
    };
    let cpath = format!("{sp}/{session_id}/complete");
    assert!(s.post_status(None, &cpath, &complete).await == Code::FORBIDDEN);

    // The browser approval page records the approver and code hash.
    let approver = Email::parse("admin@acme.example").unwrap();
    let hash = backend::enrollment::enrollment_code_hash(&code);
    let authorized = st
        .depot
        .enrollment_session_authorize(&session_id, hash, &approver, ts())
        .await
        .unwrap();
    assert!(authorized.is_some());
    let bad = EnrollmentCompleteRequest {
        code,
        pkce_verifier: "wrong-verifier".into(),
    };
    assert!(s.post_status(None, &cpath, &bad).await == Code::BAD_REQUEST);

    let enrolled: EnrollmentCompleteResponse = s.post_ok(None, &cpath, &complete).await;
    assert!(enrolled.tenant_id == s.tenant && enrolled.mode == WP);

    // A second email start for an unknown domain is refused.
    let mut unknown = start;
    let (other_csr, other_pin) = make_csr();
    unknown.csr_der_b64 = STANDARD.encode(&other_csr);
    unknown.csr_public_key_sha256 = other_pin;
    unknown.pkce_challenge = pkce("other-verifier");
    unknown.email = Some(Email::parse("alice@unknown.example").unwrap());
    assert!(s.post_status(None, sp, &unknown).await == Code::NOT_FOUND);
}

#[tokio::test]
async fn admin_enrollment_uses_merged_endpoint_and_config() {
    let s = setup().await;
    let t = s.tenant.clone();
    let token = s.token(EnrollmentsCreate::NAME).await;
    let path = format!("/api/v1/tenants/{t}/enrollments");
    let created: EnrollmentCreated = s
        .post_json(&token, &path, json!({"platform":"android"}))
        .await;
    assert!(created.platform == DP::Android && created.token.starts_with("mtenr_"));
    assert!(created.url.contains("mode=device_owner") && created.expires_at > ts());
    let android = created.android.unwrap();
    assert_eq!(android.mode, DeviceMode::DeviceOwner);
    assert!(android.provisioning_extras.get("mode").map(String::as_str) == Some("device_owner"));
    assert!(created.apple.is_none());
    s.post_status_error(&token, &path, json!({"platform":"apple"}), Code::CONFLICT)
        .await;
}

async fn enroll_android_device(s: &Setup) -> String {
    enroll_android_device_in_mode(s, DO).await
}

async fn enroll_android_device_in_mode(s: &Setup, mode: ManagementMode) -> String {
    let now = ts();
    let session_id = EnrollmentSessionId::generate();
    let csr = format!("csr-{session_id}");
    s.state()
        .depot
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: s.tenant.clone(),
            mode,
            csr_public_key_sha256: csr.clone(),
            pkce_challenge: "challenge".into(),
            state: "state".into(),
            token_sha256: None,
            email: None,
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await
        .unwrap();
    let did = DeviceId::generate();
    let certificate = NewIssuedCertificate {
        id: CertificateId::generate(),
        tenant_id: s.tenant.clone(),
        device_id: Some(did.clone()),
        serial: format!("serial-{}", CertificateId::generate()),
        issuer_id: format!("issuer-{}", s.tenant),
        kind: CertificateKind::Device,
        certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
            .to_owned(),
        csr_public_key_sha256: Some(csr.clone()),
        issued_at: now,
        expires_at: now.add_days(90),
        activated_at: Some(now),
    };
    let outcome = s
        .state()
        .depot
        .enrollment_complete(EnrollmentCompletion {
            session_id,
            device_id: did,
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
        EnrollmentCompleteOutcome::Enrolled { device, .. } => device.id.to_string(),
        other => panic!("unexpected enrollment outcome: {other:?}"),
    }
}

async fn create_apple_device(s: &Setup, id: &str, name: &str) -> String {
    s.state()
        .depot
        .apple_device_authenticate(AppleAuthenticateInput {
            tenant_id: s.tenant.clone(),
            new_device_id: id.to_owned(),
            udid: format!("UDID-{id}"),
            certificate_id: format!("cert-{id}"),
            enrollment_id: None,
            device_name: Some(name.to_owned()),
            model: Some("iPhone15,2".into()),
            model_identifier: None,
            product_name: Some("iPhone".into()),
            os_version: Some("18.1".into()),
            build_version: None,
            serial_number: Some(format!("SER-{id}")),
            now: ts(),
        })
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn list_devices_paginates_and_filters_across_platforms() {
    let s = setup().await;
    let st = s.state();
    let t = s.tenant.clone();
    let a1 = enroll_android_device(&s).await;
    let a2 = enroll_android_device(&s).await;
    let before = create_apple_device(&s, "aaa-device", "Before").await;
    let between = create_apple_device(&s, "mmm-device", "Middle").await;
    let after = create_apple_device(&s, "zzz-device", "After").await;
    st.depot
        .apple_device_set_state(&t, &after, AppleDeviceState::Unenrolled, ts())
        .await
        .unwrap();
    let tk = s.token("devices:read").await;
    let mut expected = vec![before.clone(), between.clone(), after, a1, a2];
    expected.sort();
    let mut got = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(c) => format!("/api/v1/tenants/{t}/devices?limit=1&cursor={c}"),
            None => format!("/api/v1/tenants/{t}/devices?limit=1"),
        };
        let page: DeviceList = s.get_json(&tk, &path).await;
        got.extend(page.items.into_iter().map(|d| d.id));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(got, expected);

    // Apple reports enrolling and unenrolled; Android has neither of those
    // states and Apple has no unenroll-unconfirmed state.
    let ep = format!("/api/v1/tenants/{t}/devices?state=enrolling");
    let page: DeviceList = s.get_json(&tk, &ep).await;
    let mut ids: Vec<_> = page.items.into_iter().map(|d| d.id).collect();
    ids.sort();
    let mut enrolling = vec![before, between];
    enrolling.sort();
    assert_eq!(ids, enrolling);
    let up = format!("/api/v1/tenants/{t}/devices?state=unenroll_unconfirmed");
    let page: DeviceList = s.get_json(&tk, &up).await;
    assert!(page.items.is_empty());
}

#[tokio::test]
async fn android_device_actions_capabilities_queue_and_delete() {
    let s = setup().await;
    let st = s.state();
    let t = s.tenant.clone();
    let did = enroll_android_device(&s).await;
    let tk = s.token("devices:read devices:manage").await;
    let dpath = format!("/api/v1/tenants/{t}/devices/{did}");
    let apath = format!("{dpath}/actions");
    let detail: DD = s.get_json(&tk, &dpath).await;
    assert_eq!(
        detail.available_actions,
        vec![AK::Sync, AK::Restart, AK::Lock, AK::Wipe, AK::Unenroll]
    );

    let problem: Problem = s
        .server
        .post(&apath)
        .bearer(&tk)
        .json(&json!({"type":"shutdown"}))
        .error(Code::CONFLICT, "action-unsupported")
        .await
        .json();
    assert!(problem.detail.contains("shutdown"));
    s.post_error(
        &tk,
        &apath,
        json!({"type":"lock","message":"Lost"}),
        "action-unsupported",
    )
    .await;
    let lock: DA = s.post_json(&tk, &apath, json!({"type":"lock"})).await;
    assert!(
        lock.action_type
            == AT::Lock {
                message: None,
                phone_number: None
            }
    );
    assert!(
        lock.requested_by
            == Actor::Account {
                email: s.owner.clone()
            }
    );
    assert!(lock.pin.is_none());
    s.post_error(&tk, &apath, json!({"type":"lock"}), "action-pending")
        .await;
    let sync: DA = s.post_json(&tk, &apath, json!({"type":"sync"})).await;
    assert!(sync.action_type == AT::Sync);
    let restart: DA = s.post_json(&tk, &apath, json!({"type":"restart"})).await;
    let rp = format!("{apath}/{}", restart.id);
    let cancelled: DA = s.delete(&tk, &rp).await.ok().json();
    assert!(cancelled.cancelled_at.is_some());

    let now = ts();
    let device_key = DeviceId::new(&did);
    let supd = |now: Timestamp, acks: Vec<CommandAck>| DeviceSyncUpdate {
        tenant_id: t.clone(),
        device_id: device_key.clone(),
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: DeviceFacts::default(),
        command_acks: acks,
        last_error: None,
        now,
    };
    let sync_depot = |now, acks| st.depot.device_sync(supd(now, acks));
    let outcome = sync_depot(now, Vec::new()).await.unwrap().unwrap();
    assert_eq!(
        outcome.commands,
        vec![
            Command::Lock {
                id: CommandId::new(&lock.id)
            },
            Command::Sync {
                id: CommandId::new(&sync.id)
            }
        ]
    );
    let synced: DA = s.get_json(&tk, &format!("{apath}/{}", sync.id)).await;
    assert!(synced.delivered_at.is_some() && synced.completed_at.is_none());
    sync_depot(
        now,
        vec![CommandAck {
            id: CommandId::new(&sync.id),
            outcome: CCompleted,
            detail: None,
        }],
    )
    .await
    .unwrap();
    let synced: DA = s.get_json(&tk, &format!("{apath}/{}", sync.id)).await;
    assert!(synced.completed_at.is_some());
    sync_depot(
        now.add_seconds(1),
        vec![CommandAck {
            id: CommandId::new(&lock.id),
            outcome: CReceived,
            detail: None,
        }],
    )
    .await
    .unwrap();
    sync_depot(
        now.add_seconds(2),
        vec![CommandAck {
            id: CommandId::new(&lock.id),
            outcome: CCompleted,
            detail: None,
        }],
    )
    .await
    .unwrap();
    let locked: DA = s.get_json(&tk, &format!("{apath}/{}", lock.id)).await;
    assert!(locked.acknowledged_at.is_some() && locked.completed_at.is_some());

    s.delete(&tk, &dpath)
        .await
        .assert_error(Code::CONFLICT, "device-still-managed");
    st.depot
        .device_report_unenrolled(&t, &device_key, Some("done"), now.add_seconds(3))
        .await
        .unwrap();
    s.delete(&tk, &dpath).await.no_content();
    s.server
        .get(&dpath)
        .bearer(&tk)
        .status(Code::NOT_FOUND)
        .await;
    s.server
        .get(format!("{apath}/{}", lock.id))
        .bearer(&tk)
        .status(Code::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn android_work_profile_actions_allow_lock_and_wipe_not_restart() {
    let s = setup().await;
    let t = s.tenant.clone();
    let did = enroll_android_device_in_mode(&s, WP).await;
    let tk = s.token("devices:read devices:manage").await;
    let dpath = format!("/api/v1/tenants/{t}/devices/{did}");
    let apath = format!("{dpath}/actions");
    let detail: DD = s.get_json(&tk, &dpath).await;
    assert!(detail.available_actions == vec![AK::Sync, AK::Lock, AK::Wipe, AK::Unenroll]);
    s.server
        .post(&apath)
        .bearer(&tk)
        .json(&json!({"type":"restart"}))
        .status(Code::CONFLICT)
        .await;
    let _: DA = s.post_json(&tk, &apath, json!({"type":"lock"})).await;
}
