//! Versioned wire types for Android device management.
//!
//! These types are shared by the server and the Rust engine running on the
//! device. Device requests carry an application-layer encrypted envelope; see
//! [`envelope`].

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use android_dm_declarations::DeclarationStatus;
use android_dm_policy::{DeviceFacts, ManagementMode};
use mttx_domain::{DeviceState, Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

pub mod envelope;

/// Versioned prefix for device routes on the management server.
pub const MDM_PREFIX: &str = "/mdm/v1";

/// Device route suffixes under [`MDM_PREFIX`], shared by the server and the device engine.
pub const ROUTE_ENROLL_SESSIONS: &str = "/enroll/sessions";
pub const ROUTE_SYNC: &str = "/sync";
pub const ROUTE_EVENTS: &str = "/events";
pub const ROUTE_UNENROLL_REQUEST: &str = "/unenroll/request";
pub const ROUTE_UNENROLL_REPORT: &str = "/unenroll/report";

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

/// The public tenant discovery document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryDocument {
    pub tenant_id: TenantId,
    pub tenant_name: String,
    /// The tenant's verified email domain. Absent for a tenant without a domain.
    #[serde(default)]
    pub domain: Option<String>,
    /// HTTPS origin of the Mattrax server.
    pub server_url: String,
    /// Identifier of the server management encryption key.
    pub server_key_id: String,
    /// Base64 standard SubjectPublicKeyInfo DER of the server management key.
    pub server_public_key_spki_b64: String,
    pub supported_modes: Vec<ManagementMode>,
    /// Absolute URL for starting an enrollment session.
    pub enrollment_session_url: String,
}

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
    /// The tenant's enrollment URL, `https://<server>/enroll/<tenant ID>`. The
    /// app discovers the server key and the tenant's management mode from the
    /// server, checking the key against `key_pin` when the link carries one.
    Url {
        server: ServerOrigin,
        tenant: TenantId,
        key_pin: Option<String>,
        mode: Option<ManagementMode>,
    },
}

/// An HTTPS server origin, `https://host[:port]`, with no path, query,
/// fragment or credentials. Checked where it is read, so holders can rely on it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ServerOrigin(String);

impl ServerOrigin {
    pub fn parse(server: &str) -> Result<Self, EnrollUriError> {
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
        Ok(Self(server.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ServerOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for ServerOrigin {
    type Error = EnrollUriError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<ServerOrigin> for String {
    fn from(origin: ServerOrigin) -> Self {
        origin.0
    }
}

/// A parsed `mattrax://enroll/callback?id=` callback, sent once the approver
/// has approved the enrollment in the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnrollCallback {
    pub id: EnrollmentSessionId,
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

struct ParsedUri<'a> {
    path: &'a str,
    params: BTreeMap<String, String>,
}

fn parse_uri(raw: &str) -> Result<ParsedUri<'_>, EnrollUriError> {
    if raw.len() > MAX_URI_LEN {
        return Err(EnrollUriError::TooLong);
    }
    let Some(rest) = raw.strip_prefix("mattrax://") else {
        return Err(EnrollUriError::NotEnrollUri);
    };
    let before_fragment = rest.split_once('#').map_or(rest, |(left, _)| left);
    let (authority_and_path, query) = before_fragment
        .split_once('?')
        .unwrap_or((before_fragment, ""));
    let (authority, path) = authority_and_path
        .split_once('/')
        .unwrap_or((authority_and_path, ""));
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
                "v" | "email" | "token" | "server" | "key" | "mode" | "id" | "url"
            );
            if !recognized {
                continue;
            }
            if params.insert(key.clone(), value).is_some() {
                return Err(EnrollUriError::DuplicateParameter(key));
            }
        }
    }
    Ok(ParsedUri {
        path: path.trim_matches('/'),
        params,
    })
}

fn percent_decode(input: &str) -> Result<String, EnrollUriError> {
    mttx_domain::percent_decode(input, true).map_err(|error| {
        let message = match error {
            mttx_domain::PercentDecodeError::InvalidEscape => "bad percent encoding",
            mttx_domain::PercentDecodeError::NotUtf8(_) => "not UTF-8",
        };
        EnrollUriError::InvalidParameter("uri".into(), message.into())
    })
}

