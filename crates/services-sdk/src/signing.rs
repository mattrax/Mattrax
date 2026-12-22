//! ML-DSA-65 request signing for the Mattrax services API.
//!
//! The canonical string and headers match `apps/landing/src/services/signing.ts`, and both
//! sides are checked against `tests/fixtures/request_signature.json`.

use std::fmt;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use ml_dsa::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _};
use ml_dsa::{B32, EncodedVerifyingKey, Keypair as _, MlDsa65, Signature, VerifyingKey};
use mttx_domain::{Clock, Entropy, EntropyRng};
use mttx_egress::{Egress, Policy, Request};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::generated::types;

pub const SIGNATURE_DOMAIN: &str = "MATTRAX-SERVICES-SIG-V1";
pub const PUBLIC_KEY_BYTES: usize = 1952;
pub const SIGNATURE_BYTES: usize = 3309;

/// A request signing failure, raise before the request leaves the process.
#[derive(Debug)]
pub struct SigningError(String);

impl fmt::Display for SigningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SigningError {}

/// A tenant link or new-link ML-DSA-65 key pair.
#[derive(Clone)]
pub struct SigningKey {
    key: ml_dsa::SigningKey<MlDsa65>,
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningKey").finish_non_exhaustive()
    }
}

impl SigningKey {
    /// Generate a key from 32 bytes of injected entropy, so it can always be exported as PKCS#8.
    pub fn generate(entropy: &dyn Entropy) -> Self {
        let mut seed = [0u8; 32];
        entropy.fill_bytes(&mut seed);
        Self {
            key: ml_dsa::SigningKey::from_seed(&B32::from(seed)),
        }
    }

    /// Derive a key deterministically from a 32-byte FIPS 204 seed.
    pub fn from_seed(seed: &[u8]) -> Result<Self, SigningError> {
        let seed = B32::try_from(seed).map_err(|_| {
            SigningError(format!("an ML-DSA-65 seed is 32 bytes, got {}", seed.len()))
        })?;
        Ok(Self {
            key: ml_dsa::SigningKey::from_seed(&seed),
        })
    }

    /// Load a key stored as PKCS#8 DER.
    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self, SigningError> {
        let key = ml_dsa::SigningKey::from_pkcs8_der(der)
            .map_err(|_| SigningError("invalid ML-DSA-65 PKCS#8 private key".to_owned()))?;
        Ok(Self { key })
    }

    /// Load a key stored as base64 PKCS#8 DER, as used by server config.
    pub fn from_pkcs8_base64(encoded: &str) -> Result<Self, SigningError> {
        let der = STANDARD
            .decode(encoded.trim())
            .map_err(|_| SigningError("invalid base64 ML-DSA-65 PKCS#8 private key".to_owned()))?;
        Self::from_pkcs8_der(&der)
    }

    /// Export the key as PKCS#8 DER (the seed encoding).
    pub fn to_pkcs8_der(&self) -> Result<Vec<u8>, SigningError> {
        self.key
            .to_pkcs8_der()
            .map(|document| document.as_bytes().to_vec())
            .map_err(|_| SigningError("could not export ML-DSA-65 private key".to_owned()))
    }

    /// Export the key as base64 PKCS#8 DER, for server config.
    pub fn to_pkcs8_base64(&self) -> Result<String, SigningError> {
        self.to_pkcs8_der().map(|der| STANDARD.encode(der))
    }

    /// The raw 1952-byte public key.
    pub fn public_key_raw(&self) -> Vec<u8> {
        let bytes = self.key.verifying_key().encode().to_vec();
        debug_assert_eq!(bytes.len(), PUBLIC_KEY_BYTES);
        bytes
    }

    /// Standard base64 of the raw public key, as sent in Worker request bodies.
    pub fn public_key_base64(&self) -> String {
        STANDARD.encode(self.public_key_raw())
    }

    /// `sha256:` plus the lowercase hex SHA-256 of the raw public key.
    pub fn fingerprint(&self) -> String {
        format!(
            "sha256:{}",
            hex::encode(Sha256::digest(self.public_key_raw()))
        )
    }

