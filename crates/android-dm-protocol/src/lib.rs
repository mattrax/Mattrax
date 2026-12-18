//! Versioned wire types for Android device management.
//!
//! These types are shared by the server's management listener and the Rust
//! engine running on the device. Device identity never appears in a request
//! body: the mTLS client certificate supplies it.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use android_dm_declarations::{Declaration, DeclarationStatus, Manifest, StatusReport};
use android_dm_policy::{DeviceFacts, ManagementMode};
use mttx_domain::{Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

/// Versioned prefix for device routes on the management listener.
pub const MDM_PREFIX: &str = "/mdm/v1";

/// Public discovery document route.
pub const WELL_KNOWN_ENROLLMENT: &str = "/.well-known/mattrax-android-enrollment";

/// Custom URI scheme for enrollment links and callbacks.
pub const ENROLL_SCHEME: &str = "mattrax";
/// Enrollment link host.
pub const ENROLL_HOST: &str = "enroll";

/// Base64url without padding.
pub mod b64url {
    use base64::Engine as _;

    pub fn encode(bytes: &[u8]) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    }

    pub fn decode(text: &str) -> Result<Vec<u8>, String> {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(text)
            .map_err(|error| format!("invalid base64url: {error}"))
    }
}

/// A certificate signing request or certificate chain carried as base64 DER/PEM.
pub mod pem_b64 {
    use base64::Engine as _;

    pub fn encode(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    pub fn decode(text: &str) -> Result<Vec<u8>, String> {
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(|error| format!("invalid base64: {error}"))
    }
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// The public tenant discovery document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryDocument {
    pub tenant_id: TenantId,
    pub tenant_name: String,
    pub domain: String,
    /// HTTPS origin of the management listener.
    pub server_url: String,
    /// HTTPS origin and port of the renewal listener.
    pub renewal_url: String,
    /// PEM-encoded Mattrax root CA certificate.
    pub root_ca_pem: String,
    /// Unpadded base64url SHA-256 of the root CA's SubjectPublicKeyInfo.
    pub root_ca_spki_sha256: String,
    pub supported_modes: Vec<ManagementMode>,
    /// Absolute URL for starting an enrollment session.
    pub enrollment_session_url: String,
}

// ---------------------------------------------------------------------------
// Custom URI parsing
// ---------------------------------------------------------------------------

/// A parsed `mattrax://enroll` link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnrollLink {
    /// `mattrax://enroll` with no parameters opens the setup screen.
    Setup,
    /// Email discovery flow.
    Email {
        email: mttx_domain::Email,
        mode: Option<ManagementMode>,
    },
    /// Administrator token flow.
    Token {
        server: String,
        ca_pin: String,
        token: String,
        mode: ManagementMode,
    },
}

/// A parsed `mattrax://enroll/callback` callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnrollCallback {
    pub session: String,
    pub state: String,
    pub outcome: Result<String, String>,
}

/// Why an enrollment URI was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnrollUriError {
    NotEnrollUri,
    UnsupportedVersion(String),
    MissingParameter(&'static str),
    DuplicateParameter(String),
    ConflictingParameters(String),
    InvalidParameter(String, String),
    TooLong,
}

impl fmt::Display for EnrollUriError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotEnrollUri => write!(f, "not a mattrax://enroll URI"),
            Self::UnsupportedVersion(version) => {
                write!(
                    f,
                    "unsupported enrollment URI version '{version}'; update the app"
                )
            }
            Self::MissingParameter(name) => write!(f, "missing required parameter '{name}'"),
            Self::DuplicateParameter(name) => write!(f, "duplicate parameter '{name}'"),
            Self::ConflictingParameters(message) => write!(f, "{message}"),
            Self::InvalidParameter(name, reason) => {
                write!(f, "invalid parameter '{name}': {reason}")
            }
            Self::TooLong => write!(f, "enrollment URI is too long"),
        }
    }
}

impl std::error::Error for EnrollUriError {}

