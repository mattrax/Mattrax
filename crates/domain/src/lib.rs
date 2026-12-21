//! Shared domain types for Mattrax.
//!
//! This crate holds the identifiers, records and values that the configuration
//! crate, depot, API and CLI all agree on. It contains no I/O, database or HTTP
//! code, and its only dependencies are serde, specta, time and ulid.

use std::fmt;
use std::str::FromStr;

pub mod oauth;
pub use oauth::*;

use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use specta::Type;
use time::format_description::well_known::Rfc3339;
use time::{Date, Duration, OffsetDateTime, Time};

/// An error parsing a domain value.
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
    // 26 base32 characters hold 130 bits; the decoder silently drops the top
    // two, so a leading character above 7 would alias another identifier.
    if !rest.starts_with(['0', '1', '2', '3', '4', '5', '6', '7']) {
        return Err(ParseError::new(format!(
            "invalid {name}: ULID overflows 128 bits"
        )));
    }
    let ulid = ulid::Ulid::from_str(rest)
        .map_err(|error| ParseError::new(format!("invalid {name}: {error}")))?;
    // ULIDs decode case-insensitively, so store the canonical uppercase form:
    // identifiers are compared and looked up as strings.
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
            /// Generate a fresh identifier.
            pub fn generate() -> Self {
                let id = ulid::Ulid::generate().to_string();
                Self(format!("{}{}", $prefix, id))
            }

            /// Parse an identifier, checking its prefix and ULID.
            pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseError> {
                let value = value.as_ref();
                parse_prefixed_ulid(value, $prefix, stringify!($name)).map(|value| Self(value))
            }

            /// The identifier as a string slice.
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

/// A deployment version number, starting at 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeploymentVersion(u32);

impl Type for DeploymentVersion {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::u32)
    }
}

impl DeploymentVersion {
    /// Construct a version, rejecting zero.
    pub fn new(value: u32) -> Result<Self, ParseError> {
        if value == 0 {
            return Err(ParseError::new("deployment version must be at least 1"));
        }
        Ok(Self(value))
    }

    /// The raw version number.
    pub fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for DeploymentVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for DeploymentVersion {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let parsed = value
            .parse::<u32>()
            .map_err(|_| ParseError::new(format!("invalid deployment version '{value}'")))?;
        Self::new(parsed)
    }
}

impl Serialize for DeploymentVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.0)
    }
}

impl<'de> Deserialize<'de> for DeploymentVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u32::deserialize(deserializer)?;
        Self::new(value).map_err(DeError::custom)
    }
}

/// A reference to one immutable version of a secret: `name@version`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SecretRef {
    /// The secret's name.
    pub name: SecretName,
    /// The secret's version, starting at 1.
    pub version: u32,
}

impl SecretRef {
    /// Construct a reference, rejecting version zero.
    pub fn new(name: SecretName, version: u32) -> Result<Self, ParseError> {
        if version == 0 {
            return Err(ParseError::new("secret version must be at least 1"));
        }
        Ok(Self { name, version })
    }

    /// Parse a `name@version` reference.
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

impl FromStr for SecretRef {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for SecretRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for SecretRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(DeError::custom)
    }
}

impl Type for SecretRef {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

/// A secret name: up to 63 lowercase letters, digits, underscores or hyphens.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SecretName(String);

impl Type for SecretName {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

impl SecretName {
    /// Parse and validate a secret name.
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

    /// The name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SecretName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for SecretName {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for SecretName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SecretName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(DeError::custom)
    }
}

/// A SHA-256 digest, written as 64 lowercase hexadecimal characters.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha256(String);

impl Type for Sha256 {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

impl Sha256 {
    /// Parse a 64-character lowercase hex digest.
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

    /// Hash bytes with SHA-256.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        // Small, dependency-free SHA-256 implementation.
        let digest = sha256(bytes);
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        Self(hex)
    }

    /// The digest as lowercase hex.
    pub fn as_hex(&self) -> &str {
        &self.0
    }
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut a = h[0];
        let mut b = h[1];
        let mut c = h[2];
        let mut d = h[3];
        let mut e = h[4];
        let mut f = h[5];
        let mut g = h[6];
        let mut hh = h[7];
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Sha256 {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::from_hex(value)
    }
}

impl Serialize for Sha256 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Sha256 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::from_hex(value).map_err(DeError::custom)
    }
}

/// A UTC timestamp, serialised as RFC 3339.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(OffsetDateTime);

impl Type for Timestamp {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

impl Timestamp {
    /// The current time in UTC.
    pub fn now() -> Self {
        Self(OffsetDateTime::now_utc())
    }

    /// Midpoint of the Unix epoch (1970-01-01T00:00:00Z).
    pub const UNIX_EPOCH: Self = Self(OffsetDateTime::UNIX_EPOCH);

    /// Construct from seconds since the Unix epoch.
    pub fn from_unix_timestamp(seconds: i64) -> Result<Self, ParseError> {
        OffsetDateTime::from_unix_timestamp(seconds)
            .map(Self)
            .map_err(|error| ParseError::new(format!("invalid timestamp: {error}")))
    }