fn check_version(params: &BTreeMap<String, String>) -> Result<(), EnrollUriError> {
    let version = params
        .get("v")
        .ok_or(EnrollUriError::MissingParameter("v"))?;
    if version != "2" {
        return Err(EnrollUriError::UnsupportedVersion(version.clone()));
    }
    Ok(())
}

/// Parse a `mattrax://enroll` link. Every parameter is treated as untrusted.
pub fn parse_enroll_uri(raw: &str) -> Result<EnrollLink, EnrollUriError> {
    let parsed = parse_uri(raw)?;
    match parsed.path {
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
    if ["session", "state", "code", "error"]
        .iter()
        .any(|name| params.contains_key(*name))
    {
        return Err(EnrollUriError::InvalidParameter(
            "uri".into(),
            "callback parameters are not accepted on the enrollment link".into(),
        ));
    }
    let mode = params
        .get("mode")
        .map(|text| parse_mode(text))
        .transpose()?;
    if let Some(url) = params.get("url") {
        if params.contains_key("email")
            || params.contains_key("token")
            || params.contains_key("server")
        {
            return Err(EnrollUriError::ConflictingParameters(
                "url is mutually exclusive with email, token and server".into(),
            ));
        }
        let (server, tenant) = parse_enrollment_url(url)?;
        let key_pin = params.get("key").cloned();
        if let Some(key) = &key_pin {
            validate_key_pin(key)?;
        }
        return Ok(EnrollLink::Url {
            server,
            tenant,
            key_pin,
            mode,
        });
    }
    let email = params
        .get("email")
        .ok_or(EnrollUriError::MissingParameter("url or email"))?;
    if ["token", "server", "key"]
        .iter()
        .any(|name| params.contains_key(*name))
    {
        return Err(EnrollUriError::ConflictingParameters(
            "email cannot be combined with token, server or key; use url for a tenant enrollment URL"
                .into(),
        ));
    }
    let email = mttx_domain::Email::parse(email.clone())
        .map_err(|error| EnrollUriError::InvalidParameter("email".into(), error.to_string()))?;
    Ok(EnrollLink::Email { email, mode })
}

/// Splits a tenant enrollment URL, `https://<server>/enroll/<tenant ID>`, into
/// its server origin and tenant.
pub fn parse_enrollment_url(url: &str) -> Result<(ServerOrigin, TenantId), EnrollUriError> {
    let invalid = |reason: &str| EnrollUriError::InvalidParameter("url".into(), reason.into());
    let shape = "must be https://<server>/enroll/<tenant ID>";
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| invalid("must be an https enrollment URL"))?;
    let (host, path) = rest.split_once('/').ok_or_else(|| invalid(shape))?;
    let server = ServerOrigin::parse(&format!("https://{host}"))
        .map_err(|_| invalid("must name an https server origin"))?;
    let tenant = path
        .strip_prefix("enroll/")
        .and_then(|id| TenantId::parse(id).ok())
        .ok_or_else(|| invalid(shape))?;
    Ok((server, tenant))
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

fn validate_key_pin(key: &str) -> Result<(), EnrollUriError> {
    if key.contains('=') {
        return Err(EnrollUriError::InvalidParameter(
            "key".into(),
            "must be unpadded base64url".into(),
        ));
    }
    let decoded = b64url::decode(key)
        .map_err(|error| EnrollUriError::InvalidParameter("key".into(), error))?;
    if decoded.len() != 32 {
        return Err(EnrollUriError::InvalidParameter(
            "key".into(),
            "must decode to a 32-byte SHA-256 digest".into(),
        ));
    }
    Ok(())
}

/// Parse a `mattrax://enroll/callback?id=` callback generated by the server's
/// approval flow.
pub fn parse_enroll_callback(raw: &str) -> Result<EnrollCallback, EnrollUriError> {
    let parsed = parse_uri(raw)?;
    if parsed.path != "callback" {
        return Err(EnrollUriError::NotEnrollUri);
    }
    let params = parsed.params;
    let id = params
        .get("id")
        .filter(|value| !value.is_empty())
        .cloned()
        .ok_or(EnrollUriError::MissingParameter("id"))?;
    Ok(EnrollCallback {
        id: EnrollmentSessionId::new(id),
    })
}

/// What an enrollment URI asks the app to do. The app chooses its UI from this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollUriKind {
    /// `mattrax://enroll` with no parameters opens setup.
    Bare,
    /// Email discovery link, confirmed by the user before it is used.
    Email,
    /// Tenant enrollment URL link, confirmed by the user before it is used.
    Url,
    /// `mattrax://enroll/callback`, handed to the engine as an approval callback.
    Callback,
    /// A link the engine rejects; `reason` says why.
    Invalid,
}