const MAX_URI_LEN: usize = 8192;
const MAX_PARAM_LEN: usize = 4096;

struct ParsedUri {
    path: String,
    params: BTreeMap<String, String>,
}

fn parse_uri(raw: &str) -> Result<ParsedUri, EnrollUriError> {
    if raw.len() > MAX_URI_LEN {
        return Err(EnrollUriError::TooLong);
    }
    let Some(rest) = raw.strip_prefix("mattrax://") else {
        return Err(EnrollUriError::NotEnrollUri);
    };
    let (before_fragment, _fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (authority_and_path, query) = before_fragment
        .split_once('?')
        .map_or((before_fragment, ""), |(left, right)| (left, right));
    let (authority, path) = authority_and_path
        .split_once('/')
        .map_or((authority_and_path, ""), |(host, path)| (host, path));
    if !authority.eq_ignore_ascii_case(ENROLL_HOST) {
        return Err(EnrollUriError::NotEnrollUri);
    }
    let mut params = BTreeMap::new();
    if !query.is_empty() {
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let key = percent_decode(key)?;
            let value = percent_decode(value)?;
            if value.len() > MAX_PARAM_LEN {
                return Err(EnrollUriError::InvalidParameter(
                    key,
                    "value is too long".into(),
                ));
            }
            let recognized = matches!(
                key.as_str(),
                "v" | "email"
                    | "token"
                    | "server"
                    | "ca"
                    | "mode"
                    | "session"
                    | "state"
                    | "code"
                    | "error"
            );
            if !recognized {
                continue;
            }
            if params.insert(key.clone(), value).is_some() {
                return Err(EnrollUriError::DuplicateParameter(key));
            }
        }
    }
    let _ = authority.to_ascii_lowercase();
    Ok(ParsedUri {
        path: path.trim_matches('/').to_owned(),
        params,
    })
}

fn percent_decode(input: &str) -> Result<String, EnrollUriError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err(EnrollUriError::InvalidParameter(
                        "uri".into(),
                        "bad percent encoding".into(),
                    ));
                }
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).map_err(|_| {
                    EnrollUriError::InvalidParameter("uri".into(), "bad percent encoding".into())
                })?;
                let value = u8::from_str_radix(hex, 16).map_err(|_| {
                    EnrollUriError::InvalidParameter("uri".into(), "bad percent encoding".into())
                })?;
                out.push(value);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8(out)
        .map_err(|_| EnrollUriError::InvalidParameter("uri".into(), "not UTF-8".into()))
}

fn check_version(params: &BTreeMap<String, String>) -> Result<(), EnrollUriError> {
    let version = params
        .get("v")
        .ok_or(EnrollUriError::MissingParameter("v"))?;
    if version != "1" {
        return Err(EnrollUriError::UnsupportedVersion(version.clone()));
    }
    Ok(())
}

/// Parse a `mattrax://enroll` link. Every parameter is treated as untrusted.
pub fn parse_enroll_uri(raw: &str) -> Result<EnrollLink, EnrollUriError> {
    let parsed = parse_uri(raw)?;
    match parsed.path.as_str() {
        "" => parse_enroll_start(&parsed.params),
        "callback" => Err(EnrollUriError::NotEnrollUri),
        _ => Err(EnrollUriError::NotEnrollUri),
    }
}