    /// Seconds since the Unix epoch.
    pub fn unix_timestamp(self) -> i64 {
        self.0.unix_timestamp()
    }

    /// Add a duration, returning `None` if the result is out of range.
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        self.0.checked_add(duration).map(Self)
    }

    /// Add a duration, saturating at the representable timestamp bounds.
    fn saturating_add(self, duration: Duration) -> Self {
        match self.0.checked_add(duration) {
            Some(value) => Self(value),
            None if duration.is_negative() => {
                Self(OffsetDateTime::new_utc(Date::MIN, Time::MIDNIGHT))
            }
            None => Self(OffsetDateTime::new_utc(Date::MAX, Time::MAX)),
        }
    }

    /// Add days, saturating rather than panicking on overflow.
    pub fn add_days(self, days: i64) -> Self {
        match days.checked_mul(86_400) {
            Some(seconds) => self.add_seconds(seconds),
            None if days < 0 => self.saturating_add(Duration::seconds(i64::MIN)),
            None => self.saturating_add(Duration::seconds(i64::MAX)),
        }
    }

    /// Add minutes, saturating rather than panicking on overflow.
    pub fn add_minutes(self, minutes: i64) -> Self {
        match minutes.checked_mul(60) {
            Some(seconds) => self.add_seconds(seconds),
            None if minutes < 0 => self.saturating_add(Duration::seconds(i64::MIN)),
            None => self.saturating_add(Duration::seconds(i64::MAX)),
        }
    }

    /// Add seconds, saturating rather than panicking on overflow.
    pub fn add_seconds(self, seconds: i64) -> Self {
        self.saturating_add(Duration::seconds(seconds))
    }

    /// Parse an RFC 3339 string, converting it to UTC.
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

impl FromStr for Timestamp {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(DeError::custom)
    }
}

/// A person's email address.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Email(String);

impl Type for Email {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

impl Email {
    /// Parse a basic email address.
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

    /// The address as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Email {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Email {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for Email {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Email {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(DeError::custom)
    }
}

/// A source of the current wall-clock time.
///
/// Services take a `Clock` so tests and simulations can advance time without
/// sleeping or depending on the host clock.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> Timestamp;
}

/// The real system clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }
}

/// The current time as a timestamp.
pub fn now() -> Timestamp {
    Timestamp::now()
}

/// An organisation managed by Mattrax.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Tenant {
    /// The tenant's identifier.
    pub id: TenantId,
    /// Display name for the tenant.
    pub name: String,
    /// When the tenant was created.
    pub created_at: Timestamp,
    /// Version of the deployment rolled out to devices.
    pub active_deployment: Option<DeploymentVersion>,
    /// When the tenant was deleted.
    pub deleted_at: Option<Timestamp>,
    /// Last moment a deleted tenant can be restored.
    pub restore_by: Option<Timestamp>,
}

/// One problem or warning about a request, configuration or deployment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Issue {
    /// Stable machine-readable code, such as `missing-secret` or `stale-base`.
    pub code: String,
    /// JSON pointer to the offending value in the request body, resolved configuration or deployment.
    pub pointer: String,
    /// Human-readable explanation of the problem or warning.
    pub message: String,
}

/// Where a deployment is in the approval flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DeploymentStatus {
    /// Waiting for approval.
    Pending,
    /// Approved and ready to promote.
    Approved,
}

/// Who performed an action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind")]
pub enum Actor {
    /// An account.
    Account {
        /// The account's email address.
        email: Email,
    },
    /// A GitHub Actions workflow.
    Github {
        /// Repository in `owner/name` form.
        repository: String,
        /// Git ref the workflow ran on.
        #[serde(rename = "ref")]
        git_ref: String,
        /// GitHub environment the job ran in.
        environment: Option<String>,
        /// Workflow that ran.
        workflow: Option<String>,
        /// Workflow run identifier.
        run_id: Option<String>,
        /// Commit the workflow ran on.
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

/// A snapshot of a tenant's configuration, files and secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Deployment {
    /// The deployment's version number, unique within the tenant.
    pub version: DeploymentVersion,
    /// Where the deployment is in the approval flow.
    pub status: DeploymentStatus,
    /// Whether this deployment is rolled out to devices.
    pub active: bool,
    /// Version that was active when this deployment was created.
    pub base: Option<DeploymentVersion>,
    /// Note describing the change.
    pub message: Option<String>,
    /// When the deployment was created.
    pub created_at: Timestamp,
    /// Who created the deployment.
    pub created_by: Actor,
    /// When the deployment was approved.
    pub approved_at: Option<Timestamp>,
    /// Who approved the deployment.
    pub approved_by: Option<Actor>,
    /// Risky changes and problems recorded for this deployment. Approving a
    /// deployment that has warnings requires acknowledging them.
    #[serde(default)]
    pub warnings: Vec<Issue>,
}

/// A deployment with the secrets and files it contains.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeploymentDetail {
    #[serde(flatten)]
    pub deployment: Deployment,
    /// References to the secret versions the deployment uses.
    pub secrets: Vec<SecretRef>,
    /// Files the configuration references.
    pub files: Vec<FileInfo>,
}