    /// Sign `message` with pure ML-DSA-65 and an empty context string, using the injected entropy for the signature's randomness.
    pub fn sign(&self, message: &[u8], entropy: &dyn Entropy) -> Result<Vec<u8>, SigningError> {
        self.key
            .expanded_key()
            .sign_randomized(message, &[], &mut EntropyRng::new(entropy))
            .map(|signature| signature.encode().to_vec())
            .map_err(|_| SigningError("could not sign request".to_owned()))
    }
}

/// SHA-256 of a request body, lowercase hex.
pub fn body_sha256(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}

/// Build the canonical string signed by a Services request.
pub fn canonical_request(
    method: &str,
    target: &str,
    timestamp: &str,
    request_id: &str,
    body_sha256: &str,
    key_id: &str,
) -> String {
    [
        SIGNATURE_DOMAIN,
        &method.to_ascii_uppercase(),
        target,
        timestamp,
        request_id,
        body_sha256,
        key_id,
    ]
    .join("\n")
}

/// Verify a pure ML-DSA-65 signature over `message` with a raw public key.
pub fn verify_ml_dsa_65(
    public_key_raw: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<(), SigningError> {
    let public_key = EncodedVerifyingKey::<MlDsa65>::try_from(public_key_raw)
        .map_err(|_| SigningError("ML-DSA-65 public key must be 1952 bytes".to_owned()))?;
    if signature.len() != SIGNATURE_BYTES {
        return Err(SigningError(
            "ML-DSA-65 signature must be 3309 bytes".to_owned(),
        ));
    }
    let signature = Signature::<MlDsa65>::try_from(signature)
        .map_err(|_| SigningError("invalid ML-DSA-65 signature".to_owned()))?;
    if VerifyingKey::<MlDsa65>::decode(&public_key).verify_with_context(message, &[], &signature) {
        Ok(())
    } else {
        Err(SigningError("invalid ML-DSA-65 signature".to_owned()))
    }
}

/// The Worker's stable error codes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    InvalidRequest,
    InvalidTemplateParams,
    SignatureInvalid,
    Unauthenticated,
    BillingRequired,
    LinkRevoked,
    LinkNotActive,
    LinkKeyReplaced,
    CodeInvalid,
    Forbidden,
    LinkNotFound,
    RequestIdReused,
    RequestInProgress,
    PublicKeyInUse,
    KeyMismatch,
    TooLarge,
    RateLimited,
    ServicesUnavailable,
    Other(String),
}

