//! Android device management fixtures: tenants with Android enrollment
//! configured, simulated devices with real Keystore-like keys, and envelope
//! requests to the management routes.

use crate::util::test_rng;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::envelope;
use android_dm_protocol::{
    DeviceDescriptor, DeviceId, EncryptedResponse, EnrollmentCompleteRequest,
    EnrollmentCompleteResponse, EnrollmentStartRequest, EnrollmentStartResponse, MDM_PREFIX,
    SyncRequest, pem_b64,
};
use bytes::Bytes;
use http::{Method, StatusCode};
use mttx_domain::{Email, EntropyRng, SystemEntropy, TenantId};
use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer as _;
use p256::elliptic_curve::Generate as _;
use p256::pkcs8::EncodePublicKey as _;
use serde::Serialize;
use serde_json::{Value, json};

use crate::server::{TestServer, TestTenant};
use crate::util::PUBLIC_URL;
use mttx_api_backend::http::sign_in::handoffs::HANDOFF_COOKIE;
use mttx_api_backend::identity::sso::BINDING_COOKIE;
use mttx_api_backend::state::ApiState;
use ruse::test::TestResponse;

/// The value of query parameter `key` in a response's `Location`.
fn location_query(response: &TestResponse, key: &str) -> String {
    let location = response.header("location").expect("redirect location");
    let query = location
        .split_once('?')
        .map(|(_, query)| query)
        .unwrap_or("");
    query
        .split('&')
        .find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == key).then(|| value.to_owned())
        })
        .unwrap_or_else(|| panic!("{key} missing from {location}"))
}

/// The policy every [`TestServer::android_tenant`] deploys: three settings,
/// active on Android 11 and later.
pub fn camera_policy() -> Value {
    android_policy(
        "policies/camera.yaml",
        Some(json!({ "os_version": ">= 11" })),
        json!({
            "cameraDisabled": true,
            "statusBarDisabled": true,
            "encryptionPolicy": "ENABLED",
        }),
    )
}

/// One `policies:` entry of a resolved configuration.
pub fn android_policy(source: &str, conditions: Option<Value>, settings: Value) -> Value {
    let mut document = json!({ "type": "android", "payload": settings });
    if let Some(conditions) = conditions {
        document["conditions"] = conditions;
    }
    json!({ "source": source, "document": document })
}

/// The discovery domain [`TestServer::android_tenant`] configures for `tenant`.
pub fn android_domain(tenant: &TenantId) -> String {
    format!(
        "{}.example.test",
        tenant.as_str().to_ascii_lowercase().replace('_', "-")
    )
}

/// A configuration with Android enrollment in `mode`, the tenant's discovery
/// domain and `policies`.
pub fn android_config(tenant: &TestTenant, mode: ManagementMode, policies: Vec<Value>) -> Value {
    json!({
        "tenant": {
            "id": tenant.id.as_str(),
            "name": "Acme",
            "android": { "enrollment": { "mode": mode.as_str() } },
            "access": [{ "provider": "mattrax", "email": tenant.owner.as_str(), "role": "administrator" }],
        },
        "policies": policies,
    })
}

/// A P-256 key a simulated device enrolls with. The private key never leaves
/// the simulated device.
#[derive(Clone)]
pub struct DeviceKey {
    signing_key: SigningKey,
    pub spki_b64: String,
    pub pin: String,
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceKey").field("pin", &self.pin).finish()
    }
}

impl DeviceKey {
    pub fn generate() -> Self {
        Self::generate_from(&SystemEntropy)
    }

    /// A key drawn from `entropy`, so a seeded world gets the same keys every run.
    pub fn generate_from(entropy: &dyn mttx_domain::Entropy) -> Self {
        let signing_key = SigningKey::generate_from_rng(&mut EntropyRng::new(entropy));
        let der = signing_key
            .verifying_key()
            .to_public_key_der()
            .expect("SPKI");
        let spki_b64 = pem_b64::encode(der.as_bytes());
        let pin = envelope::spki_pin_b64(&spki_b64).expect("pin");
        Self {
            signing_key,
            spki_b64,
            pin,
        }
    }

    pub fn sign(&self, message: &[u8]) -> String {
        envelope::encode_signature(&self.sign_der(message))
    }