fn parse_enroll_start(params: &BTreeMap<String, String>) -> Result<EnrollLink, EnrollUriError> {
    if params.is_empty() {
        return Ok(EnrollLink::Setup);
    }
    check_version(params)?;
    if params.contains_key("session")
        || params.contains_key("state")
        || params.contains_key("code")
        || params.contains_key("error")
    {
        return Err(EnrollUriError::InvalidParameter(
            "uri".into(),
            "callback parameters are not accepted on the enrollment link".into(),
        ));
    }
    let email = params.get("email");
    let token = params.get("token");
    if email.is_some() && token.is_some() {
        return Err(EnrollUriError::ConflictingParameters(
            "email and token are mutually exclusive".into(),
        ));
    }
    let mode = match params.get("mode") {
        Some(text) => Some(parse_mode(text)?),
        None => None,
    };
    match (email, token) {
        (None, None) => Err(EnrollUriError::MissingParameter("email or token")),
        (Some(email), None) => {
            if params.contains_key("server") || params.contains_key("ca") {
                return Err(EnrollUriError::ConflictingParameters(
                    "server and ca are only valid with a token".into(),
                ));
            }
            let email =
                mttx_domain::Email::parse(percent_decode_value(email)?).map_err(|error| {
                    EnrollUriError::InvalidParameter("email".into(), error.to_string())
                })?;
            Ok(EnrollLink::Email { email, mode })
        }
        (None, Some(token)) => {
            let mode = mode.ok_or(EnrollUriError::MissingParameter("mode"))?;
            let server = params
                .get("server")
                .ok_or(EnrollUriError::MissingParameter("server"))?;
            let ca = params
                .get("ca")
                .ok_or(EnrollUriError::MissingParameter("ca"))?;
            validate_server_origin(server)?;
            validate_ca_pin(ca)?;
            validate_token(token)?;
            Ok(EnrollLink::Token {
                server: server.clone(),
                ca_pin: ca.clone(),
                token: token.clone(),
                mode,
            })
        }
        (Some(_), Some(_)) => unreachable!(),
    }
}

fn percent_decode_value(value: &str) -> Result<String, EnrollUriError> {
    Ok(value.to_owned())
}

fn parse_mode(text: &str) -> Result<ManagementMode, EnrollUriError> {
    match text {
        "work_profile" => Ok(ManagementMode::WorkProfile),
        "device_owner" => Ok(ManagementMode::DeviceOwner),
        other => Err(EnrollUriError::InvalidParameter(
            "mode".into(),
            format!("unknown mode '{other}'"),
        )),
    }
}

fn validate_server_origin(server: &str) -> Result<(), EnrollUriError> {
    let Some(rest) = server.strip_prefix("https://") else {
        return Err(EnrollUriError::InvalidParameter(
            "server".into(),
            "must be an https origin".into(),
        ));
    };
    if rest.is_empty()
        || rest.contains('/')
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
        || rest.chars().any(char::is_whitespace)
    {
        return Err(EnrollUriError::InvalidParameter(
            "server".into(),
            "must be an https origin without path, query, fragment or credentials".into(),
        ));
    }
    Ok(())
}

fn validate_ca_pin(ca: &str) -> Result<(), EnrollUriError> {
    if ca.contains('=') {
        return Err(EnrollUriError::InvalidParameter(
            "ca".into(),
            "must be unpadded base64url".into(),
        ));
    }
    let decoded =
        b64url::decode(ca).map_err(|error| EnrollUriError::InvalidParameter("ca".into(), error))?;
    if decoded.len() != 32 {
        return Err(EnrollUriError::InvalidParameter(
            "ca".into(),
            "must decode to a 32-byte SHA-256 digest".into(),
        ));
    }
    Ok(())
}

fn validate_token(token: &str) -> Result<(), EnrollUriError> {
    if token.is_empty()
        || token.len() > 512
        || token.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(EnrollUriError::InvalidParameter(
            "token".into(),
            "must be a non-empty single-line token".into(),
        ));
    }
    Ok(())
}

/// Parse a `mattrax://enroll/callback` callback generated by the server's
/// authorization flow.
pub fn parse_enroll_callback(raw: &str) -> Result<EnrollCallback, EnrollUriError> {
    let parsed = parse_uri(raw)?;
    if parsed.path != "callback" {
        return Err(EnrollUriError::NotEnrollUri);
    }
    let params = parsed.params;
    check_version(&params)?;
    let session = params
        .get("session")
        .filter(|value| !value.is_empty())
        .cloned()
        .ok_or(EnrollUriError::MissingParameter("session"))?;
    let state = params
        .get("state")
        .filter(|value| !value.is_empty())
        .cloned()
        .ok_or(EnrollUriError::MissingParameter("state"))?;
    let code = params.get("code").cloned();
    let error = params.get("error").cloned();
    let outcome = match (code, error) {
        (Some(code), None) if !code.is_empty() => Ok(code),
        (None, Some(error)) if !error.is_empty() => Err(error),
        (Some(_), Some(_)) => {
            return Err(EnrollUriError::ConflictingParameters(
                "code and error cannot both be present".into(),
            ));
        }
        _ => return Err(EnrollUriError::MissingParameter("code or error")),
    };
    Ok(EnrollCallback {
        session,
        state,
        outcome,
    })
}

