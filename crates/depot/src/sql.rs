//! Shared SQL helpers and column definitions used by the SQL depot backends.

use std::error::Error as StdError;
use std::fmt::Write as _;

use android_dm_declarations::PolicyId;
use android_dm_policy::ManagementMode;
use android_dm_protocol::WakeReason;
use mttx_domain::{
    Actor, DeploymentStatus, DeploymentVersion, Email, Issue, SecretName, Sha256, Timestamp,
};

use crate::Error;
use crate::actions::DevicePlatform;
use crate::android::{CertificateKind, DeviceState};
use crate::apple::AppleDeviceState;

/// Wrap backend errors with the depot operation that failed.
pub trait DbResult<T> {
    fn db(self, operation: &'static str) -> Result<T, Error>;
}

impl<T, E> DbResult<T> for Result<T, E>
where
    E: StdError + Send + Sync + 'static,
{
    fn db(self, operation: &'static str) -> Result<T, Error> {
        self.map_err(|error| Error::backend(operation, error))
    }
}

pub fn data_error(operation: &'static str, message: String) -> Error {
    Error::backend(
        operation,
        std::io::Error::new(std::io::ErrorKind::InvalidData, message),
    )
}

pub fn encode_ts(timestamp: Timestamp) -> String {
    let mut out = String::with_capacity(40);
    let _ = write!(out, "{timestamp}");
    let body_len = if out.ends_with("+00:00") {
        out.len() - 6
    } else if out.ends_with('Z') {
        out.len() - 1
    } else {
        return out;
    };
    out.truncate(body_len);
    match out.find('.') {
        Some(dot) => {
            let fraction_len = body_len - dot - 1;
            if fraction_len > 9 {
                out.truncate(dot + 10);
            } else if fraction_len < 9 {
                const ZEROS: &str = "000000000";
                out.insert_str(body_len, &ZEROS[..9 - fraction_len]);
            }
        }
        None => out.insert_str(body_len, ".000000000"),
    }
    out.push('Z');
    out
}

pub fn decode_ts(value: &str, operation: &'static str) -> Result<Timestamp, Error> {
    Timestamp::parse(value).db(operation)
}

pub fn opt_ts(
    value: Option<impl AsRef<str>>,
    operation: &'static str,
) -> Result<Option<Timestamp>, Error> {
    match value {
        Some(value) => Ok(Some(decode_ts(value.as_ref(), operation)?)),
        None => Ok(None),
    }
}

pub fn parse_version(value: i64, operation: &'static str) -> Result<DeploymentVersion, Error> {
    let value = u32::try_from(value)
        .map_err(|_| data_error(operation, format!("invalid deployment version {value}")))?;
    DeploymentVersion::new(value).db(operation)
}

pub fn opt_version(
    value: Option<i64>,
    operation: &'static str,
) -> Result<Option<DeploymentVersion>, Error> {
    match value {
        Some(value) => Ok(Some(parse_version(value, operation)?)),
        None => Ok(None),
    }
}

pub fn decode_status(value: &str, operation: &'static str) -> Result<DeploymentStatus, Error> {
    match value {
        "pending" => Ok(DeploymentStatus::Pending),
        "approved" => Ok(DeploymentStatus::Approved),
        other => Err(data_error(
            operation,
            format!("invalid deployment status '{other}'"),
        )),
    }
}

pub fn decode_actor(value: &str, operation: &'static str) -> Result<Actor, Error> {
    serde_json::from_str(value).db(operation)
}

pub fn decode_email(value: &str, operation: &'static str) -> Result<Email, Error> {
    Email::parse(value).db(operation)
}

pub fn decode_secret_name(value: &str, operation: &'static str) -> Result<SecretName, Error> {
    SecretName::parse(value).db(operation)
}

pub fn decode_sha256(value: &str, operation: &'static str) -> Result<Sha256, Error> {
    Sha256::from_hex(value).db(operation)
}

pub fn decode_size(value: i64, operation: &'static str) -> Result<u64, Error> {
    u64::try_from(value).map_err(|_| data_error(operation, format!("invalid file size {value}")))
}

pub const DEVICE_COLUMNS: &str = "id, tenant_id, mode, state, facts, manifest_token, last_status_token, statuses, last_error, current_certificate_id, pending_certificate_id, device_public_key_spki, request_sequence, approved_by, enrolled_at, last_check_in_at, created_at";

pub const DEVICE_ACTION_COLUMNS: &str = "id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error";

pub const CERTIFICATE_COLUMNS: &str = "id, tenant_id, device_id, serial, issuer_id, kind, certificate_chain_pem, csr_public_key_sha256, issued_at, expires_at, activated_at, retired_at, revoked_at";

pub const SESSION_COLUMNS: &str = "id, tenant_id, mode, device_public_key_spki, pkce_challenge, state, token_sha256, email, code_sha256, approver, expires_at, approved_at, consumed_at, device_id, certificate_id, created_at";

pub fn bool_int(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

pub fn decode_mode(value: &str, operation: &'static str) -> Result<ManagementMode, Error> {
    match value {
        "work_profile" => Ok(ManagementMode::WorkProfile),
        "device_owner" => Ok(ManagementMode::DeviceOwner),
        other => Err(data_error(
            operation,
            format!("invalid management mode '{other}'"),
        )),
    }
}

pub fn decode_policy_id(value: &str, operation: &'static str) -> Result<PolicyId, Error> {
    PolicyId::parse(value).map_err(|error| data_error(operation, error))
}

pub fn decode_device_state(value: &str, operation: &'static str) -> Result<DeviceState, Error> {
    DeviceState::parse(value)
        .ok_or_else(|| data_error(operation, format!("invalid device state '{value}'")))
}

pub fn decode_certificate_kind(
    value: &str,
    operation: &'static str,
) -> Result<CertificateKind, Error> {
    CertificateKind::parse(value)
        .ok_or_else(|| data_error(operation, format!("invalid certificate kind '{value}'")))
}

pub fn wake_reason_str(reason: WakeReason) -> &'static str {
    match reason {
        WakeReason::DesiredStateChanged => "desired_state_changed",
        WakeReason::CommandQueued => "command_queued",
        WakeReason::CertificateRevoked => "certificate_revoked",
        WakeReason::Unenrolled => "unenrolled",
    }
}

pub fn decode_wake_reason(value: &str, operation: &'static str) -> Result<WakeReason, Error> {
    match value {
        "desired_state_changed" => Ok(WakeReason::DesiredStateChanged),
        "command_queued" => Ok(WakeReason::CommandQueued),
        "certificate_revoked" => Ok(WakeReason::CertificateRevoked),
        "unenrolled" => Ok(WakeReason::Unenrolled),
        other => Err(data_error(
            operation,
            format!("invalid wake reason '{other}'"),
        )),
    }
}

pub fn decode_optional_mode<T: AsRef<str>>(
    value: Option<T>,
    operation: &'static str,
) -> Result<Option<ManagementMode>, Error> {
    match value {
        Some(value) => Ok(Some(decode_mode(value.as_ref(), operation)?)),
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

pub const APPLE_DEVICE_COLUMNS: &str = "id, tenant_id, udid, enrollment_id, serial_number, device_name, model, model_identifier, product_name, os_version, build_version, state, certificate_id, topic, push_token, push_magic, unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at, unenrolled_at, created_at, supervised";

pub const APPLE_USER_CHANNEL_COLUMNS: &str = "tenant_id, device_id, user_id, enrollment_id, user_short_name, user_long_name, topic, push_token, push_magic, configured, updated_at, created_at";

pub const APPLE_ENROLLMENT_COLUMNS: &str =
    "id, tenant_id, token_sha256, expires_at, max_devices, created_at";

pub const APPLE_SCEP_COLUMNS: &str = "challenge_sha256, tenant_id, enrollment_id, expires_at, consumed_at, created_at, udid, serial_number";

pub const APPLE_CA_COLUMNS: &str = "tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at, not_after, retired_at, is_current";

pub const APPLE_CERTIFICATE_COLUMNS: &str = "id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem, issued_at, expires_at, revoked_at, enrollment_id, udid, serial_number";

pub const APPLE_COMMAND_COLUMNS: &str = "id, tenant_id, device_id, user_id, command_type, payload, state, created_at, delivered_at, acknowledged_at, result";

pub const APPLE_APNS_COLUMNS: &str = "id, tenant_id, apple_id, encrypted_key, csr_der, state, plist, certificate_pem, topic, fingerprint, not_before, not_after, created_by, imported_by, created_at, updated_at, completed_at";

pub const TENANT_SERVICE_LINK_COLUMNS: &str = "tenant_id, link_id, status, encrypted_private_key, next_private_key, billing_status, last_success_at, last_error_code, last_error_message, last_error_at, apns_expiry_notice, created_at";

pub const SERVICE_OUTBOX_COLUMNS: &str = "id, tenant_id, kind, payload, state, attempts, next_attempt_at, locked_until, expires_at, last_error, result, completed_at, created_at";

pub fn decode_device_platform(
    value: &str,
    operation: &'static str,
) -> Result<DevicePlatform, Error> {
    DevicePlatform::parse(value)
        .ok_or_else(|| data_error(operation, format!("invalid device platform '{value}'")))
}

pub fn encode_warnings(warnings: &[Issue], operation: &'static str) -> Result<String, Error> {
    serde_json::to_string(warnings).db(operation)
}

pub fn decode_warnings(
    raw: Option<impl AsRef<str>>,
    operation: &'static str,
) -> Result<Vec<Issue>, Error> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    if raw.as_ref().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(raw.as_ref()).db(operation)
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

pub fn decode_apple_device_state(
    value: &str,
    operation: &'static str,
) -> Result<AppleDeviceState, Error> {
    AppleDeviceState::parse(value)
        .ok_or_else(|| data_error(operation, format!("invalid Apple device state '{value}'")))
}

pub fn decode_u32(value: i64, operation: &'static str) -> Result<u32, Error> {
    u32::try_from(value)
        .map_err(|_| data_error(operation, format!("invalid unsigned integer {value}")))
}

pub fn opt_u32(value: Option<i64>, operation: &'static str) -> Result<Option<u32>, Error> {
    match value {
        Some(value) => Ok(Some(decode_u32(value, operation)?)),
        None => Ok(None),
    }
}
