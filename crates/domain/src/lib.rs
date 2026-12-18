use std::fmt;
use std::str::FromStr;
pub mod oauth;
pub use oauth::*;
use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use specta::Type;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    message: String,
}
impl ParseError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}
impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ParseError {}
fn parse_prefixed_ulid(value: &str, prefix: &str, name: &str) -> Result<String, ParseError> {
    let Some(rest) = value.strip_prefix(prefix) else {
        return Err(ParseError::new(format!(
            "{name} must start with '{prefix}'"
        )));
    };
    if rest.len() != 26 {
        return Err(ParseError::new(format!(
            "{name} must be '{prefix}' followed by a 26-character ULID"
        )));
    }
    if !rest.starts_with(['0', '1', '2', '3', '4', '5', '6', '7']) {
        return Err(ParseError::new(format!(
            "invalid {name}: ULID overflows 128 bits"
        )));
    }
    let ulid = ulid::Ulid::from_str(rest)
        .map_err(|error| ParseError::new(format!("invalid {name}: {error}")))?;
    Ok(format!("{prefix}{ulid}"))
}
macro_rules! id_type {
    ($name:ident, $prefix:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);
        impl Type for $name {
            fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
                specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
            }
        }
        impl $name {
            pub fn generate() -> Self {
                let id = ulid::Ulid::generate().to_string();
                Self(format!("{}{}", $prefix, id))
            }
            pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseError> {
                let value = value.as_ref();
                parse_prefixed_ulid(value, $prefix, stringify!($name)).map(|value| Self(value))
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
            type Err = ParseError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::parse(value)
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                Self::parse(value).map_err(DeError::custom)
            }
        }
    };
}
id_type!(
    TenantId,
    "tnt_",
    "A tenant identifier: `tnt_` followed by a ULID."
);
id_type!(
    TokenId,
    "tok_",
    "An API token identifier: `tok_` followed by a ULID."
);
id_type!(
    SessionId,
    "ses_",
    "A session identifier: `ses_` followed by a ULID."
);
id_type!(
    LoginId,
    "lgn_",
    "A login identifier: `lgn_` followed by a ULID."
);
macro_rules! string_serde {
    ($name:ident, $parse:ident) => {
        impl Type for $name {
            fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
                specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
            }
        }
        impl FromStr for $name {
            type Err = ParseError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::$parse(value)
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.to_string())
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                Self::$parse(&value).map_err(DeError::custom)
            }
        }
    };
}
macro_rules! string_newtype {
    ($name:ident, $parse:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        string_serde!($name, $parse);
    };
}
macro_rules! u32_serde {
    ($name:ident, $what:literal) => {
        impl Type for $name {
            fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
                specta::datatype::DataType::Primitive(specta::datatype::Primitive::u32)
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
        impl FromStr for $name {
            type Err = ParseError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                let parsed = value.parse::<u32>().map_err(|_| {
                    ParseError::new(format!(concat!("invalid ", $what, " '{}'"), value))
                })?;
                Self::new(parsed)
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_u32(self.0)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = u32::deserialize(deserializer)?;
                Self::new(value).map_err(DeError::custom)
            }
        }
    };
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeploymentVersion(u32);
impl DeploymentVersion {
    pub fn new(value: u32) -> Result<Self, ParseError> {
        if value == 0 {
            return Err(ParseError::new("deployment version must be at least 1"));
        }
        Ok(Self(value))
    }
    pub fn get(self) -> u32 {
        self.0
    }
}
u32_serde!(DeploymentVersion, "deployment version");
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SecretRef {
    pub name: SecretName,
    pub version: u32,
}
impl SecretRef {
    pub fn new(name: SecretName, version: u32) -> Result<Self, ParseError> {
        if version == 0 {
            return Err(ParseError::new("secret version must be at least 1"));
        }
        Ok(Self { name, version })
    }
    pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseError> {
        let value = value.as_ref();
        let Some((name, version)) = value.rsplit_once('@') else {
            return Err(ParseError::new(
                "secret references must include a version, for example `name@1`",
            ));
        };
        let name = SecretName::parse(name)?;
        let version = version
            .parse::<u32>()
            .map_err(|_| ParseError::new(format!("invalid secret version '{version}'")))?;
        Self::new(name, version)
    }
}
impl fmt::Display for SecretRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.version)
    }
}
string_serde!(SecretRef, parse);
string_newtype!(
    SecretName,
    parse,
    "A secret name: up to 63 lowercase letters, digits, underscores or hyphens."
);
impl SecretName {
    pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseError> {
        let value = value.as_ref();
        let valid_chars = value
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        let first_ok = value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if !valid_chars || !first_ok || value.len() > 63 {
            return Err(ParseError::new(
                "secret name must match ^[a-z0-9][a-z0-9_-]{0,62}$",
            ));
        }
        Ok(Self(value.to_owned()))
    }
}
string_newtype!(
    Sha256,
    from_hex,
    "A SHA-256 digest, written as 64 lowercase hexadecimal characters."
);
impl Sha256 {
    pub fn from_hex(value: impl AsRef<str>) -> Result<Self, ParseError> {
        let value = value.as_ref();
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(ParseError::new(
                "sha256 must be 64 lowercase hexadecimal characters",
            ));
        }
        Ok(Self(value.to_owned()))
    }
    pub fn from_bytes(bytes: &[u8]) -> Self {
        use sha2::Digest as _;
        let digest = sha2::Sha256::digest(bytes);
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        Self(hex)
    }
    pub fn as_hex(&self) -> &str {
        &self.0
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(OffsetDateTime);
impl Timestamp {
    pub fn now() -> Self {
        Self(OffsetDateTime::now_utc())
    }
    pub const UNIX_EPOCH: Self = Self(OffsetDateTime::UNIX_EPOCH);
    pub fn from_unix_timestamp(seconds: i64) -> Result<Self, ParseError> {
        OffsetDateTime::from_unix_timestamp(seconds)
            .map(Self)
            .map_err(|error| ParseError::new(format!("invalid timestamp: {error}")))
    }
    pub fn unix_timestamp(self) -> i64 {
        self.0.unix_timestamp()
    }
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        self.0.checked_add(duration).map(Self)
    }
    pub fn add_days(self, days: i64) -> Self {
        self.add_seconds(days.saturating_mul(86_400))
    }
    pub fn add_minutes(self, minutes: i64) -> Self {
        self.add_seconds(minutes.saturating_mul(60))
    }
    pub fn add_seconds(self, seconds: i64) -> Self {
        match self.0.checked_add(Duration::seconds(seconds)) {
            Some(value) => Self(value),
            None if seconds < 0 => Self(time::PrimitiveDateTime::MIN.assume_utc()),
            None => Self(time::PrimitiveDateTime::MAX.assume_utc()),
        }
    }
    pub fn parse(value: &str) -> Result<Self, ParseError> {
        OffsetDateTime::parse(value, &Rfc3339)
            .map(|parsed| Self(parsed.to_offset(time::UtcOffset::UTC)))
            .map_err(|error| ParseError::new(format!("invalid timestamp '{value}': {error}")))
    }
}
impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.format(&Rfc3339) {
            Ok(text) => f.write_str(&text),
            Err(_) => write!(f, "{}", self.0.unix_timestamp()),
        }
    }
}
string_serde!(Timestamp, parse);
string_newtype!(Email, parse, "A person's email address.");
impl Email {
    pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseError> {
        let value = value.as_ref().trim();
        let Some((local, domain)) = value.split_once('@') else {
            return Err(ParseError::new(format!(
                "invalid email address '{value}': missing '@'"
            )));
        };
        if local.is_empty()
            || domain.is_empty()
            || domain.contains('@')
            || value.chars().any(|c| c.is_whitespace())
        {
            return Err(ParseError::new(format!("invalid email address '{value}'")));
        }
        Ok(Self(value.to_ascii_lowercase()))
    }
}
pub fn now() -> Timestamp {
    Timestamp::now()
}
/// Decode a URL query component (%XX escapes, with + as a space).
pub fn percent_decode(input: &str) -> Result<String, &'static str> {
    let bad = || "bad percent encoding";
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let hex = bytes.get(index + 1..index + 3).ok_or_else(bad)?;
                let hex = std::str::from_utf8(hex).map_err(|_| bad())?;
                out.push(u8::from_str_radix(hex, 16).map_err(|_| bad())?);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "not UTF-8")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Tenant {
    pub id: TenantId,
    pub name: String,
    pub created_at: Timestamp,
    pub active_deployment: Option<DeploymentVersion>,
    pub deleted_at: Option<Timestamp>,
    pub restore_by: Option<Timestamp>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Issue {
    pub code: String,
    pub pointer: String,
    pub message: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DeploymentStatus {
    Pending,
    Approved,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind")]
pub enum Actor {
    Account {
        email: Email,
    },
    Github {
        repository: String,
        #[serde(rename = "ref")]
        git_ref: String,
        environment: Option<String>,
        workflow: Option<String>,
        run_id: Option<String>,
        sha: Option<String>,
    },
}
impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Actor::Account { email } => write!(f, "{email}"),
            Actor::Github {
                repository,
                git_ref,
                environment,
                workflow,
                run_id,
                sha,
            } => {
                write!(f, "GitHub {repository}@{git_ref}")?;
                if let Some(environment) = environment {
                    write!(f, " ({environment})")?;
                }
                if let Some(workflow) = workflow {
                    write!(f, " in {workflow}")?;
                }
                if let Some(run_id) = run_id {
                    write!(f, " run {run_id}")?;
                }
                if let Some(sha) = sha {
                    write!(f, " [{sha}]")?;
                }
                Ok(())
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Deployment {
    pub version: DeploymentVersion,
    pub status: DeploymentStatus,
    pub active: bool,
    pub base: Option<DeploymentVersion>,
    pub message: Option<String>,
    pub created_at: Timestamp,
    pub created_by: Actor,
    pub approved_at: Option<Timestamp>,
    pub approved_by: Option<Actor>,
    #[serde(default)]
    pub warnings: Vec<Issue>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeploymentDetail {
    #[serde(flatten)]
    pub deployment: Deployment,
    pub secrets: Vec<SecretRef>,
    pub files: Vec<FileInfo>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SecretInfo {
    pub name: SecretName,
    pub latest_version: u32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub deleted_at: Option<Timestamp>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SecretVersionInfo {
    pub name: SecretName,
    pub version: u32,
    pub created_at: Timestamp,
}
impl SecretVersionInfo {
    pub fn reference(&self) -> SecretRef {
        SecretRef {
            name: self.name.clone(),
            version: self.version,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FileInfo {
    pub sha256: Sha256,
    pub size: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Account {
    pub email: Email,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TokenInfo {
    pub id: TokenId,
    pub expires_at: Timestamp,
    pub last_used_at: Option<Timestamp>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Envelope {
    pub v: u8,
    pub kid: String,
    pub nonce: String,
    pub ciphertext: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DownloadTarget {
    pub sha256: Sha256,
    pub url: String,
    pub expires_at: Timestamp,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SingleUpload {
    pub sha256: Sha256,
    pub url: String,
    pub headers: std::collections::BTreeMap<String, String>,
    pub expires_at: Timestamp,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MultipartUpload {
    pub sha256: Sha256,
    pub size: u64,
    pub upload_id: String,
    pub part_size: u64,
    pub part_count: u32,
    pub expires_at: Timestamp,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum UploadTarget {
    Single(SingleUpload),
    Multipart(MultipartUpload),
}
impl UploadTarget {
    pub fn sha256(&self) -> &Sha256 {
        match self {
            UploadTarget::Single(single) => &single.sha256,
            UploadTarget::Multipart(multipart) => &multipart.sha256,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PartUpload {
    pub part_number: u32,
    pub url: String,
    pub headers: std::collections::BTreeMap<String, String>,
    pub expires_at: Timestamp,
}
