//! Android device management fixtures: tenants with Android enrollment
//! configured, simulated devices with real Keystore-like keys, and envelope
//! requests to the management routes.

use crate::util::test_rng;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::envelope;
use android_dm_protocol::{
    DeviceId, EncryptedResponse, EnrollmentCompleteRequest, EnrollmentCompleteResponse,
    EnrollmentSessionId, EnrollmentStartRequest, EnrollmentStartResponse, MDM_PREFIX, SyncRequest,
    pem_b64,
};
use base64::Engine as _;
use bytes::Bytes;
use http::{Method, StatusCode};
use mttx_api_backend::crypto::hash_secret;
use mttx_depot::NewEnrollmentToken;
use mttx_domain::{Email, EntropyRng, SystemEntropy, TenantId, Timestamp};
use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer as _;
use p256::elliptic_curve::Generate as _;
use p256::pkcs8::EncodePublicKey as _;
use serde::Serialize;
use serde_json::{Value, json};

use crate::server::{TestServer, TestTenant};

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
            "domain": android_domain(&tenant.id),
            "android": { "enrollment": { "mode": mode.as_str(), "token_ttl_minutes": 30 } },
        },
        "accounts": [{ "email": tenant.owner.as_str() }],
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
        let signing_key = SigningKey::generate_from_rng(&mut EntropyRng::new(&SystemEntropy));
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
        let signature: p256::ecdsa::Signature = self.signing_key.sign(message);
        envelope::encode_signature(signature.to_der().as_bytes())
    }
}

/// The base64url SHA-256 PKCE challenge for `verifier`.
pub fn pkce_challenge(verifier: &str) -> String {
    use sha2::Digest as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier))
}

/// Everything a device holds while it enrolls.
#[derive(Clone, Debug)]
pub struct EnrollmentStart {
    pub key: DeviceKey,
    pub verifier: String,
    pub state: String,
    pub mode: ManagementMode,
    pub pkce_challenge: String,
    pub token: Option<String>,
    pub email: Option<Email>,
    pub request: EnrollmentStartRequest,
}

impl EnrollmentStart {
    fn new(mode: ManagementMode, token: Option<String>, email: Option<Email>) -> Self {
        let key = DeviceKey::generate();
        let verifier = format!("verifier-{}", crate::new_ulid());
        let state = format!("state-{}", crate::new_ulid());
        let challenge = pkce_challenge(&verifier);
        let transcript = envelope::enrollment_start_transcript(
            mode,
            &key.spki_b64,
            &challenge,
            &state,
            token.as_deref(),
            email.as_ref().map(|email| email.as_str()),
        );
        let request = EnrollmentStartRequest {
            mode,
            device_public_key_spki_b64: key.spki_b64.clone(),
            proof: key.sign(&transcript),
            pkce_challenge: challenge.clone(),
            state: state.clone(),
            token: token.clone(),
            email: email.clone(),
        };
        Self {
            key,
            verifier,
            state,
            mode,
            pkce_challenge: challenge,
            token,
            email,
            request,
        }
    }

    /// Start with an administrator's enrollment token.
    pub fn token(token: &str, mode: ManagementMode) -> Self {
        Self::new(mode, Some(token.to_owned()), None)
    }

    /// Start with email discovery and browser approval.
    pub fn email(email: &str, mode: ManagementMode) -> Self {
        Self::new(mode, None, Some(Email::parse(email).expect("email")))
    }

    pub fn complete_request(
        &self,
        session: &EnrollmentSessionId,
        code: &str,
    ) -> EnrollmentCompleteRequest {
        let transcript = envelope::enrollment_complete_transcript(session, code, &self.verifier);
        EnrollmentCompleteRequest {
            code: code.to_owned(),
            pkce_verifier: self.verifier.clone(),
            proof: self.key.sign(&transcript),
        }
    }