    /// DER ECDSA signature over `message`.
    pub fn sign_der(&self, message: &[u8]) -> Vec<u8> {
        let signature: p256::ecdsa::Signature = self.signing_key.sign(message);
        signature.to_der().as_bytes().to_vec()
    }

    pub fn public_key(&self) -> p256::PublicKey {
        p256::PublicKey::from_sec1_bytes(
            self.signing_key
                .verifying_key()
                .to_sec1_point(false)
                .as_bytes(),
        )
        .expect("P-256 point")
    }
}

/// What a device holds while it enrolls: its key, the enrollment it asks for and
/// the device it describes.
#[derive(Clone, Debug)]
pub struct EnrollmentStart {
    pub key: DeviceKey,
    pub mode: ManagementMode,
    pub tenant: Option<TenantId>,
    pub email: Option<Email>,
    pub device: DeviceDescriptor,
}

impl EnrollmentStart {
    fn new(mode: ManagementMode, tenant: Option<TenantId>, email: Option<Email>) -> Self {
        Self {
            key: DeviceKey::generate(),
            mode,
            tenant,
            email,
            device: DeviceDescriptor {
                model: "Google Pixel 8".to_owned(),
                os: "Android 15 (SDK 35)".to_owned(),
            },
        }
    }

    /// Start with an enrollment URL's tenant ID.
    pub fn tenant(tenant: &str, mode: ManagementMode) -> Self {
        Self::new(
            mode,
            Some(TenantId::parse(tenant).expect("tenant ID")),
            None,
        )
    }

    /// Start with email discovery and browser handoff.
    pub fn email(email: &str, mode: ManagementMode) -> Self {
        Self::new(mode, None, Some(Email::parse(email).expect("email")))
    }

    /// The start request, with the proof signed by the device key over the canonical transcript.
    pub fn request(&self) -> EnrollmentStartRequest {
        let spki = self.key.spki_b64.clone();
        let transcript = envelope::enrollment_start_transcript(
            self.mode,
            &spki,
            &self.device,
            self.tenant.as_ref(),
            self.email.as_ref().map(|email| email.as_str()),
        );
        EnrollmentStartRequest {
            mode: self.mode,
            device_public_key_spki_b64: spki,
            device: self.device.clone(),
            proof: self.key.sign(&transcript),
            tenant: self.tenant.clone(),
            email: self.email.clone(),
        }
    }
}

/// An enrolled Android device holding its key and server key.
#[derive(Clone, Debug)]
pub struct AndroidDevice {
    pub id: DeviceId,
    pub tenant: TenantId,
    pub mode: ManagementMode,
    pub key: DeviceKey,
    pub enrolled: EnrollmentCompleteResponse,
    sequence: Arc<AtomicU64>,
}

impl AndroidDevice {
    pub fn facts(&self) -> DeviceFacts {
        DeviceFacts {
            os_version: Some("14".to_owned()),
            sdk_int: Some(34),
            management_mode: Some(self.mode),
            capabilities: Default::default(),
        }
    }

    pub fn sync_request(&self) -> SyncRequest {
        SyncRequest {
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: self.facts(),
            command_acks: Vec::new(),
        }
    }

    pub fn api_path(&self) -> String {
        format!("/api/v1/tenants/{}/devices/{}", self.tenant, self.id)
    }

    fn next_sequence(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::SeqCst) + 1
    }
}

/// A request to the Android management routes.
#[must_use = "call .send().await to run the request"]
pub struct MdmRequest {
    state: Arc<ApiState>,
    authority: mttx_authz::Authority,
    method: Method,
    path: String,
    device: Option<AndroidDevice>,
    peer: Option<IpAddr>,
    body: Bytes,
}

impl MdmRequest {
    /// Authenticate the request with the device's application-layer envelope.
    pub fn from_peer(mut self, peer: IpAddr) -> Self {
        self.peer = Some(peer);
        self
    }

    pub fn device(mut self, device: &AndroidDevice) -> Self {
        self.device = Some(device.clone());
        self
    }

    pub fn json(mut self, body: impl Serialize) -> Self {
        self.body = Bytes::from(serde_json::to_vec(&body).expect("serialize JSON body"));
        self
    }