// ---------------------------------------------------------------------------
// Enrollment exchange
// ---------------------------------------------------------------------------

/// Identifiers used by enrollment sessions, devices and commands.
macro_rules! wire_id {
    ($name:ident) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = String;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                if value.is_empty() || value.len() > 128 {
                    return Err("identifier must be 1-128 characters".into());
                }
                Ok(Self(value.to_owned()))
            }
        }
    };
}

wire_id!(EnrollmentSessionId);
wire_id!(DeviceId);
wire_id!(CommandId);
wire_id!(CertificateId);

macro_rules! prefixed_id {
    ($name:ident, $prefix:literal) => {
        impl $name {
            /// Generate a fresh prefixed ULID identifier.
            pub fn generate() -> Self {
                Self(format!("{}{}", $prefix, ulid::Ulid::generate()))
            }
        }
    };
}

prefixed_id!(EnrollmentSessionId, "ens_");
prefixed_id!(DeviceId, "dev_");
prefixed_id!(CommandId, "cmd_");
prefixed_id!(CertificateId, "crt_");

/// Start an enrollment session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentStartRequest {
    pub mode: ManagementMode,
    /// Base64 DER PKCS#10 CSR. The private key never leaves the device.
    pub csr_der_b64: String,
    /// Base64url SHA-256 of the CSR public key, binding the request to the key.
    pub csr_public_key_sha256: String,
    pub pkce_challenge: String,
    pub state: String,
    /// Administrator one-time token flow. Mutually exclusive with email flow.
    #[serde(default)]
    pub token: Option<String>,
    /// Browser authorization flow.
    #[serde(default)]
    pub email: Option<mttx_domain::Email>,
}

/// The response to starting an enrollment session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentStartResponse {
    pub session_id: EnrollmentSessionId,
    pub state: String,
    pub expires_at: Timestamp,
    /// Present for the browser authorization flow.
    #[serde(default)]
    pub authorization_url: Option<String>,
    /// Present for the token flow: the one-time code to complete with.
    #[serde(default)]
    pub code: Option<String>,
}

/// Complete an enrollment session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentCompleteRequest {
    pub code: String,
    pub pkce_verifier: String,
}

/// The signed result of enrollment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentCompleteResponse {
    pub device_id: DeviceId,
    pub tenant_id: TenantId,
    pub mode: ManagementMode,
    pub certificate_id: CertificateId,
    /// PEM chain: device certificate followed by the tenant issuing CA.
    pub certificate_chain_pem: String,
    pub root_ca_pem: String,
    pub server_url: String,
    pub renewal_url: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
}

/// Server-side enrollment session state exposed to the admin API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentSessionStatus {
    pub session_id: EnrollmentSessionId,
    pub state: String,
    pub expires_at: Timestamp,
    pub completed: bool,
}

// ---------------------------------------------------------------------------
// Manifest check-in
// ---------------------------------------------------------------------------

/// The result of a manifest check-in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManifestChange {
    Unchanged {
        token: Sha256,
    },
    Changed {
        manifest: Manifest,
        declarations: Vec<Declaration>,
    },
}

/// Per-device settings delivered outside declarations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSettings {
    /// Whether the user may unenroll the device from the app.
    pub user_unenroll_allowed: bool,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            user_unenroll_allowed: true,
        }
    }
}