/// How the app presents an enrollment URI. Produced by the same parser the
/// engine validates with, so the UI cannot classify a link differently.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EnrollUriSummary {
    pub kind: EnrollUriKind,
    pub server: Option<String>,
    pub mode: Option<ManagementMode>,
    pub email: Option<String>,
    pub reason: Option<String>,
}

/// Classify a `mattrax://` URI without side effects. Rejections are
/// [`EnrollUriKind::Invalid`] with the parser's reason.
pub fn inspect_enroll_uri(raw: &str) -> EnrollUriSummary {
    let summary = |kind: EnrollUriKind| EnrollUriSummary {
        kind,
        server: None,
        mode: None,
        email: None,
        reason: None,
    };
    if parse_uri(raw).is_ok_and(|parsed| parsed.path == "callback") {
        return summary(EnrollUriKind::Callback);
    }
    match parse_enroll_uri(raw) {
        Ok(EnrollLink::Setup) => summary(EnrollUriKind::Bare),
        Ok(EnrollLink::Email { email, mode }) => EnrollUriSummary {
            email: Some(email.as_str().to_owned()),
            mode,
            ..summary(EnrollUriKind::Email)
        },
        Ok(EnrollLink::Url { server, mode, .. }) => EnrollUriSummary {
            server: Some(server.to_string()),
            mode,
            ..summary(EnrollUriKind::Url)
        },
        Err(error) => EnrollUriSummary {
            reason: Some(error.to_string()),
            ..summary(EnrollUriKind::Invalid)
        },
    }
}

/// Identifiers used by enrollment sessions, devices and commands.
macro_rules! wire_id {
    ($name:ident, $prefix:literal) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(String);

        impl mttx_domain::Identifier for $name {
            fn generate(
                clock: &dyn mttx_domain::Clock,
                entropy: &dyn mttx_domain::Entropy,
            ) -> Self {
                Self(format!(
                    "{}{}",
                    $prefix,
                    mttx_domain::new_ulid(clock, entropy)
                ))
            }
        }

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

wire_id!(EnrollmentSessionId, "ens_");
wire_id!(DeviceId, "dev_");
wire_id!(CommandId, "cmd_");

/// What the enrolling device reports about itself. The approver sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceDescriptor {
    /// Manufacturer and model, for example `Google Pixel 8`.
    pub model: String,
    /// Android release and SDK level, for example `Android 15 (SDK 35)`.
    pub os: String,
}

/// Start an enrollment session. Both flows (administrator token and work email)
/// wait for an approval in the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentStartRequest {
    pub mode: ManagementMode,
    /// Base64 standard SubjectPublicKeyInfo DER of the device's P-256 key.
    pub device_public_key_spki_b64: String,
    pub device: DeviceDescriptor,
    /// Base64 DER ECDSA signature over [`envelope::enrollment_start_transcript`].
    pub proof: String,
    /// The tenant ID the enrollment URL names. Sent as `token`. Mutually
    /// exclusive with `email`.
    #[serde(default, rename = "token")]
    pub tenant: Option<TenantId>,
    /// Work email for discovery. Mutually exclusive with `token`.
    #[serde(default)]
    pub email: Option<mttx_domain::Email>,
}

