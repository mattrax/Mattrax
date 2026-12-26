//! Shared SQL helpers and column definitions used by the SQL depot backends.

use std::future::Future;

use android_dm_declarations::{DeclarationStatus, PolicyId};
use android_dm_policy::ManagementMode;
use android_dm_protocol::WakeReason;
use mttx_domain::{Actor, DeploymentVersion, Email, Issue, SecretName, Sha256, Timestamp};

use crate::Error;
use crate::actions::DevicePlatform;
use crate::android::{DeviceState, EnrolledUser};
use crate::apple::AppleDeviceState;

/// Runs a depot method's body as one unit, naming `operation` on any error it returns.
pub(crate) async fn op<T>(
    operation: &'static str,
    body: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    body.await.map_err(|error| error.during(operation))
}

pub fn decode_ts(value: &str) -> Result<Timestamp, Error> {
    Ok(Timestamp::parse(value)?)
}

pub fn opt_ts(value: Option<impl AsRef<str>>) -> Result<Option<Timestamp>, Error> {
    match value {
        Some(value) => Ok(Some(decode_ts(value.as_ref())?)),
        None => Ok(None),
    }
}

pub fn parse_version(value: i64) -> Result<DeploymentVersion, Error> {
    let value = u32::try_from(value)
        .map_err(|_| Error::data(format!("invalid deployment version {value}")))?;
    Ok(DeploymentVersion::new(value)?)
}

pub fn opt_version(value: Option<i64>) -> Result<Option<DeploymentVersion>, Error> {
    match value {
        Some(value) => Ok(Some(parse_version(value)?)),
        None => Ok(None),
    }
}

pub fn decode_actor(value: &str) -> Result<Actor, Error> {
    Ok(serde_json::from_str(value)?)
}

pub fn decode_email(value: &str) -> Result<Email, Error> {
    Ok(Email::parse(value)?)
}

pub fn decode_secret_name(value: &str) -> Result<SecretName, Error> {
    Ok(SecretName::parse(value)?)
}

pub fn decode_sha256(value: &str) -> Result<Sha256, Error> {
    Ok(Sha256::from_hex(value)?)
}

pub fn decode_size(value: i64) -> Result<u64, Error> {
    u64::try_from(value).map_err(|_| Error::data(format!("invalid file size {value}")))
}

pub const DEVICE_COLUMNS: &str = "tenant_id, id, platform, state, version, request_sequence, manifest_token, approval_id, mode, hardware_id, public_key_spki, serial_number, name, model, certificate_id, enrolled_user, enrolled_at, last_check_in_at, facts, platform_state";

pub const DEVICE_ACTION_COLUMNS: &str = "id, tenant_id, device_id, (SELECT d.platform FROM devices d WHERE d.tenant_id = device_actions.tenant_id AND d.id = device_actions.device_id) AS platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error, state, state_data, version";

pub fn bool_int(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

pub fn decode_mode(value: &str) -> Result<ManagementMode, Error> {
    match value {
        "work_profile" => Ok(ManagementMode::WorkProfile),
        "device_owner" => Ok(ManagementMode::DeviceOwner),
        other => Err(Error::data(format!("invalid management mode '{other}'"))),
    }
}

pub fn decode_policy_id(value: &str) -> Result<PolicyId, Error> {
    PolicyId::parse(value).map_err(Error::data)
}

pub fn decode_device_state(value: &str) -> Result<DeviceState, Error> {
    DeviceState::parse(value).ok_or_else(|| Error::data(format!("invalid device state '{value}'")))
}

pub fn wake_reason_str(reason: WakeReason) -> &'static str {
    match reason {
        WakeReason::DesiredStateChanged => "desired_state_changed",
        WakeReason::CommandQueued => "command_queued",
        WakeReason::CertificateRevoked => "certificate_revoked",
        WakeReason::Unenrolled => "unenrolled",
    }
}

pub fn decode_wake_reason(value: &str) -> Result<WakeReason, Error> {
    match value {
        "desired_state_changed" => Ok(WakeReason::DesiredStateChanged),
        "command_queued" => Ok(WakeReason::CommandQueued),
        "certificate_revoked" => Ok(WakeReason::CertificateRevoked),
        "unenrolled" => Ok(WakeReason::Unenrolled),
        other => Err(Error::data(format!("invalid wake reason '{other}'"))),
    }
}

pub fn decode_enrolled_user(raw: Option<&str>) -> Result<Option<EnrolledUser>, Error> {
    raw.map(|value| serde_json::from_str(value).map_err(Error::from))
        .transpose()
}

pub fn encode_enrolled_user(user: Option<&EnrolledUser>) -> Result<Option<String>, Error> {
    user.map(|user| serde_json::to_string(user).map_err(Error::from))
        .transpose()
}

pub fn decode_optional_mode<T: AsRef<str>>(
    value: Option<T>,
) -> Result<Option<ManagementMode>, Error> {
    match value {
        Some(value) => Ok(Some(decode_mode(value.as_ref())?)),
        None => Ok(None),
    }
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

pub const APPLE_DEVICE_COLUMNS: &str = DEVICE_COLUMNS;

pub const APPLE_USER_CHANNEL_COLUMNS: &str = "tenant_id, device_id, user_id, user_short_name, user_long_name, topic, push_token, push_magic, configured, updated_at, created_at";

pub const APPLE_CA_COLUMNS: &str = "tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at, not_after, retired_at, is_current";

pub const APPLE_CERTIFICATE_COLUMNS: &str = "id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem, issued_at, expires_at, revoked_at, udid, serial_number, enrolled_user";

pub const APPLE_COMMAND_COLUMNS: &str = "id, tenant_id, device_id, user_id, command_type, payload, state, state_data, version, device_action_id, created_at, delivered_at, acknowledged_at, result";

pub const APPLE_APNS_COLUMNS: &str = "id, tenant_id, apple_id, encrypted_key, csr_der, state, plist, certificate_pem, topic, fingerprint, not_before, not_after, created_by, imported_by, created_at, updated_at, completed_at";

pub fn decode_device_platform(value: &str) -> Result<DevicePlatform, Error> {
    DevicePlatform::parse(value)
        .ok_or_else(|| Error::data(format!("invalid device platform '{value}'")))
}

pub fn encode_warnings(warnings: &[Issue]) -> Result<String, Error> {
    Ok(serde_json::to_string(warnings)?)
}

pub fn decode_warnings(raw: Option<impl AsRef<str>>) -> Result<Vec<Issue>, Error> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    if raw.as_ref().is_empty() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_str(raw.as_ref())?)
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

pub fn decode_apple_device_state(value: &str) -> Result<AppleDeviceState, Error> {
    AppleDeviceState::parse(value)
        .ok_or_else(|| Error::data(format!("invalid Apple device state '{value}'")))
}

pub fn decode_u32(value: i64) -> Result<u32, Error> {
    u32::try_from(value).map_err(|_| Error::data(format!("invalid unsigned integer {value}")))
}

pub fn opt_u32(value: Option<i64>) -> Result<Option<u32>, Error> {
    match value {
        Some(value) => Ok(Some(decode_u32(value)?)),
        None => Ok(None),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AndroidPlatformState {
    #[serde(default)]
    pub created_at: Option<Timestamp>,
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
    pub created_at: Option<Timestamp>,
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
    pub unenrolled_at: Option<Timestamp>,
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