    pub fn body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = body.into();
        self
    }

    pub async fn send(self) -> MdmResponse {
        let uri: http::Uri = format!("https://mdm.test{}", self.path)
            .parse()
            .expect("management URI");
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        let mut body = self.body;
        let mut response_key = None;
        let mut context_hash = None;
        if let Some(device) = &self.device {
            let issued_at = self.state.now();
            let sequence = device.next_sequence();
            let mut prepared = envelope::prepare_device_request(
                &mut test_rng(),
                &device.enrolled.server_public_key_spki_b64,
                &device.tenant,
                &device.id,
                &device.enrolled.server_key_id,
                self.method.as_str(),
                &self.path,
                issued_at,
                sequence,
                &body,
            )
            .expect("prepare envelope");
            let signature = device.key.sign(&prepared.signature_message);
            envelope::finish_device_request(&mut prepared, &signature);
            response_key = Some(prepared.response_key);
            context_hash = Some(prepared.context_hash);
            if self.method == Method::GET {
                let encoded =
                    pem_b64::encode(&serde_json::to_vec(&prepared.request).expect("json"));
                headers.insert(
                    http::HeaderName::from_static("x-mattrax-envelope"),
                    http::HeaderValue::from_str(&encoded).expect("header"),
                );
                body = Bytes::new();
            } else {
                body = Bytes::from(serde_json::to_vec(&prepared.request).expect("json"));
            }
        }
        let response = mttx_api_backend::http::management::handle_request(
            &self.state,
            &self.method,
            &uri,
            &headers,
            self.peer,
            body,
            self.authority.clone(),
        )
        .await;
        let status = response.status();
        let headers = response.headers().clone();
        let mut body = response.into_body().collect().await.expect("read body");
        if let (Some(response_key), Some(context_hash)) = (response_key, context_hash)
            && let Ok(sealed) = serde_json::from_slice::<EncryptedResponse>(&body)
            && let Ok(plaintext) = envelope::open_response(&response_key, &context_hash, &sealed)
        {
            body = Bytes::from(plaintext);
        }
        MdmResponse {
            method: self.method,
            path: self.path,
            status,
            headers,
            body,
        }
    }
}

/// A response from the management routes.
#[derive(Debug)]
pub struct MdmResponse {
    pub method: Method,
    pub path: String,
    pub status: StatusCode,
    pub headers: http::HeaderMap,
    pub body: Bytes,
}

impl MdmResponse {
    #[track_caller]
    pub fn assert_status(self, status: StatusCode) -> Self {
        assert_eq!(
            self.status,
            status,
            "{} {} returned {}: {}",
            self.method,
            self.path,
            self.status,
            self.text()
        );
        self
    }