/// A durable server-initiated command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Command {
    Unenroll {
        id: CommandId,
        #[serde(default)]
        factory_reset: bool,
    },
}

impl Command {
    pub fn id(&self) -> &CommandId {
        match self {
            Self::Unenroll { id, .. } => id,
        }
    }
}

/// Acknowledgement of a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandOutcome {
    Received,
    Completed,
    Failed,
}

/// A command acknowledgement sent by the device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAck {
    pub id: CommandId,
    pub outcome: CommandOutcome,
    #[serde(default)]
    pub detail: Option<String>,
}

/// The device's sync request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncRequest {
    #[serde(default)]
    pub manifest_token: Option<Sha256>,
    #[serde(default)]
    pub status_token: Option<Sha256>,
    /// Present when the status token changed.
    #[serde(default)]
    pub statuses: Option<Vec<DeclarationStatus>>,
    #[serde(default)]
    pub facts: DeviceFacts,
    #[serde(default)]
    pub command_acks: Vec<CommandAck>,
}

/// The server's sync response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncResponse {
    pub server_time: Timestamp,
    pub manifest: ManifestChange,
    pub status_ack: Sha256,
    /// True when the server has no matching report and asks for full statuses.
    pub request_status: bool,
    pub device_settings: DeviceSettings,
    pub commands: Vec<Command>,
    /// True when the device reported an out-of-date manifest token that the
    /// server no longer retains; the response contains the full manifest.
    #[serde(default)]
    pub full_resync: bool,
}

impl SyncResponse {
    /// Build an unchanged response for a server that has no stored status.
    pub fn status_ack(status: &StatusReport) -> Sha256 {
        status.token.clone()
    }
}

// ---------------------------------------------------------------------------
// Certificates
// ---------------------------------------------------------------------------

/// Submit a new CSR for renewal. Sent with mTLS using the current certificate,
/// valid or expired within grace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenewCertificateRequest {
    pub csr_der_b64: String,
    pub csr_public_key_sha256: String,
    /// Optional current certificate id; the server also identifies the device
    /// from the presented certificate.
    #[serde(default)]
    pub current_certificate_id: Option<CertificateId>,
}

/// The server's pending certificate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenewCertificateResponse {
    pub certificate_id: CertificateId,
    /// PEM chain for the pending certificate (not yet active for normal sync).
    pub certificate_chain_pem: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
}

/// Confirm a pending certificate using the pending certificate itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmCertificateRequest {
    pub certificate_id: CertificateId,
}

/// The now-active certificate confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmCertificateResponse {
    pub certificate_id: CertificateId,
    pub activated_at: Timestamp,
}

// ---------------------------------------------------------------------------
// Unenroll
// ---------------------------------------------------------------------------

/// Device-initiated user unenroll notice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserUnenrollRequest {
    #[serde(default)]
    pub reason: Option<String>,
}

/// Completion report from a device that finished unenrolling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnenrollReportRequest {
    #[serde(default)]
    pub reason: Option<String>,
}

/// Acknowledgement for unenroll routes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnenrollResponse {
    pub state: String,
}

// ---------------------------------------------------------------------------
// Wake channel (SSE)
// ---------------------------------------------------------------------------

/// Why a device was woken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeReason {
    DesiredStateChanged,
    CommandQueued,
    CertificateRevoked,
    UserUnenrollChanged,
    Unenrolled,
}

/// A durable wake event delivered over SSE.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeEvent {
    pub id: String,
    pub reason: WakeReason,
    pub occurred_at: Timestamp,
}

impl WakeEvent {
    /// Encode as a Server-Sent Event frame.
    pub fn to_sse_frame(&self) -> String {
        let data = serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned());
        format!("id: {}\nevent: wake\ndata: {}\n\n", self.id, data)
    }
}