/// The response to starting an enrollment session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentStartResponse {
    pub session_id: EnrollmentSessionId,
    pub tenant_id: TenantId,
    /// The code the approver types in the browser, shown on the device so the
    /// two match.
    pub user_code: String,
    /// Where the device opens the approval page.
    pub authorization_url: String,
    pub expires_at: Timestamp,
    pub server_key_id: String,
    /// Base64 standard SubjectPublicKeyInfo DER of the server management key.
    pub server_public_key_spki_b64: String,
}

/// Complete an enrollment session once its approval has been granted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentCompleteRequest {
    pub tenant_id: TenantId,
    /// Compact JWS (ES256) over the session ID, with the device public key in
    /// its `jwk` header. See [`envelope::enrollment_proof_signing_input`].
    pub proof: String,
}

/// The signed result of enrollment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentCompleteResponse {
    pub device_id: DeviceId,
    pub tenant_id: TenantId,
    pub mode: ManagementMode,
    pub server_url: String,
    pub server_key_id: String,
    pub server_public_key_spki_b64: String,
    pub enrolled_at: Timestamp,
}

/// An application-layer encrypted device request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedRequest {
    pub v: u8,
    pub tenant_id: TenantId,
    pub device_id: DeviceId,
    pub server_key_id: String,
    /// Base64 standard SubjectPublicKeyInfo DER of the per-request P-256 key.
    pub ephemeral_public_key: String,
    /// Base64 standard 24-byte nonce.
    pub nonce: String,
    pub issued_at: Timestamp,
    /// Monotonic per-device request sequence.
    pub sequence: u64,
    /// Base64 standard XChaCha20-Poly1305 ciphertext.
    pub ciphertext: String,
    /// Base64 standard DER ECDSA signature over the request transcript.
    pub signature: String,
}

/// An application-layer encrypted server response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedResponse {
    pub v: u8,
    /// Base64 standard 24-byte nonce.
    pub nonce: String,
    /// Base64 standard XChaCha20-Poly1305 ciphertext.
    pub ciphertext: String,
}

/// The result of a manifest check-in.
pub use android_dm_declarations::ManifestSync as ManifestChange;

/// A durable server-initiated command.
///
/// `Sync` asks the device to re-apply every managed setting and acknowledge
/// with a full status report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Command {
    Sync { id: CommandId },
    Unenroll { id: CommandId },
    Restart { id: CommandId },
    Lock { id: CommandId },
    Wipe { id: CommandId },
}

impl Command {
    pub fn id(&self) -> &CommandId {
        match self {
            Self::Sync { id }
            | Self::Unenroll { id }
            | Self::Restart { id }
            | Self::Lock { id }
            | Self::Wipe { id } => id,
        }
    }
}

/// Acknowledgement of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandOutcome {
    Received,
    Completed,
    Failed,
    Unsupported,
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
    pub commands: Vec<Command>,
    /// True when the device reported an out-of-date manifest token that the
    /// server no longer retains; the response contains the full manifest.
    #[serde(default)]
    pub full_resync: bool,
}

/// A device telling the server it is unenrolling: a user request or a completion report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnenrollNotice {
    #[serde(default)]
    pub reason: Option<String>,
}

/// Acknowledgement for unenroll routes, carrying the device's state after the notice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnenrollResponse {
    pub state: DeviceState,
}

/// Why a device was woken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeReason {
    DesiredStateChanged,
    CommandQueued,
    CertificateRevoked,
    Unenrolled,
}

/// A durable wake event delivered over SSE.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeEvent {
    pub id: String,
    pub reason: WakeReason,
    pub occurred_at: Timestamp,
}

