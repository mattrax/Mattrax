//! Android device management fixtures: tenants with Android enrollment
//! configured, simulated devices with real keys and certificates, and calls
//! to the management listener.
//!
//! ```ignore
//! let server = TestServer::new().await;
//! let tenant = server.android_tenant().await;
//! let device = server.enroll_android(&tenant, ManagementMode::DeviceOwner).await;
//! let sync = server.sync(&device, device.sync_request()).await;
//! ```

use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{
    CertificateId, DeviceId, EnrollmentCompleteRequest, EnrollmentCompleteResponse,
    EnrollmentSessionId, EnrollmentStartRequest, EnrollmentStartResponse, MDM_PREFIX, SyncRequest,
    pem_b64,
};
use base64::Engine as _;
use bytes::Bytes;
use http::{Method, StatusCode};
use mttx_api_backend::crypto::hash_secret;
use mttx_api_backend::management::{ListenerKind, handle_request};
use mttx_depot::NewEnrollmentToken;
use mttx_domain::{Email, TenantId, Timestamp};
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

/// A P-256 key a simulated device enrolls with. Only the CSR leaves the
/// "device"; the management listener never sees the private key.
#[derive(Clone, Debug)]
pub struct DeviceKey {
    pub csr_der: Vec<u8>,
    /// Base64url SHA-256 of the CSR public key.
    pub pin: String,
}

impl DeviceKey {
    pub fn generate() -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
        let csr = rcgen::CertificateParams::default()
            .serialize_request(&key)
            .expect("CSR");
        let csr_der = csr.der().to_vec();
        let pin = mttx_api_backend::pki::csr_spki_pin(&csr_der).expect("CSR pin");
        Self { csr_der, pin }
    }

    pub fn csr_b64(&self) -> String {
        pem_b64::encode(&self.csr_der)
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
    pub request: EnrollmentStartRequest,
}

impl EnrollmentStart {
    fn new(mode: ManagementMode, token: Option<String>, email: Option<Email>) -> Self {
        let key = DeviceKey::generate();
        let verifier = format!("verifier-{}", ulid::Ulid::generate());
        let request = EnrollmentStartRequest {
            mode,
            csr_der_b64: key.csr_b64(),
            csr_public_key_sha256: key.pin.clone(),
            pkce_challenge: pkce_challenge(&verifier),
            state: format!("state-{}", ulid::Ulid::generate()),
            token,
            email,
        };
        Self {
            key,
            verifier,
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

    pub fn complete_request(&self, code: &str) -> EnrollmentCompleteRequest {
        EnrollmentCompleteRequest {
            code: code.to_owned(),
            pkce_verifier: self.verifier.clone(),
        }
    }
}

/// An enrolled Android device holding its client certificate.
#[derive(Clone, Debug)]
pub struct AndroidDevice {
    pub id: DeviceId,
    pub tenant: TenantId,
    pub mode: ManagementMode,
    pub certificate_id: CertificateId,
    /// DER of the leaf certificate the device presents over mTLS.
    pub cert: Vec<u8>,
    pub key: DeviceKey,
    pub enrolled: EnrollmentCompleteResponse,
}

impl AndroidDevice {
    /// Facts of an Android 14 device in the device's mode.
    pub fn facts(&self) -> DeviceFacts {
        DeviceFacts {
            os_version: Some("14".to_owned()),
            sdk_int: Some(34),
            management_mode: Some(self.mode),
            capabilities: Default::default(),
        }
    }

    /// A first sync: no tokens, no statuses, no acknowledgements.
    pub fn sync_request(&self) -> SyncRequest {
        SyncRequest {
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: self.facts(),
            command_acks: Vec::new(),
        }
    }

    /// The admin API path of this device.
    pub fn api_path(&self) -> String {
        format!("/api/v1/tenants/{}/devices/{}", self.tenant, self.id)
    }
}

/// The DER of the first certificate in a PEM chain.
pub fn leaf_der(chain_pem: &str) -> Vec<u8> {
    let body: String = chain_pem
        .split("-----END CERTIFICATE-----")
        .next()
        .expect("PEM chain")
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .expect("PEM base64")
}

/// A request to the Android management listener.
#[must_use = "call .send().await to run the request"]
pub struct MdmRequest<'a> {
    server: &'a TestServer,
    kind: ListenerKind,
    method: Method,
    path: String,
    cert: Option<Vec<u8>>,
    body: Bytes,
}

impl MdmRequest<'_> {
    /// Send the request to the renewal listener instead of the normal one.
    pub fn renewal(mut self) -> Self {
        self.kind = ListenerKind::Renewal;
        self
    }