impl ErrorCode {
    pub fn parse(code: &str) -> Self {
        match code {
            "invalid_request" => Self::InvalidRequest,
            "invalid_template_params" => Self::InvalidTemplateParams,
            "signature_invalid" => Self::SignatureInvalid,
            "unauthenticated" => Self::Unauthenticated,
            "billing_required" => Self::BillingRequired,
            "link_revoked" => Self::LinkRevoked,
            "link_not_active" => Self::LinkNotActive,
            "link_key_replaced" => Self::LinkKeyReplaced,
            "code_invalid" => Self::CodeInvalid,
            "forbidden" => Self::Forbidden,
            "link_not_found" => Self::LinkNotFound,
            "request_id_reused" => Self::RequestIdReused,
            "request_in_progress" => Self::RequestInProgress,
            "public_key_in_use" => Self::PublicKeyInUse,
            "key_mismatch" => Self::KeyMismatch,
            "too_large" => Self::TooLarge,
            "rate_limited" => Self::RateLimited,
            "services_unavailable" => Self::ServicesUnavailable,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::InvalidTemplateParams => "invalid_template_params",
            Self::SignatureInvalid => "signature_invalid",
            Self::Unauthenticated => "unauthenticated",
            Self::BillingRequired => "billing_required",
            Self::LinkRevoked => "link_revoked",
            Self::LinkNotActive => "link_not_active",
            Self::LinkKeyReplaced => "link_key_replaced",
            Self::CodeInvalid => "code_invalid",
            Self::Forbidden => "forbidden",
            Self::LinkNotFound => "link_not_found",
            Self::RequestIdReused => "request_id_reused",
            Self::RequestInProgress => "request_in_progress",
            Self::PublicKeyInUse => "public_key_in_use",
            Self::KeyMismatch => "key_mismatch",
            Self::TooLarge => "too_large",
            Self::RateLimited => "rate_limited",
            Self::ServicesUnavailable => "services_unavailable",
            Self::Other(code) => code,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The wire error shape; `message` is optional because proxies may omit it.
#[derive(serde::Deserialize)]
struct ApiErrorBody {
    code: String,
    #[serde(default)]
    message: String,
}

/// Anything that can go wrong in a signed Services call.
#[derive(Debug)]
pub enum SignedError {
    Api {
        status: StatusCode,
        code: ErrorCode,
        message: String,
        retry_after: Option<String>,
        billing_status: Option<String>,
    },
    Transport(mttx_egress::Error),
    Decode(serde_json::Error),
    Signing(SigningError),
}

impl SignedError {
    pub fn code(&self) -> Option<&ErrorCode> {
        match self {
            Self::Api { code, .. } => Some(code),
            _ => None,
        }
    }

    pub fn billing_status(&self) -> Option<&str> {
        match self {
            Self::Api { billing_status, .. } => billing_status.as_deref(),
            _ => None,
        }
    }

    pub fn retry_after(&self) -> Option<&str> {
        match self {
            Self::Api { retry_after, .. } => retry_after.as_deref(),
            _ => None,
        }
    }
}

impl fmt::Display for SignedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api {
                status,
                code,
                message,
                ..
            } => write!(f, "{code} ({status}): {message}"),
            Self::Transport(error) => write!(f, "Mattrax Services request failed: {error}"),
            Self::Decode(error) => write!(f, "could not decode Mattrax Services response: {error}"),
            Self::Signing(error) => write!(f, "could not sign Mattrax Services request: {error}"),
        }
    }
}

impl std::error::Error for SignedError {}

impl From<mttx_egress::Error> for SignedError {
    fn from(error: mttx_egress::Error) -> Self {
        Self::Transport(error)
    }
}

/// A successful response body and its `Mattrax-Billing-Status` header.
#[derive(Clone, Debug)]
pub struct ApiResponse<T> {
    pub value: T,
    pub billing_status: Option<String>,
}

/// The clock, entropy and outbound HTTP a Services client runs on.
#[derive(Clone)]
pub struct Transport {
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
}

/// A Services client that signs every request with one ML-DSA-65 key.
#[derive(Clone)]
pub struct SignedClient {
    base_url: String,
    key: SigningKey,
    key_id: String,
    server_version: Option<String>,
    transport: Transport,
}

impl fmt::Debug for SignedClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignedClient")
            .field("base_url", &self.base_url)
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

impl SignedClient {
    /// Sign as an existing link (`X-Mattrax-Key-Id: tl_...`).
    pub fn for_link(
        base_url: &str,
        key: SigningKey,
        link_id: impl Into<String>,
        server_version: Option<String>,
        transport: Transport,
    ) -> Self {
        Self::with_key_id(base_url, key, link_id.into(), server_version, transport)
    }

    /// Sign link creation or re-keying with a new key (key ID is its fingerprint).
    pub fn for_new_key(
        base_url: &str,
        key: SigningKey,
        server_version: Option<String>,
        transport: Transport,
    ) -> Self {
        let key_id = key.fingerprint();
        Self::with_key_id(base_url, key, key_id, server_version, transport)
    }

    /// Sign Cloud platform calls (`X-Mattrax-Key-Id: platform:<n>`).
    pub fn for_platform(
        base_url: &str,
        key: SigningKey,
        key_id: impl Into<String>,
        server_version: Option<String>,
        transport: Transport,
    ) -> Self {
        Self::with_key_id(base_url, key, key_id.into(), server_version, transport)
    }

