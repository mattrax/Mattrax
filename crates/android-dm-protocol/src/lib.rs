use android_dm_declarations::DeclarationStatus;
use android_dm_policy::{DeviceFacts, ManagementMode};
use mttx_domain::{Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
pub const MDM_PREFIX: &str = "/mdm/v1";
pub const WELL_KNOWN_ENROLLMENT: &str = "/.well-known/mattrax-android-enrollment";
pub const ENROLL_HOST: &str = "enroll";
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryDocument {
    pub tenant_id: TenantId,
    pub tenant_name: String,
    pub domain: String,
    pub server_url: String,
    pub renewal_url: String,
    pub root_ca_pem: String,
    pub root_ca_spki_sha256: String,
    pub supported_modes: Vec<ManagementMode>,
    pub enrollment_session_url: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnrollLink {
    Setup,
    Email {
        email: mttx_domain::Email,
        mode: Option<ManagementMode>,
    },
    Token {
        server: String,
        ca_pin: String,
        token: String,
        mode: ManagementMode,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnrollCallback {
    pub session: String,
    pub state: String,
    pub outcome: Result<String, String>,
}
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
            Self::UnsupportedVersion(v) => write!(
                f,
                "unsupported enrollment URI version '{v}'; update the app"
            ),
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
fn invalid(name: &str, reason: impl Into<String>) -> EnrollUriError {
    EnrollUriError::InvalidParameter(name.into(), reason.into())
}
fn missing(name: &'static str) -> EnrollUriError {
    EnrollUriError::MissingParameter(name)
}
fn conflict(message: &str) -> EnrollUriError {
    EnrollUriError::ConflictingParameters(message.into())
}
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
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode_component(key)?;
        let value = decode_component(value)?;
        if value.len() > MAX_PARAM_LEN {
            return Err(invalid(&key, "value is too long"));
        }
        const RECOGNIZED: &str = "v email token server ca mode session state code error";
        if !RECOGNIZED.split_whitespace().any(|name| name == key) {
            continue;
        }
        if params.insert(key.clone(), value).is_some() {
            return Err(EnrollUriError::DuplicateParameter(key));
        }
    }
    Ok(ParsedUri {
        path: path.trim_matches('/'),
        params,
    })
}
fn decode_component(input: &str) -> Result<String, EnrollUriError> {
    mttx_domain::percent_decode(input).map_err(|reason| invalid("uri", reason))
}
fn check_version(params: &BTreeMap<String, String>) -> Result<(), EnrollUriError> {
    let version = params.get("v").ok_or(missing("v"))?;
    if version != "1" {
        return Err(EnrollUriError::UnsupportedVersion(version.clone()));
    }
    Ok(())
}
pub fn parse_enroll_uri(raw: &str) -> Result<EnrollLink, EnrollUriError> {
    let parsed = parse_uri(raw)?;
    if parsed.path.is_empty() {
        parse_enroll_start(&parsed.params)
    } else {
        Err(EnrollUriError::NotEnrollUri)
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
        return Err(invalid(
            "uri",
            "callback parameters are not accepted on the enrollment link",
        ));
    }
    let email = params.get("email");
    let token = params.get("token");
    if email.is_some() && token.is_some() {
        return Err(conflict("email and token are mutually exclusive"));
    }
    let mode = params
        .get("mode")
        .map(|text| parse_mode(text))
        .transpose()?;
    match (email, token) {
        (None, None) => Err(missing("email or token")),
        (Some(email), None) => {
            if params.contains_key("server") || params.contains_key("ca") {
                return Err(conflict("server and ca are only valid with a token"));
            }
            let email = mttx_domain::Email::parse(email)
                .map_err(|error| invalid("email", error.to_string()))?;
            Ok(EnrollLink::Email { email, mode })
        }
        (None, Some(token)) => {
            let mode = mode.ok_or(missing("mode"))?;
            let server = params.get("server").ok_or(missing("server"))?;
            let ca = params.get("ca").ok_or(missing("ca"))?;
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
fn parse_mode(text: &str) -> Result<ManagementMode, EnrollUriError> {
    match text {
        "work_profile" => Ok(ManagementMode::WorkProfile),
        "device_owner" => Ok(ManagementMode::DeviceOwner),
        other => Err(invalid("mode", format!("unknown mode '{other}'"))),
    }
}
fn validate_server_origin(server: &str) -> Result<(), EnrollUriError> {
    let Some(rest) = server.strip_prefix("https://") else {
        return Err(invalid("server", "must be an https origin"));
    };
    if rest.is_empty()
        || rest.contains(['/', '?', '#', '@'])
        || rest.chars().any(char::is_whitespace)
    {
        return Err(invalid(
            "server",
            "must be an https origin without path, query, fragment or credentials",
        ));
    }
    Ok(())
}
fn validate_ca_pin(ca: &str) -> Result<(), EnrollUriError> {
    if ca.contains('=') {
        return Err(invalid("ca", "must be unpadded base64url"));
    }
    let decoded = b64url::decode(ca).map_err(|error| invalid("ca", error))?;
    if decoded.len() != 32 {
        return Err(invalid("ca", "must decode to a 32-byte SHA-256 digest"));
    }
    Ok(())
}
fn validate_token(token: &str) -> Result<(), EnrollUriError> {
    if token.is_empty()
        || token.len() > 512
        || token.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid("token", "must be a non-empty single-line token"));
    }
    Ok(())
}
pub fn parse_enroll_callback(raw: &str) -> Result<EnrollCallback, EnrollUriError> {
    let parsed = parse_uri(raw)?;
    if parsed.path != "callback" {
        return Err(EnrollUriError::NotEnrollUri);
    }
    let params = parsed.params;
    check_version(&params)?;
    let required = |name: &'static str| {
        params
            .get(name)
            .filter(|value| !value.is_empty())
            .cloned()
            .ok_or(missing(name))
    };
    let session = required("session")?;
    let state = required("state")?;
    let outcome = match (params.get("code").cloned(), params.get("error").cloned()) {
        (Some(code), None) if !code.is_empty() => Ok(code),
        (None, Some(error)) if !error.is_empty() => Err(error),
        (Some(_), Some(_)) => return Err(conflict("code and error cannot both be present")),
        _ => return Err(missing("code or error")),
    };
    Ok(EnrollCallback {
        session,
        state,
        outcome,
    })
}
macro_rules! wire_id {
    ($name:ident, $prefix:literal) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(String);
        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            pub fn generate() -> Self {
                Self(format!("{}{}", $prefix, ulid::Ulid::generate()))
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
wire_id!(CertificateId, "crt_");
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentStartRequest {
    pub mode: ManagementMode,
    pub csr_der_b64: String,
    pub csr_public_key_sha256: String,
    pub pkce_challenge: String,
    pub state: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub email: Option<mttx_domain::Email>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentStartResponse {
    pub session_id: EnrollmentSessionId,
    pub state: String,
    pub expires_at: Timestamp,
    #[serde(default)]
    pub authorization_url: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentCompleteRequest {
    pub code: String,
    pub pkce_verifier: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentCompleteResponse {
    pub device_id: DeviceId,
    pub tenant_id: TenantId,
    pub mode: ManagementMode,
    pub certificate_id: CertificateId,
    pub certificate_chain_pem: String,
    pub root_ca_pem: String,
    pub server_url: String,
    pub renewal_url: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
}
pub use android_dm_declarations::ManifestSync as ManifestChange;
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandOutcome {
    Received,
    Completed,
    Failed,
    Unsupported,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAck {
    pub id: CommandId,
    pub outcome: CommandOutcome,
    #[serde(default)]
    pub detail: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncRequest {
    #[serde(default)]
    pub manifest_token: Option<Sha256>,
    #[serde(default)]
    pub status_token: Option<Sha256>,
    #[serde(default)]
    pub statuses: Option<Vec<DeclarationStatus>>,
    #[serde(default)]
    pub facts: DeviceFacts,
    #[serde(default)]
    pub command_acks: Vec<CommandAck>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncResponse {
    pub server_time: Timestamp,
    pub manifest: ManifestChange,
    pub status_ack: Sha256,
    pub request_status: bool,
    pub commands: Vec<Command>,
    #[serde(default)]
    pub full_resync: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenewCertificateRequest {
    pub csr_der_b64: String,
    pub csr_public_key_sha256: String,
    #[serde(default)]
    pub current_certificate_id: Option<CertificateId>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenewCertificateResponse {
    pub certificate_id: CertificateId,
    pub certificate_chain_pem: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmCertificateRequest {
    pub certificate_id: CertificateId,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmCertificateResponse {
    pub certificate_id: CertificateId,
    pub activated_at: Timestamp,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserUnenrollRequest {
    #[serde(default)]
    pub reason: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnenrollReportRequest {
    #[serde(default)]
    pub reason: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnenrollResponse {
    pub state: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeReason {
    DesiredStateChanged,
    CommandQueued,
    CertificateRevoked,
    Unenrolled,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeEvent {
    pub id: String,
    pub reason: WakeReason,
    pub occurred_at: Timestamp,
}
impl WakeEvent {
    pub fn to_sse_frame(&self) -> String {
        let data = serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned());
        format!("id: {}\nevent: wake\ndata: {}\n\n", self.id, data)
    }
}
pub const SSE_HEARTBEAT: &str = ": heartbeat\n\n";
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn valid_ca() -> String {
        b64url::encode(&[7u8; 32])
    }
    #[rustfmt::skip]
    #[test]
    fn parses_plain_setup_link() {
        assert_eq!(parse_enroll_uri("mattrax://enroll").unwrap(), EnrollLink::Setup);
    }
    #[rustfmt::skip]
    #[test]
    fn parses_email_link_and_extracts_domain_only_for_discovery() {
        match parse_enroll_uri("mattrax://enroll?v=1&email=alice%40example.com&mode=work_profile").unwrap() {
            EnrollLink::Email { email, mode } => { assert_eq!(email.as_str(), "alice@example.com"); assert_eq!(mode, Some(ManagementMode::WorkProfile)); }
            other => panic!("unexpected {other:?}"),
        }
    }
    #[rustfmt::skip]
    #[test]
    fn parses_token_link() {
        let ca = valid_ca();
        let uri = format!("mattrax://enroll?v=1&server=https%3A%2F%2Fmdm.acme.example&ca={ca}&token=abc123&mode=device_owner&future=x");
        match parse_enroll_uri(&uri).unwrap() {
            EnrollLink::Token { server, ca_pin, token, mode } => {
                assert_eq!(server, "https://mdm.acme.example"); assert_eq!(ca_pin, ca); assert_eq!(token, "abc123"); assert_eq!(mode, ManagementMode::DeviceOwner);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    #[rustfmt::skip]
    #[test]
    fn rejects_untrusted_links() {
        assert!(matches!(parse_enroll_uri("mattrax://enroll?v=2&email=a%40b.com"), Err(EnrollUriError::UnsupportedVersion(_))));
        assert!(matches!(parse_enroll_uri("mattrax://enroll?v=1&email=a%40b.com&token=x"), Err(EnrollUriError::ConflictingParameters(_))));
        assert!(matches!(parse_enroll_uri("mattrax://enroll?v=1&token=x&server=http%3A%2F%2Fmdm.example&ca=abc&mode=device_owner"), Err(EnrollUriError::InvalidParameter(_, _))));
        assert!(matches!(parse_enroll_uri("mattrax://enroll?v=1&email=a%40b.com&email=c%40d.com"), Err(EnrollUriError::DuplicateParameter(_))));
        let ca = valid_ca();
        for server in ["https%3A%2F%2Fmdm.example%2Fpath", "https%3A%2F%2Fuser%3Apass%40mdm.example", "https%3A%2F%2Fmdm.example%3Fq%3D1"] {
            let uri = format!("mattrax://enroll?v=1&server={server}&ca={ca}&token=t&mode=device_owner");
            assert!(matches!(parse_enroll_uri(&uri), Err(EnrollUriError::InvalidParameter(_, _))));
        }
        assert!(matches!(parse_enroll_uri("mattrax://enroll?v=1&token=t&mode=device_owner"), Err(EnrollUriError::MissingParameter("server"))));
    }
    #[rustfmt::skip]
    #[test]
    fn parses_callback_and_rejects_bad_combinations() {
        let callback = parse_enroll_callback("mattrax://enroll/callback?v=1&session=ens_1&state=st&code=one").unwrap();
        assert_eq!(callback.session, "ens_1"); assert_eq!(callback.outcome, Ok("one".into()));
        assert!(parse_enroll_callback("mattrax://enroll/callback?v=1&session=ens_1&state=st&code=a&error=b").is_err());
        assert!(parse_enroll_callback("mattrax://enroll?v=1&session=ens_1&state=st&code=a").is_err());
    }
    #[rustfmt::skip]
    #[test]
    fn sse_frame_contains_id_and_json() {
        let event = WakeEvent { id: "42".into(), reason: WakeReason::CommandQueued, occurred_at: Timestamp::UNIX_EPOCH }; let frame = event.to_sse_frame(); assert!(frame.contains("id: 42\n")); assert!(frame.contains("event: wake\n")); assert!(frame.contains("command_queued"));
    }
}