    #[track_caller]
    pub fn assert_error(self, status: StatusCode, code: &str) -> Self {
        let response = self.assert_status(status);
        let body = response.json_value();
        assert_eq!(
            body.get("code").and_then(Value::as_str),
            Some(code),
            "{} {} returned the wrong error: {body}",
            response.method,
            response.path
        );
        response
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    #[track_caller]
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "{} {} returned invalid JSON ({error}): {}",
                self.method,
                self.path,
                self.text()
            )
        })
    }

    #[track_caller]
    pub fn json_value(&self) -> Value {
        self.json()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

impl TestServer {
    pub fn mdm(&self, method: Method, path: impl Into<String>) -> MdmRequest {
        MdmRequest {
            state: Arc::clone(&self.state),
            authority: self.authority(),
            method,
            path: path.into(),
            device: None,
            peer: None,
            body: Bytes::new(),
        }
    }

    pub fn mdm_get(&self, path: impl Into<String>) -> MdmRequest {
        self.mdm(Method::GET, path)
    }

    pub fn mdm_post(&self, path: impl Into<String>) -> MdmRequest {
        self.mdm(Method::POST, path)
    }

    pub async fn android_tenant(&self) -> TestTenant {
        let tenant = self.tenant().await;
        let config = android_config(&tenant, ManagementMode::DeviceOwner, vec![camera_policy()]);
        self.deploy(&tenant, &config).await;
        tenant
    }

    /// Start an enrollment. The device's proof is checked against its own key.
    pub async fn start_enrollment(&self, start: &EnrollmentStart) -> MdmResponse {
        self.mdm_post(format!("{MDM_PREFIX}/enroll/sessions"))
            .json(start.request())
            .send()
            .await
    }

    /// Confirm an enrollment in the browser: sign in as `email` through the fake
    /// issuer, then confirm with the code the device shows. `ownership` is
    /// `"self"` or `"shared"`. Needs [`TestServerBuilder::fake_oidc`].
    pub async fn confirm_enrollment(
        &self,
        handoff: &str,
        user_code: &str,
        email: &Email,
        ownership: &str,
    ) -> TestResponse {
        let fake = self
            .oidc
            .as_ref()
            .expect("build the server with fake_oidc() to confirm enrollments");
        let start = self
            .post("/internal/auth/sso/start")
            .header("origin", PUBLIC_URL)
            .json(json!({ "provider": "mattrax", "return_to": "/", "handoff": handoff }))
            .send()
            .await
            .assert_status(StatusCode::SEE_OTHER);
        let binding = start
            .cookie(BINDING_COOKIE)
            .expect("sign-in binding cookie");
        let nonce = location_query(&start, "nonce");
        let state = location_query(&start, "state");
        fake.set_claims(
            json!({ "aud": self.server_key_id().await, "sub": email.as_str(), "name": "Person" }),
        );
        fake.set_identity(Some(&nonce), email.as_str(), true);
        let callback = self
            .get(format!("/auth/sso/callback?code=code-1&state={state}"))
            .header("cookie", format!("{BINDING_COOKIE}={binding}"))
            .send()
            .await
            .assert_status(StatusCode::SEE_OTHER);
        let handoff_cookie = callback.cookie(HANDOFF_COOKIE).expect("handoff cookie");
        self.post(format!("/internal/handoffs/{handoff}/confirm"))
            .header("cookie", format!("{HANDOFF_COOKIE}={handoff_cookie}"))
            .header("origin", PUBLIC_URL)
            .json(json!({ "user_code": user_code, "ownership": ownership }))
            .send()
            .await
    }

    /// Complete a confirmed enrollment with a proof signed by `key`.
    pub async fn complete_enrollment(
        &self,
        tenant: &TenantId,
        session_id: &str,
        key: &DeviceKey,
    ) -> MdmResponse {
        let signing_input = envelope::enrollment_proof_signing_input(session_id, &key.public_key())
            .expect("proof signing input");
        let proof = envelope::assemble_enrollment_proof(
            &signing_input,
            &key.sign_der(signing_input.as_bytes()),
        )
        .expect("assemble proof");
        self.mdm_post(format!(
            "{MDM_PREFIX}/enroll/sessions/{session_id}/complete"
        ))
        .json(EnrollmentCompleteRequest {
            tenant_id: tenant.clone(),
            proof,
        })
        .send()
        .await
    }

    /// Enroll an Android device in `tenant` with `mode`, through the full flow:
    /// start with the tenant's ID, confirm as its owner, and complete.
    /// Needs [`TestServerBuilder::fake_oidc`].
    pub async fn enroll_android(&self, tenant: &TestTenant, mode: ManagementMode) -> AndroidDevice {
        let start = EnrollmentStart::tenant(tenant.id.as_str(), mode);
        let started: EnrollmentStartResponse = self
            .start_enrollment(&start)
            .await
            .assert_status(StatusCode::OK)
            .json();
        self.confirm_enrollment(
            started.session_id.as_str(),
            &started.user_code,
            &tenant.owner,
            "self",
        )
        .await
        .assert_status(StatusCode::OK);
        let enrolled: EnrollmentCompleteResponse = self
            .complete_enrollment(&tenant.id, started.session_id.as_str(), &start.key)
            .await
            .assert_status(StatusCode::OK)
            .json();
        AndroidDevice {
            id: enrolled.device_id.clone(),
            tenant: enrolled.tenant_id.clone(),
            mode: enrolled.mode,
            key: start.key,
            enrolled,
            sequence: Arc::new(AtomicU64::new(0)),
        }
    }

    pub async fn sync(&self, device: &AndroidDevice, request: &SyncRequest) -> MdmResponse {
        self.mdm_post(format!("{MDM_PREFIX}/sync"))
            .device(device)
            .json(request)
            .send()
            .await
    }
}