/// A heartbeat comment frame keeping the SSE connection alive.
pub const SSE_HEARTBEAT: &str = ": heartbeat\n\n";

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn valid_ca() -> String {
        b64url::encode(&[7u8; 32])
    }

    #[test]
    fn parses_plain_setup_link() {
        assert_eq!(
            parse_enroll_uri("mattrax://enroll").unwrap(),
            EnrollLink::Setup
        );
    }

    #[test]
    fn parses_email_link_and_extracts_domain_only_for_discovery() {
        match parse_enroll_uri("mattrax://enroll?v=1&email=alice%40example.com&mode=work_profile")
            .unwrap()
        {
            EnrollLink::Email { email, mode } => {
                assert_eq!(email.as_str(), "alice@example.com");
                assert_eq!(mode, Some(ManagementMode::WorkProfile));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parses_token_link() {
        let ca = valid_ca();
        let uri = format!(
            "mattrax://enroll?v=1&server=https%3A%2F%2Fmdm.acme.example&ca={ca}&token=abc123&mode=device_owner&future=x"
        );
        match parse_enroll_uri(&uri).unwrap() {
            EnrollLink::Token {
                server,
                ca_pin,
                token,
                mode,
            } => {
                assert_eq!(server, "https://mdm.acme.example");
                assert_eq!(ca_pin, ca);
                assert_eq!(token, "abc123");
                assert_eq!(mode, ManagementMode::DeviceOwner);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn rejects_untrusted_links() {
        assert!(matches!(
            parse_enroll_uri("mattrax://enroll?v=2&email=a%40b.com"),
            Err(EnrollUriError::UnsupportedVersion(_))
        ));
        assert!(matches!(
            parse_enroll_uri("mattrax://enroll?v=1&email=a%40b.com&token=x"),
            Err(EnrollUriError::ConflictingParameters(_))
        ));
        assert!(matches!(
            parse_enroll_uri(
                "mattrax://enroll?v=1&token=x&server=http%3A%2F%2Fmdm.example&ca=abc&mode=device_owner"
            ),
            Err(EnrollUriError::InvalidParameter(_, _))
        ));
        assert!(matches!(
            parse_enroll_uri("mattrax://enroll?v=1&email=a%40b.com&email=c%40d.com"),
            Err(EnrollUriError::DuplicateParameter(_))
        ));
        // Paths, query strings and credentials in server are rejected.
        let ca = valid_ca();
        for server in [
            "https%3A%2F%2Fmdm.example%2Fpath",
            "https%3A%2F%2Fuser%3Apass%40mdm.example",
            "https%3A%2F%2Fmdm.example%3Fq%3D1",
        ] {
            let uri =
                format!("mattrax://enroll?v=1&server={server}&ca={ca}&token=t&mode=device_owner");
            assert!(matches!(
                parse_enroll_uri(&uri),
                Err(EnrollUriError::InvalidParameter(_, _))
            ));
        }
        // Token flow requires mode, server and ca.
        assert!(matches!(
            parse_enroll_uri("mattrax://enroll?v=1&token=t&mode=device_owner"),
            Err(EnrollUriError::MissingParameter("server"))
        ));
    }

    #[test]
    fn parses_callback_and_rejects_bad_combinations() {
        let callback =
            parse_enroll_callback("mattrax://enroll/callback?v=1&session=ens_1&state=st&code=one")
                .unwrap();
        assert_eq!(callback.session, "ens_1");
        assert_eq!(callback.outcome, Ok("one".into()));
        assert!(
            parse_enroll_callback(
                "mattrax://enroll/callback?v=1&session=ens_1&state=st&code=a&error=b"
            )
            .is_err()
        );
        assert!(
            parse_enroll_callback("mattrax://enroll?v=1&session=ens_1&state=st&code=a").is_err()
        );
    }

    #[test]
    fn sse_frame_contains_id_and_json() {
        let event = WakeEvent {
            id: "42".into(),
            reason: WakeReason::CommandQueued,
            occurred_at: Timestamp::UNIX_EPOCH,
        };
        let frame = event.to_sse_frame();
        assert!(frame.contains("id: 42\n"));
        assert!(frame.contains("event: wake\n"));
        assert!(frame.contains("command_queued"));
    }
}