    fn with_key_id(
        base_url: &str,
        key: SigningKey,
        key_id: String,
        server_version: Option<String>,
        transport: Transport,
    ) -> Self {
        Self {
            base_url: base_url.trim().trim_end_matches('/').to_owned(),
            key,
            key_id,
            server_version,
            transport,
        }
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn key(&self) -> &SigningKey {
        &self.key
    }

    pub async fn create_link(
        &self,
        request_id: Option<&str>,
        body: &types::CreateLinkRequest,
    ) -> Result<ApiResponse<types::CreateLinkResponse>, SignedError> {
        self.call(
            Method::POST,
            "/services/api/v1/tenant-links",
            request_id,
            Some(body),
        )
        .await
    }

    pub async fn rekey_link(
        &self,
        link_id: &str,
        request_id: Option<&str>,
        body: &types::RekeyLinkRequest,
    ) -> Result<ApiResponse<types::RekeyLinkResponse>, SignedError> {
        self.call(
            Method::POST,
            &format!("/services/api/v1/tenant-links/{link_id}/rekey"),
            request_id,
            Some(body),
        )
        .await
    }

    pub async fn get_tenant(
        &self,
        request_id: Option<&str>,
    ) -> Result<ApiResponse<types::TenantResponse>, SignedError> {
        self.call(
            Method::GET,
            "/services/api/v1/tenants/me",
            request_id,
            None::<&()>,
        )
        .await
    }

    pub async fn unlink_tenant(
        &self,
        request_id: Option<&str>,
    ) -> Result<ApiResponse<()>, SignedError> {
        self.call::<(), ()>(
            Method::DELETE,
            "/services/api/v1/tenants/me",
            request_id,
            None,
        )
        .await
    }

    pub async fn sign_apns_csr(
        &self,
        request_id: &str,
        body: &types::SignApnsCsrRequest,
    ) -> Result<ApiResponse<types::SignApnsCsrResponse>, SignedError> {
        self.call(
            Method::POST,
            "/services/api/v1/tenants/me/apns/sign",
            Some(request_id),
            Some(body),
        )
        .await
    }

    pub async fn send_email(
        &self,
        request_id: Option<&str>,
        body: &types::SendEmailRequest,
    ) -> Result<ApiResponse<types::SendEmailResponse>, SignedError> {
        self.call(
            Method::POST,
            "/services/api/v1/tenants/me/email",
            request_id,
            Some(body),
        )
        .await
    }

    pub async fn create_hosted_link(
        &self,
        request_id: Option<&str>,
        body: &types::CreateHostedLinkRequest,
    ) -> Result<ApiResponse<types::CreateHostedLinkResponse>, SignedError> {
        self.call(
            Method::POST,
            "/services/api/v1/internal/cloud/tenants",
            request_id,
            Some(body),
        )
        .await
    }

    pub async fn create_hosted_checkout(
        &self,
        link_id: &str,
        request_id: Option<&str>,
    ) -> Result<ApiResponse<types::CheckoutResponse>, SignedError> {
        self.call(
            Method::POST,
            &format!("/services/api/v1/internal/cloud/tenants/{link_id}/checkout"),
            request_id,
            None::<&()>,
        )
        .await
    }

    pub async fn create_hosted_portal(
        &self,
        link_id: &str,
        request_id: Option<&str>,
    ) -> Result<ApiResponse<types::PortalResponse>, SignedError> {
        self.call(
            Method::POST,
            &format!("/services/api/v1/internal/cloud/tenants/{link_id}/portal"),
            request_id,
            None::<&()>,
        )
        .await
    }

    pub async fn rekey_hosted_link(
        &self,
        link_id: &str,
        request_id: Option<&str>,
        body: &types::RekeyHostedLinkRequest,
    ) -> Result<ApiResponse<types::RekeyLinkResponse>, SignedError> {
        self.call(
            Method::POST,
            &format!("/services/api/v1/internal/cloud/tenants/{link_id}/rekey"),
            request_id,
            Some(body),
        )
        .await
    }

    pub async fn report_hosted_usage(
        &self,
        link_id: &str,
        request_id: Option<&str>,
        body: &types::ReportHostedUsageRequest,
    ) -> Result<ApiResponse<types::ReportHostedUsageResponse>, SignedError> {
        self.call(
            Method::PUT,
            &format!("/services/api/v1/internal/cloud/tenants/{link_id}/usage"),
            request_id,
            Some(body),
        )
        .await
    }

    async fn call<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        method: Method,
        target: &str,
        request_id: Option<&str>,
        body: Option<&B>,
    ) -> Result<ApiResponse<T>, SignedError> {
        let body_bytes = match body {
            Some(body) => Some(serde_json::to_vec(body).map_err(|error| {
                SignedError::Signing(SigningError(format!(
                    "could not encode request body: {error}"
                )))
            })?),
            None => None,
        };
        let body_slice = body_bytes.as_deref().unwrap_or(&[]);
        let hash = body_sha256(body_slice);
        let timestamp = self.unix_now()?.to_string();
        let request_id = match request_id {
            Some(id) => id.to_owned(),
            None => self.random_request_id(),
        };
        let canonical = canonical_request(
            method.as_str(),
            target,
            &timestamp,
            &request_id,
            &hash,
            &self.key_id,
        );
        let signature = self
            .key
            .sign(canonical.as_bytes(), &*self.transport.entropy)
            .map_err(SignedError::Signing)?;
        let authorization = format!(
            "Mattrax-Signature ml-dsa-65={}",
            URL_SAFE_NO_PAD.encode(signature)
        );

        let url = Url::parse(&format!("{}{}", self.base_url, target)).map_err(|error| {
            SignedError::Transport(mttx_egress::Error::new(format!(
                "invalid Mattrax Services URL: {error}"
            )))
        })?;
        let mut headers = vec![
            ("accept", "application/json".to_owned()),
            ("x-mattrax-key-id", self.key_id.clone()),
            ("x-mattrax-request-id", request_id),
            ("x-mattrax-timestamp", timestamp),
            ("authorization", authorization),
        ];
        if let Some(version) = &self.server_version {
            headers.push(("x-mattrax-server-version", version.clone()));
        }
        if body_bytes.is_some() {
            headers.push(("content-type", "application/json".to_owned()));
        }
        let mut request = Request::new(method, url);
        for (name, value) in headers {
            let value = HeaderValue::from_str(&value).map_err(|_| {
                SignedError::Signing(SigningError("invalid request header value".to_owned()))
            })?;
            request.headers.insert(HeaderName::from_static(name), value);
        }
        if let Some(body) = body_bytes {
            request.body = Bytes::from(body);
        }

        let response = self.transport.egress.send(Policy::Trusted, request).await?;
        let status = response.status;
        let billing_status = header_string(&response.headers, "mattrax-billing-status");
        let retry_after = header_string(&response.headers, "retry-after");
        let bytes = response.body;
        if status.is_success() {
            let value = if bytes.is_empty() {
                serde_json::from_slice(b"null").map_err(SignedError::Decode)?
            } else {
                serde_json::from_slice(&bytes).map_err(SignedError::Decode)?
            };
            return Ok(ApiResponse {
                value,
                billing_status,
            });
        }
        let parsed = serde_json::from_slice::<ApiErrorBody>(&bytes).ok();
        let (code, message) = match parsed {
            Some(error) => (ErrorCode::parse(&error.code), error.message),
            None => (
                ErrorCode::Other("invalid_response".to_owned()),
                String::from_utf8_lossy(&bytes).trim().to_owned(),
            ),
        };
        Err(SignedError::Api {
            status,
            code,
            message,
            retry_after,
            billing_status,
        })
    }

    fn unix_now(&self) -> Result<u64, SignedError> {
        u64::try_from(self.transport.clock.now().unix_timestamp()).map_err(|_| {
            SignedError::Signing(SigningError(
                "system clock is before the Unix epoch".to_owned(),
            ))
        })
    }

    fn random_request_id(&self) -> String {
        let mut bytes = [0u8; 16];
        self.transport.entropy.fill_bytes(&mut bytes);
        format!("req_{}", hex::encode(bytes))
    }
}

fn header_string(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value: &HeaderValue| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}