/// A stored secret. Values are never returned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SecretInfo {
    /// The secret's name.
    pub name: SecretName,
    /// The highest version of the secret.
    pub latest_version: u32,
    /// When the secret was first created.
    pub created_at: Timestamp,
    /// When the secret's latest version was created.
    pub updated_at: Timestamp,
    /// When the secret was soft-deleted. Present only for deleted secrets.
    pub deleted_at: Option<Timestamp>,
}

/// A newly created immutable secret version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SecretVersionInfo {
    /// The secret's name.
    pub name: SecretName,
    /// The new version number.
    pub version: u32,
    /// When this version was created.
    pub created_at: Timestamp,
}

impl SecretVersionInfo {
    /// The reference to this version.
    pub fn reference(&self) -> SecretRef {
        SecretRef {
            name: self.name.clone(),
            version: self.version,
        }
    }
}

/// A stored file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FileInfo {
    /// SHA-256 hash of the file's contents.
    pub sha256: Sha256,
    /// Size of the file in bytes.
    pub size: u64,
}

/// A person who administers tenants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Account {
    /// The account's email address.
    pub email: Email,
}

/// An API token. The token itself is never returned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TokenInfo {
    /// The token's identifier.
    pub id: TokenId,
    /// When the token expires.
    pub expires_at: Timestamp,
    /// When the token was last used.
    pub last_used_at: Option<Timestamp>,
}

/// An encrypted secret envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Envelope {
    pub v: u8,
    pub kid: String,
    pub nonce: String,
    pub ciphertext: String,
}

/// A presigned URL for downloading one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DownloadTarget {
    /// SHA-256 hash of the file's contents.
    pub sha256: Sha256,
    /// URL to `GET` the file from.
    pub url: String,
    /// When the URL stops working.
    pub expires_at: Timestamp,
}

/// A presigned URL for uploading a file in one request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SingleUpload {
    /// SHA-256 hash of the file's contents.
    pub sha256: Sha256,
    /// URL to `PUT` the file to.
    pub url: String,
    /// Headers to send with the request.
    pub headers: std::collections::BTreeMap<String, String>,
    /// When the URL stops working.
    pub expires_at: Timestamp,
}

/// A multipart upload for a large file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MultipartUpload {
    /// SHA-256 hash of the file's contents.
    pub sha256: Sha256,
    /// Size of the file in bytes.
    pub size: u64,
    /// The multipart upload's identifier.
    pub upload_id: String,
    /// Size of each part in bytes. The last part may be smaller.
    pub part_size: u64,
    /// Number of parts to upload.
    pub part_count: u32,
    /// When the upload expires.
    pub expires_at: Timestamp,
}

/// Where and how to upload one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum UploadTarget {
    /// Upload the whole file with one request.
    Single(SingleUpload),
    /// Upload the file in parts.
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

/// A presigned URL for uploading one part of a multipart upload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PartUpload {
    /// The part number, starting at 1.
    pub part_number: u32,
    /// URL to `PUT` the part to.
    pub url: String,
    /// Headers to send with the request.
    pub headers: std::collections::BTreeMap<String, String>,
    /// When the URL stops working.
    pub expires_at: Timestamp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_arithmetic_saturates_at_bounds() {
        let epoch = Timestamp::UNIX_EPOCH;
        assert_eq!(epoch.add_seconds(90).unix_timestamp(), 90);
        assert_eq!(epoch.add_minutes(2).unix_timestamp(), 120);
        assert_eq!(epoch.add_days(1).unix_timestamp(), 86_400);

        let future = epoch.add_days(i64::MAX);
        assert!(future > epoch.add_days(1));
        assert_eq!(future, future.add_days(i64::MAX));
        let past = epoch.add_days(i64::MIN);
        assert!(past < epoch.add_days(-1));
        assert_eq!(past, past.add_days(i64::MIN));
        assert_eq!(epoch.add_minutes(i64::MAX), epoch.add_seconds(i64::MAX));
        assert_eq!(epoch.add_minutes(i64::MIN), epoch.add_seconds(i64::MIN));
        assert_eq!(
            epoch.add_seconds(i64::MAX).add_seconds(1),
            epoch.add_seconds(i64::MAX)
        );
        assert_eq!(
            epoch.add_seconds(i64::MIN).add_seconds(-1),
            epoch.add_seconds(i64::MIN)
        );
    }

    #[test]
    fn timestamp_round_trips_rfc3339() {
        let original = Timestamp::parse("2026-12-18T01:02:03Z").expect("parse timestamp");
        let encoded = original.to_string();
        assert_eq!(Timestamp::parse(&encoded), Ok(original));
        assert!(Timestamp::parse("not-a-timestamp").is_err());
    }
}
