//! Shared SQL helpers used by the SQL depot backends.

use std::future::Future;

use android_dm_declarations::DeclarationStatus;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{CommandId, DeviceId, WakeReason};
use mttx_domain::{CommandKind, DeploymentVersion, Issue, Sha256, Timestamp};
use mttx_sql::{Encode, FromValue, Value};

use crate::Error;
use crate::device::Resume;
use crate::lifecycle::CommandState;

/// Runs a depot method's body as one unit, naming `operation` on any error it returns.
pub(crate) async fn op<T>(
    operation: &'static str,
    body: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    body.await.map_err(|error| error.during(operation))
}

/// Stores a local enum as the text its `as_str` gives, and reads it back with `parse`.
macro_rules! sql_text_enum {
    ($($ty:ty),* $(,)?) => {$(
        impl Encode for $ty {
            fn encode(self) -> Result<Value, mttx_sql::Error> {
                Ok(Value::Text(self.as_str().to_owned()))
            }
        }

        impl FromValue for $ty {
            fn from_value(value: Value) -> Result<Self, mttx_sql::Error> {
                let text = String::from_value(value)?;
                <$ty>::parse(&text).ok_or_else(|| {
                    mttx_sql::Error::decode(format!("invalid {} '{text}'", stringify!($ty)))
                })
            }
        }
    )*};
}

sql_text_enum!(CommandState);

/// A type from another crate that is stored as text.
pub trait TextCode: Sized {
    fn to_code(&self) -> String;
    fn from_code(code: &str) -> Option<Self>;
}

/// A [`TextCode`] value as a column. Read with `FromValue`, it fails on unknown text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text<T>(pub T);

impl<T: TextCode> Encode for Text<T> {
    fn encode(self) -> Result<Value, mttx_sql::Error> {
        Ok(Value::Text(self.0.to_code()))
    }
}

impl<T: TextCode> FromValue for Text<T> {
    fn from_value(value: Value) -> Result<Self, mttx_sql::Error> {
        let text = String::from_value(value)?;
        T::from_code(&text)
            .map(Text)
            .ok_or_else(|| mttx_sql::Error::decode(format!("invalid stored value '{text}'")))
    }
}

impl TextCode for ManagementMode {
    fn to_code(&self) -> String {
        match self {
            Self::WorkProfile => "work_profile".to_owned(),
            Self::DeviceOwner => "device_owner".to_owned(),
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        match code {
            "work_profile" => Some(Self::WorkProfile),
            "device_owner" => Some(Self::DeviceOwner),
            _ => None,
        }
    }
}

impl TextCode for WakeReason {
    fn to_code(&self) -> String {
        match self {
            Self::DesiredStateChanged => "desired_state_changed",
            Self::CommandQueued => "command_queued",
            Self::CertificateRevoked => "certificate_revoked",
            Self::Unenrolled => "unenrolled",
        }
        .to_owned()
    }

    fn from_code(code: &str) -> Option<Self> {
        match code {
            "desired_state_changed" => Some(Self::DesiredStateChanged),
            "command_queued" => Some(Self::CommandQueued),
            "certificate_revoked" => Some(Self::CertificateRevoked),
            "unenrolled" => Some(Self::Unenrolled),
            _ => None,
        }
    }
}

impl TextCode for CommandId {
    fn to_code(&self) -> String {
        self.as_str().to_owned()
    }

    fn from_code(code: &str) -> Option<Self> {
        Some(CommandId::new(code))
    }
}

impl TextCode for DeviceId {
    fn to_code(&self) -> String {
        self.as_str().to_owned()
    }

    fn from_code(code: &str) -> Option<Self> {
        Some(DeviceId::new(code))
    }
}

impl TextCode for Resume {
    fn to_code(&self) -> String {
        match self {
            Self::Enrolling => "enrolling".to_owned(),
            Self::Enrolled => "enrolled".to_owned(),
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        match code {
            "enrolling" => Some(Self::Enrolling),
            "enrolled" => Some(Self::Enrolled),
            _ => None,
        }
    }
}

impl TextCode for CommandKind {
    fn to_code(&self) -> String {
        self.as_str().to_owned()
    }

    fn from_code(code: &str) -> Option<Self> {
        CommandKind::parse(code)
    }
}

/// The SQL text of a list of values, for an `IN (…)` or a `NOT IN (…)` clause.
pub fn sql_list<T>(values: &[T], text: fn(&T) -> &'static str) -> String {
    values
        .iter()
        .map(|value| format!("'{}'", text(value)))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn placeholders(count: usize) -> String {
    let mut out = String::with_capacity(count * 3);
    for index in 0..count {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('?');
    }
    out
}

pub fn row_placeholders(rows: usize, columns: usize) -> String {
    let mut out = String::with_capacity(rows * (columns * 3 + 2));
    for row in 0..rows {
        if row > 0 {
            out.push_str(", ");
        }
        out.push('(');
        for column in 0..columns {
            if column > 0 {
                out.push_str(", ");
            }
            out.push('?');
        }
        out.push(')');
    }
    out
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

pub fn stale_base_warning(
    base: Option<DeploymentVersion>,
    active: Option<DeploymentVersion>,
) -> Issue {
    Issue {
        code: "stale-base".to_owned(),
        pointer: "/base".to_owned(),
        message: format!(
            "the active deployment changed since this one was created (base {}, active {})",
            base.map(|v| v.to_string())
                .unwrap_or_else(|| "none".to_owned()),
            active
                .map(|v| v.to_string())
                .unwrap_or_else(|| "none".to_owned())
        ),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AndroidPlatformState {
    #[serde(default)]
    pub last_status_token: Option<Sha256>,
    #[serde(default)]
    pub statuses: Vec<DeclarationStatus>,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl AndroidPlatformState {
    pub fn decode(raw: &str) -> Result<Self, Error> {
        Ok(serde_json::from_str(raw)?)
    }

    pub fn encode(&self) -> Result<String, Error> {
        Ok(serde_json::to_string(self)?)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApplePlatformState {
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub push_token: Option<Vec<u8>>,
    #[serde(default)]
    pub push_magic: Option<String>,
    #[serde(default)]
    pub unlock_token: Option<Vec<u8>>,
    #[serde(default)]
    pub bootstrap_token: Option<Vec<u8>>,
    #[serde(default)]
    pub last_woken_at: Option<Timestamp>,
}

impl ApplePlatformState {
    pub fn decode(raw: &str) -> Result<Self, Error> {
        Ok(serde_json::from_str(raw)?)
    }

    pub fn encode(&self) -> Result<String, Error> {
        Ok(serde_json::to_string(self)?)
    }
}
