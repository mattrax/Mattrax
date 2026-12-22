//! ML-DSA-65 request signing for the Mattrax services API.
//!
//! The canonical string and headers match `apps/landing/src/services/signing.ts`, and both
//! sides are checked against `tests/fixtures/request_signature.json`.

use std::fmt;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, StatusCode};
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
/// The prefix of every Services API path a Mattrax server calls.
pub const API_PREFIX: &str = "/services/api/v1";

/// A request signing failure, raised before the request leaves the process.
#[derive(Debug)]
pub struct SigningError(String);

impl fmt::Display for SigningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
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

/// The Services' stable error codes that a Mattrax server branches on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    InvalidRequest,
    SignatureInvalid,
    Unauthenticated,
    BillingRequired,
    LinkRevoked,
    LinkNotActive,
    LinkNotFound,
    CodeInvalid,
    Forbidden,
    PublicKeyInUse,
    KeyMismatch,
    TooLarge,
    RateLimited,
    ServicesUnavailable,
    AttestationInvalid,
    ApprovalCompleted,
    Other(String),
}

impl ErrorCode {
    pub fn parse(code: &str) -> Self {
        match code {
            "invalid_request" => Self::InvalidRequest,
            "signature_invalid" => Self::SignatureInvalid,
            "unauthenticated" => Self::Unauthenticated,
            "billing_required" => Self::BillingRequired,
            "link_revoked" => Self::LinkRevoked,
            "link_not_active" => Self::LinkNotActive,
            "link_not_found" => Self::LinkNotFound,
            "code_invalid" => Self::CodeInvalid,
            "forbidden" => Self::Forbidden,
            "public_key_in_use" => Self::PublicKeyInUse,
            "key_mismatch" => Self::KeyMismatch,
            "too_large" => Self::TooLarge,
            "rate_limited" => Self::RateLimited,
            "services_unavailable" => Self::ServicesUnavailable,
            "attestation_invalid" => Self::AttestationInvalid,
            "approval_completed" => Self::ApprovalCompleted,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::SignatureInvalid => "signature_invalid",
            Self::Unauthenticated => "unauthenticated",
            Self::BillingRequired => "billing_required",
            Self::LinkRevoked => "link_revoked",
            Self::LinkNotActive => "link_not_active",
            Self::LinkNotFound => "link_not_found",
            Self::CodeInvalid => "code_invalid",
            Self::Forbidden => "forbidden",
            Self::PublicKeyInUse => "public_key_in_use",
            Self::KeyMismatch => "key_mismatch",
            Self::TooLarge => "too_large",
            Self::RateLimited => "rate_limited",
            Self::ServicesUnavailable => "services_unavailable",
            Self::AttestationInvalid => "attestation_invalid",
            Self::ApprovalCompleted => "approval_completed",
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
    #[serde(default)]
    billing_url: Option<String>,
}

/// Anything that can go wrong in a signed Services call.
#[derive(Debug)]
pub enum SignedError {
    /// Services answered with an error. `billing_url` is set on `402`.
    Api {
        status: StatusCode,
        code: ErrorCode,
        message: String,
        billing_url: Option<String>,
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

    pub fn billing_url(&self) -> Option<&str> {
        match self {
            Self::Api { billing_url, .. } => billing_url.as_deref(),
            _ => None,
        }
    }

    /// Whether Services answered `402`: the organisation's billing needs attention.
    pub fn is_payment_required(&self) -> bool {
        matches!(self, Self::Api { status, .. } if *status == StatusCode::PAYMENT_REQUIRED)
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

/// The clock, entropy and outbound HTTP a Services client runs on.
#[derive(Clone)]
pub struct Transport {
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
}

/// A Services client that signs every request with one ML-DSA-65 key.
///
/// A link's key signs as its `tl_...` link ID. A key that isn't linked yet
/// signs as its fingerprint (`sha256:...`), which is what `complete` expects.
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

    /// Sign `complete` with a key that has no link yet (key ID is its fingerprint).
    pub fn for_new_key(
        base_url: &str,
        key: SigningKey,
        server_version: Option<String>,
        transport: Transport,
    ) -> Self {
        let key_id = key.fingerprint();
        Self::with_key_id(base_url, key, key_id, server_version, transport)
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

    /// `POST /tenant-links/complete`, signed by the new key.
    pub async fn complete(
        &self,
        body: &types::CompleteBody,
    ) -> Result<types::CompleteResponse, SignedError> {
        self.call(Method::POST, "/tenant-links/complete", Some(body))
            .await
    }

    /// `POST /tenant-links/me/heartbeat`.
    pub async fn heartbeat(
        &self,
        body: &types::HeartbeatBody,
    ) -> Result<types::HeartbeatResponse, SignedError> {
        self.call(Method::POST, "/tenant-links/me/heartbeat", Some(body))
            .await
    }

    /// `POST /tenant-links/me/apns/sign`. Synchronous: nothing is stored on the Services side unless it signs.
    pub async fn sign_apns_csr(
        &self,
        body: &types::SignApnsBody,
    ) -> Result<types::SignApnsResponse, SignedError> {
        self.call(Method::POST, "/tenant-links/me/apns/sign", Some(body))
            .await
    }

    /// `DELETE /tenant-links/me`. Idempotent: an already revoked link also succeeds.
    pub async fn unlink(&self) -> Result<(), SignedError> {
        self.call::<(), ()>(Method::DELETE, "/tenant-links/me", None)
            .await
    }

    async fn call<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T, SignedError> {
        let target = format!("{API_PREFIX}{path}");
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
        let request_id = self.random_request_id();
        let canonical = canonical_request(
            method.as_str(),
            &target,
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

        let url = Url::parse(&format!("{}{target}", self.base_url)).map_err(|error| {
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
        let bytes = response.body;
        if status.is_success() {
            return if bytes.is_empty() {
                serde_json::from_slice(b"null").map_err(SignedError::Decode)
            } else {
                serde_json::from_slice(&bytes).map_err(SignedError::Decode)
            };
        }
        let (code, message, billing_url) = match serde_json::from_slice::<ApiErrorBody>(&bytes) {
            Ok(error) => (
                ErrorCode::parse(&error.code),
                error.message,
                error.billing_url,
            ),
            Err(_) => (
                ErrorCode::Other("invalid_response".to_owned()),
                String::from_utf8_lossy(&bytes).trim().to_owned(),
                None,
            ),
        };
        Err(SignedError::Api {
            status,
            code,
            message,
            billing_url,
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