/// A heartbeat comment frame keeping the SSE connection alive.
pub const SSE_HEARTBEAT: &str = ": heartbeat\n\n";

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tear_pbt::test]
    fn unenroll_response_is_the_state_as_snake_case_json(index: u8) {
        let states = [
            DeviceState::Enrolling,
            DeviceState::Enrolled,
            DeviceState::Unenrolling,
            DeviceState::Unenrolled,
            DeviceState::UnenrollUnconfirmed,
            DeviceState::Revoked,
        ];
        let state = states[usize::from(index) % states.len()];
        assert_eq!(
            serde_json::to_value(UnenrollResponse { state }).unwrap(),
            serde_json::json!({ "state": state.as_str() })
        );
    }

    const TENANT: &str = "tnt_01JABCDEFGHJKMNPQRSTVWXYZ0";

    fn valid_key() -> String {
        b64url::encode(&[7u8; 32])
    }

    fn origin(server: &str) -> ServerOrigin {
        ServerOrigin::parse(server).unwrap()
    }

    fn tenant_id() -> TenantId {
        TenantId::parse(TENANT).unwrap()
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
        match parse_enroll_uri("mattrax://enroll?v=2&email=alice%40example.com&mode=work_profile")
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
    fn parses_enrollment_url_link() {
        let key = valid_key();
        let uri = format!(
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.acme.example%2Fenroll%2F{TENANT}&key={key}"
        );
        assert_eq!(
            parse_enroll_uri(&uri).unwrap(),
            EnrollLink::Url {
                server: origin("https://mdm.acme.example"),
                tenant: tenant_id(),
                key_pin: Some(key),
                mode: None,
            }
        );
        assert_eq!(
            parse_enroll_uri(&format!(
                "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%3A8443%2Fenroll%2F{TENANT}&mode=work_profile"
            ))
            .unwrap(),
            EnrollLink::Url {
                server: origin("https://mdm.example:8443"),
                tenant: tenant_id(),
                key_pin: None,
                mode: Some(ManagementMode::WorkProfile),
            }
        );
    }

    #[test]
    fn rejects_bad_enrollment_url_links() {
        let key = valid_key();
        for uri in [
            format!("mattrax://enroll?url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}"),
            format!("mattrax://enroll?v=2&url=http%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}"),
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F".to_owned(),
            format!("mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fother%2F{TENANT}"),
            format!("mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}%2Fx"),
            format!(
                "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}%3Fq%3D1"
            ),
            format!("mattrax://enroll?v=2&url=https%3A%2F%2Fu%40mdm.example%2Fenroll%2F{TENANT}"),
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example".to_owned(),
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2Fmtenr_abc".to_owned(),
            format!(
                "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}&key=abc"
            ),
            format!(
                "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}&mode=kiosk"
            ),
            format!(
                "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}&token={TENANT}"
            ),
            format!(
                "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}&email=a%40b.com"
            ),
            format!(
                "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}&server=https%3A%2F%2Fmdm.example&key={key}"
            ),
        ] {
            assert!(parse_enroll_uri(&uri).is_err(), "accepted {uri}");
        }
    }

    #[test]
    fn enrollment_urls_round_trip_through_links() {
        for server in [
            "https://mdm.example",
            "https://mdm.example:8443",
            "https://[::1]:443",
        ] {
            let url = format!("{server}/enroll/{TENANT}");
            assert_eq!(
                parse_enrollment_url(&url).unwrap(),
                (origin(server), tenant_id())
            );
            let encoded = url.replace(':', "%3A").replace('/', "%2F");
            match parse_enroll_uri(&format!("mattrax://enroll?v=2&url={encoded}")).unwrap() {
                EnrollLink::Url {
                    server: parsed_server,
                    tenant,
                    ..
                } => {
                    assert_eq!(parsed_server, origin(server));
                    assert_eq!(tenant, tenant_id());
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn rejects_untrusted_links() {
        assert!(matches!(
            parse_enroll_uri("mattrax://enroll?v=1&email=a%40b.com"),
            Err(EnrollUriError::UnsupportedVersion(_))
        ));
        assert!(matches!(
            parse_enroll_uri("mattrax://enroll?v=2&email=a%40b.com&email=c%40d.com"),
            Err(EnrollUriError::DuplicateParameter(_))
        ));
        let key = valid_key();
        assert!(matches!(
            parse_enroll_uri(&format!(
                "mattrax://enroll?v=2&email=a%40b.com&token={TENANT}"
            )),
            Err(EnrollUriError::ConflictingParameters(_))
        ));
        assert!(matches!(
            parse_enroll_uri(&format!("mattrax://enroll?v=2&email=a%40b.com&key={key}")),
            Err(EnrollUriError::ConflictingParameters(_))
        ));
        assert!(matches!(
            parse_enroll_uri(&format!(
                "mattrax://enroll?v=2&email=a%40b.com&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}"
            )),
            Err(EnrollUriError::ConflictingParameters(_))
        ));
    }

    #[test]
    fn rejects_direct_token_links() {
        let key = valid_key();
        for uri in [
            format!("mattrax://enroll?v=2&token={TENANT}&mode=device_owner"),
            format!(
                "mattrax://enroll?v=2&server=https%3A%2F%2Fmdm.acme.example&key={key}&token={TENANT}&mode=device_owner"
            ),
            format!("mattrax://enroll?v=2&server=https%3A%2F%2Fmdm.acme.example&key={key}"),
            format!("mattrax://enroll?v=2&key={key}&mode=work_profile"),
            "mattrax://enroll?v=2&mode=device_owner".to_owned(),
        ] {
            assert_eq!(
                parse_enroll_uri(&uri),
                Err(EnrollUriError::MissingParameter("url or email")),
                "accepted {uri}"
            );
        }
    }

    #[test]
    fn parses_callback_and_rejects_bad_combinations() {
        let callback = parse_enroll_callback("mattrax://enroll/callback?id=ens_1").unwrap();
        assert_eq!(callback.id.as_str(), "ens_1");
        for uri in [
            "mattrax://enroll/callback",
            "mattrax://enroll/callback?id=",
            "mattrax://enroll?id=ens_1",
            "https://enroll/callback?id=ens_1",
        ] {
            assert!(parse_enroll_callback(uri).is_err(), "accepted {uri}");
        }
    }

    #[test]
    fn inspects_each_link_kind() {
        let setup = inspect_enroll_uri("mattrax://enroll");
        assert_eq!(setup.kind, EnrollUriKind::Bare);
        assert_eq!(
            inspect_enroll_uri("mattrax://enroll?future=1").kind,
            EnrollUriKind::Bare
        );
        let email =
            inspect_enroll_uri("mattrax://enroll?v=2&email=alice%40example.com&mode=work_profile");
        assert_eq!(email.kind, EnrollUriKind::Email);
        assert_eq!(email.email.as_deref(), Some("alice@example.com"));
        assert_eq!(email.mode, Some(ManagementMode::WorkProfile));
        let url = inspect_enroll_uri(&format!(
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%3A8443%2Fenroll%2F{TENANT}&mode=device_owner"
        ));
        assert_eq!(url.kind, EnrollUriKind::Url);
        assert_eq!(url.server.as_deref(), Some("https://mdm.example:8443"));
        assert_eq!(url.mode, Some(ManagementMode::DeviceOwner));
        assert_eq!(url.email, None);
        assert_eq!(url.reason, None);
        assert_eq!(
            inspect_enroll_uri("mattrax://enroll/callback?id=ens_1").kind,
            EnrollUriKind::Callback
        );
    }

    #[test]
    fn inspection_rejects_what_the_parser_rejects() {
        let key = valid_key();
        for uri in [
            "https://example.com".to_owned(),
            "mattrax://enroll/other".to_owned(),
            "mattrax://enroll?v=2&email=alice%40example.com&mode=kiosk".to_owned(),
            "mattrax://enroll?v=2&email=alice%40example.com%ZZ".to_owned(),
            "mattrax://enroll?v=2&email=alice%40example.com&email=bob%40example.com".to_owned(),
            format!("mattrax://enroll?v=2&email=alice%40example.com&token={TENANT}"),
            format!("mattrax://enroll?v=2&token={TENANT}&mode=device_owner"),
            format!(
                "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F{TENANT}&key=abc"
            ),
            format!("mattrax://enroll?v=2&key={key}&mode=work_profile"),
            format!(
                "mattrax://enroll?v=2&email=a%40b.com&x={}",
                "a".repeat(8192)
            ),
        ] {
            let summary = inspect_enroll_uri(&uri);
            assert_eq!(summary.kind, EnrollUriKind::Invalid, "accepted {uri}");
            assert!(
                summary.reason.is_some_and(|reason| !reason.is_empty()),
                "no reason for {uri}"
            );
        }
    }
}