    pub fn resign_complete(
        &self,
        session: &EnrollmentSessionId,
        request: &mut EnrollmentCompleteRequest,
    ) {
        let transcript = envelope::enrollment_complete_transcript(
            session,
            &request.code,
            &request.pkce_verifier,
        );
        request.proof = self.key.sign(&transcript);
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
pub struct MdmRequest<'a> {
    server: &'a TestServer,
    method: Method,
    path: String,
    device: Option<AndroidDevice>,
    body: Bytes,
}

impl MdmRequest<'_> {
    /// Authenticate the request with the device's application-layer envelope.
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
            let issued_at = self.server.state.now();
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
        let response = mttx_api_backend::management::handle_request(
            &self.server.state,
            &self.method,
            &uri,
            &headers,
            body,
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
    pub fn mdm(&self, method: Method, path: impl Into<String>) -> MdmRequest<'_> {
        MdmRequest {
            server: self,
            method,
            path: path.into(),
            device: None,
            body: Bytes::new(),
        }
    }

    pub fn mdm_get(&self, path: impl Into<String>) -> MdmRequest<'_> {
        self.mdm(Method::GET, path)
    }

    pub fn mdm_post(&self, path: impl Into<String>) -> MdmRequest<'_> {
        self.mdm(Method::POST, path)
    }

    pub async fn android_tenant(&self) -> TestTenant {
        let tenant = self.tenant().await;
        let config = android_config(&tenant, ManagementMode::DeviceOwner, vec![camera_policy()]);
        self.deploy(&tenant, &config).await;
        tenant
    }

    pub async fn enrollment_token(
        &self,
        tenant: &TenantId,
        mode: Option<ManagementMode>,
    ) -> String {
        self.enrollment_token_expiring(tenant, mode, crate::now().add_minutes(15))
            .await
    }

    pub async fn enrollment_token_expiring(
        &self,
        tenant: &TenantId,
        mode: Option<ManagementMode>,
        expires_at: Timestamp,
    ) -> String {
        let token = format!("mtenr_test_{}", crate::new_ulid());
        self.depot()
            .enrollment_token_create(NewEnrollmentToken {
                token_sha256: hash_secret(&token),
                tenant_id: tenant.clone(),
                mode,
                expires_at,
                created_at: crate::now(),
            })
            .await
            .expect("create enrollment token");
        token
    }

    pub async fn start_enrollment(&self, start: &EnrollmentStart) -> MdmResponse {
        self.mdm_post(format!("{MDM_PREFIX}/enroll/sessions"))
            .json(&start.request)
            .send()
            .await
    }

    pub async fn complete_enrollment(
        &self,
        session: &EnrollmentSessionId,
        request: &EnrollmentCompleteRequest,
    ) -> MdmResponse {
        self.mdm_post(format!("{MDM_PREFIX}/enroll/sessions/{session}/complete"))
            .json(request)
            .send()
            .await
    }

    pub async fn finish_enrollment(
        &self,
        start: &EnrollmentStart,
        session: &EnrollmentSessionId,
        code: &str,
    ) -> AndroidDevice {
        let request = start.complete_request(session, code);
        let enrolled: EnrollmentCompleteResponse = self
            .complete_enrollment(session, &request)
            .await
            .assert_status(StatusCode::OK)
            .json();
        AndroidDevice {
            id: enrolled.device_id.clone(),
            tenant: enrolled.tenant_id.clone(),
            mode: enrolled.mode,
            key: start.key.clone(),
            enrolled,
            sequence: Arc::new(AtomicU64::new(0)),
        }
    }

    pub async fn enroll_android(&self, tenant: &TestTenant, mode: ManagementMode) -> AndroidDevice {
        let token = self.enrollment_token(&tenant.id, Some(mode)).await;
        let start = EnrollmentStart::token(&token, mode);
        let started: EnrollmentStartResponse = self
            .start_enrollment(&start)
            .await
            .assert_status(StatusCode::CREATED)
            .json();
        let code = started.code.expect("token enrollment returns a code");
        self.finish_enrollment(&start, &started.session_id, &code)
            .await
    }

    pub async fn sync(&self, device: &AndroidDevice, request: &SyncRequest) -> MdmResponse {
        self.mdm_post(format!("{MDM_PREFIX}/sync"))
            .device(device)
            .json(request)
            .send()
            .await
    }
}