    /// Present `der` as the mTLS client certificate.
    pub fn client_cert(mut self, der: &[u8]) -> Self {
        self.cert = Some(der.to_vec());
        self
    }

    /// Present the device's current client certificate.
    pub fn device(self, device: &AndroidDevice) -> Self {
        self.client_cert(&device.cert)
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
        let peer = self.cert.map(|cert| vec![cert]);
        let response = handle_request(
            &self.server.state,
            self.kind,
            peer.as_deref(),
            &self.method,
            &uri,
            &headers,
            self.body,
        )
        .await;
        let status = response.status();
        let headers = response.headers().clone();
        let body = http_body_util::BodyExt::collect(response.into_body())
            .await
            .expect("read body")
            .to_bytes();
        MdmResponse {
            method: self.method,
            path: self.path,
            status,
            headers,
            body,
        }
    }
}

/// A response from the management listener.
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

    /// Fail unless the response has `status` and a problem body with
    /// `"code": code`.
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
    /// A request to the normal management listener, without a client
    /// certificate.
    pub fn mdm(&self, method: Method, path: impl Into<String>) -> MdmRequest<'_> {
        MdmRequest {
            server: self,
            kind: ListenerKind::Normal,
            method,
            path: path.into(),
            cert: None,
            body: Bytes::new(),
        }
    }

    pub fn mdm_get(&self, path: impl Into<String>) -> MdmRequest<'_> {
        self.mdm(Method::GET, path)
    }

    pub fn mdm_post(&self, path: impl Into<String>) -> MdmRequest<'_> {
        self.mdm(Method::POST, path)
    }

    /// A tenant whose active deployment enables device owner enrollment,
    /// serves discovery for [`android_domain`] and applies [`camera_policy`].
    pub async fn android_tenant(&self) -> TestTenant {
        let tenant = self.tenant().await;
        let config = android_config(&tenant, ManagementMode::DeviceOwner, vec![camera_policy()]);
        self.deploy(&tenant, &config).await;
        tenant
    }

    /// Store a one-time enrollment token valid for 15 minutes. `mode` limits
    /// which mode it may enroll; `None` allows both.
    pub async fn enrollment_token(
        &self,
        tenant: &TenantId,
        mode: Option<ManagementMode>,
    ) -> String {
        self.enrollment_token_expiring(tenant, mode, Timestamp::now().add_minutes(15))
            .await
    }

    pub async fn enrollment_token_expiring(
        &self,
        tenant: &TenantId,
        mode: Option<ManagementMode>,
        expires_at: Timestamp,
    ) -> String {
        let token = format!("mtenr_test_{}", ulid::Ulid::generate());
        self.depot()
            .enrollment_token_create(NewEnrollmentToken {
                token_sha256: hash_secret(&token),
                tenant_id: tenant.clone(),
                mode,
                expires_at,
                created_at: Timestamp::now(),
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

    /// Finish an enrollment whose session has a code, returning the device.
    pub async fn finish_enrollment(
        &self,
        start: &EnrollmentStart,
        session: &EnrollmentSessionId,
        code: &str,
    ) -> AndroidDevice {
        let enrolled: EnrollmentCompleteResponse = self
            .complete_enrollment(session, &start.complete_request(code))
            .await
            .assert_status(StatusCode::OK)
            .json();
        AndroidDevice {
            id: enrolled.device_id.clone(),
            tenant: enrolled.tenant_id.clone(),
            mode: enrolled.mode,
            certificate_id: enrolled.certificate_id.clone(),
            cert: leaf_der(&enrolled.certificate_chain_pem),
            key: start.key.clone(),
            enrolled,
        }
    }

    /// Enroll a new device in `mode` with a fresh enrollment token.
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

    /// Sync as `device` with its current certificate.
    pub async fn sync(&self, device: &AndroidDevice, request: &SyncRequest) -> MdmResponse {
        self.mdm_post(format!("{MDM_PREFIX}/sync"))
            .device(device)
            .json(request)
            .send()
            .await
    }
}
