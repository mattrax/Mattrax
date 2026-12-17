//! MySQL implementation of the Mattrax metadata depot.

use std::collections::{BTreeSet, HashSet};
use std::error::Error as StdError;
use std::ops::Deref;

use android_dm_declarations::{Declaration, DeclarationRef, Manifest, PolicyId};
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{
    CertificateId, Command, CommandId, CommandOutcome, DeviceId, EnrollmentSessionId, WakeReason,
};
use async_trait::async_trait;
use mttx_depot::android::{
    CertificateActivate, CertificateKind, CertificateLookup, CertificatePending, CleanupCounts,
    DeviceFilter, DevicePage, DeviceRecord, DeviceState, DeviceSyncOutcome, DeviceSyncUpdate,
    EnrollmentCompleteOutcome, EnrollmentCompletion, EnrollmentSessionRecord,
    EnrollmentTokenRecord, IssuedCertificateRecord, NewEnrollmentSession, NewEnrollmentToken,
    NewIssuedCertificate, PkiStateRecord, UnenrollCancelOutcome, UnenrollQueueOutcome, WakeRow,
};
use mttx_depot::{
    ApiTokenInfo, Caller, DeploymentApprove, DeploymentCreate, DeploymentPage, DeploymentPromote,
    Depot, Error, LoginVerify, NewDeployment, NewLogin, NewSession, NewTenant, NextSessionTokens,
    Page, RefreshProof, SecretPut, SessionRecord, SessionRefresh, TenantCreate, TenantDelete,
    TenantRestore,
};
use mttx_domain::{
    Actor, Deployment, DeploymentDetail, DeploymentStatus, DeploymentVersion, Email, Envelope,
    FileInfo, LoginId, NewOAuthClient, NewOAuthRequest, NewPasskey, OAuthClientRecord,
    OAuthClientSource, OAuthRequestRecord, OAuthRequestStatus, PasskeyRecord, SecretInfo,
    SecretName, SessionId, SessionKind, SessionPrincipal, Sha256, Tenant, TenantId, Timestamp,
    TokenId, TokenKind,
};
use sqlx::Row;
use sqlx::mysql::{MySql, MySqlPool, MySqlPoolOptions, MySqlRow, MySqlTypeInfo};

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_android.sql")),
    (3, include_str!("../migrations/0003_oauth.sql")),
    (4, include_str!("../migrations/0004_oauth_cutover.sql")),
];

/// MySQL marks `utf8mb4_bin` columns with the BINARY flag in its column
/// metadata, which makes sqlx's built-in `String` type reject them. This
/// wrapper decodes bytes as UTF-8 while accepting the server's metadata.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Text(String);

impl Text {
    fn as_str(&self) -> &str {
        &self.0
    }

    fn into_string(self) -> String {
        self.0
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl sqlx::Type<MySql> for Text {
    fn type_info() -> MySqlTypeInfo {
        <String as sqlx::Type<MySql>>::type_info()
    }

    fn compatible(_ty: &MySqlTypeInfo) -> bool {
        true
    }
}

impl<'r> sqlx::Decode<'r, MySql> for Text {
    fn decode(value: sqlx::mysql::MySqlValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let bytes = <Vec<u8> as sqlx::Decode<'r, MySql>>::decode(value)?;
        Ok(Text(String::from_utf8(bytes)?))
    }
}

type TenantRow = (Text, Text, Text, Option<i64>, Option<Text>);
type DeploymentRow = (
    i64,
    Text,
    Option<i64>,
    Option<Text>,
    Text,
    Text,
    Option<Text>,
    Option<Text>,
);

trait DbResult<T> {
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

fn data_error(operation: &'static str, message: String) -> Error {
    Error::backend(
        operation,
        std::io::Error::new(std::io::ErrorKind::InvalidData, message),
    )
}

/// Store timestamps as fixed-width UTC RFC 3339 so SQL string comparison and
/// ordering agree with chronological ordering.
fn encode_ts(timestamp: Timestamp) -> String {
    let raw = timestamp.to_string();
    let (body, suffix) = if let Some(body) = raw.strip_suffix('Z') {
        (body, "Z")
    } else if let Some(body) = raw.strip_suffix("+00:00") {
        (body, "Z")
    } else {
        return raw;
    };
    let (date_time, fraction) = match body.split_once('.') {
        Some((date_time, fraction)) => (date_time, fraction),
        None => (body, ""),
    };
    let mut fraction = fraction.to_owned();
    if fraction.len() < 9 {
        fraction.push_str(&"0".repeat(9 - fraction.len()));
    }
    fraction.truncate(9);
    format!("{date_time}.{fraction}{suffix}")
}

fn decode_ts(value: &str, operation: &'static str) -> Result<Timestamp, Error> {
    Timestamp::parse(value).db(operation)
}

fn opt_ts(value: Option<Text>, operation: &'static str) -> Result<Option<Timestamp>, Error> {
    match value {
        Some(value) => Ok(Some(decode_ts(&value, operation)?)),
        None => Ok(None),
    }
}

fn parse_version(value: i64, operation: &'static str) -> Result<DeploymentVersion, Error> {
    let value = u32::try_from(value)
        .map_err(|_| data_error(operation, format!("invalid deployment version {value}")))?;
    DeploymentVersion::new(value).db(operation)
}

fn opt_version(
    value: Option<i64>,
    operation: &'static str,
) -> Result<Option<DeploymentVersion>, Error> {
    match value {
        Some(value) => Ok(Some(parse_version(value, operation)?)),
        None => Ok(None),
    }
}

fn decode_status(value: &str, operation: &'static str) -> Result<DeploymentStatus, Error> {
    match value {
        "pending" => Ok(DeploymentStatus::Pending),
        "approved" => Ok(DeploymentStatus::Approved),
        other => Err(data_error(
            operation,
            format!("invalid deployment status '{other}'"),
        )),
    }
}

fn decode_actor(value: &str, operation: &'static str) -> Result<Actor, Error> {
    serde_json::from_str(value).db(operation)
}

fn decode_email(value: &str, operation: &'static str) -> Result<Email, Error> {
    Email::parse(value).db(operation)
}

fn decode_secret_name(value: &str, operation: &'static str) -> Result<SecretName, Error> {
    SecretName::parse(value).db(operation)
}

fn decode_sha256(value: &str, operation: &'static str) -> Result<Sha256, Error> {
    Sha256::from_hex(value).db(operation)
}

fn decode_size(value: i64, operation: &'static str) -> Result<u64, Error> {
    u64::try_from(value).map_err(|_| data_error(operation, format!("invalid file size {value}")))
}

const DEVICE_COLUMNS: &str = "id, tenant_id, mode, state, user_unenroll_allowed, facts, manifest_token, last_status_token, statuses, last_error, current_certificate_id, pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at, last_check_in_at, unenroll_command_id, unenroll_factory_reset, unenroll_requested_at, unenroll_delivered_at, unenroll_acknowledged_at, unenroll_completed_at, unenroll_cancelled_at, created_at";
const CERTIFICATE_COLUMNS: &str = "id, tenant_id, device_id, serial, issuer_id, kind, certificate_chain_pem, csr_public_key_sha256, issued_at, expires_at, activated_at, retired_at, revoked_at";
const SESSION_COLUMNS: &str = "id, tenant_id, mode, csr_public_key_sha256, pkce_challenge, state, token_sha256, email, code_sha256, approver, expires_at, approved_at, consumed_at, device_id, certificate_id, created_at";

fn bool_int(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

fn decode_mode(value: &str, operation: &'static str) -> Result<ManagementMode, Error> {
    match value {
        "work_profile" => Ok(ManagementMode::WorkProfile),
        "device_owner" => Ok(ManagementMode::DeviceOwner),
        other => Err(data_error(
            operation,
            format!("invalid management mode '{other}'"),
        )),
    }
}

fn decode_policy_id(value: &str, operation: &'static str) -> Result<PolicyId, Error> {
    PolicyId::parse(value).map_err(|error| data_error(operation, error))
}

fn decode_device_state(value: &str, operation: &'static str) -> Result<DeviceState, Error> {
    DeviceState::parse(value)
        .ok_or_else(|| data_error(operation, format!("invalid device state '{value}'")))
}

fn decode_certificate_kind(value: &str, operation: &'static str) -> Result<CertificateKind, Error> {
    CertificateKind::parse(value)
        .ok_or_else(|| data_error(operation, format!("invalid certificate kind '{value}'")))
}

fn wake_reason_str(reason: WakeReason) -> &'static str {
    match reason {
        WakeReason::DesiredStateChanged => "desired_state_changed",
        WakeReason::CommandQueued => "command_queued",
        WakeReason::CertificateRevoked => "certificate_revoked",
        WakeReason::UserUnenrollChanged => "user_unenroll_changed",
        WakeReason::Unenrolled => "unenrolled",
    }
}

fn decode_wake_reason(value: &str, operation: &'static str) -> Result<WakeReason, Error> {
    match value {
        "desired_state_changed" => Ok(WakeReason::DesiredStateChanged),
        "command_queued" => Ok(WakeReason::CommandQueued),
        "certificate_revoked" => Ok(WakeReason::CertificateRevoked),
        "user_unenroll_changed" => Ok(WakeReason::UserUnenrollChanged),
        "unenrolled" => Ok(WakeReason::Unenrolled),
        other => Err(data_error(
            operation,
            format!("invalid wake reason '{other}'"),
        )),
    }
}

fn decode_optional_mode(
    value: Option<Text>,
    operation: &'static str,
) -> Result<Option<ManagementMode>, Error> {
    match value {
        Some(value) => Ok(Some(decode_mode(&value, operation)?)),
        None => Ok(None),
    }
}

fn decode_optional_email(
    value: Option<Text>,
    operation: &'static str,
) -> Result<Option<Email>, Error> {
    match value {
        Some(value) => Ok(Some(decode_email(&value, operation)?)),
        None => Ok(None),
    }
}

fn device_from_mysql_row(row: &MySqlRow, operation: &'static str) -> Result<DeviceRecord, Error> {
    let id: Text = row.try_get("id").db(operation)?;
    let tenant_id: Text = row.try_get("tenant_id").db(operation)?;
    let mode: Text = row.try_get("mode").db(operation)?;
    let state: Text = row.try_get("state").db(operation)?;
    let user_unenroll_allowed: i64 = row.try_get("user_unenroll_allowed").db(operation)?;
    let facts: Text = row.try_get("facts").db(operation)?;
    let manifest_token: Option<Text> = row.try_get("manifest_token").db(operation)?;
    let last_status_token: Option<Text> = row.try_get("last_status_token").db(operation)?;
    let statuses: Text = row.try_get("statuses").db(operation)?;
    let last_error: Option<Text> = row.try_get("last_error").db(operation)?;
    let current_certificate_id: Option<Text> =
        row.try_get("current_certificate_id").db(operation)?;
    let pending_certificate_id: Option<Text> =
        row.try_get("pending_certificate_id").db(operation)?;
    let csr_public_key_sha256: Option<Text> = row.try_get("csr_public_key_sha256").db(operation)?;
    let approved_by: Option<Text> = row.try_get("approved_by").db(operation)?;
    let enrolled_at: Text = row.try_get("enrolled_at").db(operation)?;
    let last_check_in_at: Option<Text> = row.try_get("last_check_in_at").db(operation)?;
    let unenroll_command_id: Option<Text> = row.try_get("unenroll_command_id").db(operation)?;
    let unenroll_factory_reset: i64 = row.try_get("unenroll_factory_reset").db(operation)?;
    let unenroll_requested_at: Option<Text> = row.try_get("unenroll_requested_at").db(operation)?;
    let unenroll_delivered_at: Option<Text> = row.try_get("unenroll_delivered_at").db(operation)?;
    let unenroll_acknowledged_at: Option<Text> =
        row.try_get("unenroll_acknowledged_at").db(operation)?;
    let unenroll_completed_at: Option<Text> = row.try_get("unenroll_completed_at").db(operation)?;
    let unenroll_cancelled_at: Option<Text> = row.try_get("unenroll_cancelled_at").db(operation)?;
    let created_at: Text = row.try_get("created_at").db(operation)?;
    Ok(DeviceRecord {
        id: DeviceId::new(id.into_string()),
        tenant_id: TenantId::parse(&tenant_id).db(operation)?,
        mode: decode_mode(&mode, operation)?,
        state: decode_device_state(&state, operation)?,
        user_unenroll_allowed: user_unenroll_allowed != 0,
        facts: serde_json::from_str(&facts).db(operation)?,
        manifest_token: manifest_token
            .map(|value| decode_sha256(&value, operation))
            .transpose()?,
        last_status_token: last_status_token
            .map(|value| decode_sha256(&value, operation))
            .transpose()?,
        statuses: serde_json::from_str(&statuses).db(operation)?,
        last_error: last_error.map(Text::into_string),
        current_certificate_id: current_certificate_id
            .map(|id| CertificateId::new(id.into_string())),
        pending_certificate_id: pending_certificate_id
            .map(|id| CertificateId::new(id.into_string())),
        csr_public_key_sha256: csr_public_key_sha256.map(Text::into_string),
        approved_by: decode_optional_email(approved_by, operation)?,
        enrolled_at: decode_ts(&enrolled_at, operation)?,
        last_check_in_at: opt_ts(last_check_in_at, operation)?,
        unenroll_command_id: unenroll_command_id.map(|id| CommandId::new(id.into_string())),
        unenroll_factory_reset: unenroll_factory_reset != 0,
        unenroll_requested_at: opt_ts(unenroll_requested_at, operation)?,
        unenroll_delivered_at: opt_ts(unenroll_delivered_at, operation)?,
        unenroll_acknowledged_at: opt_ts(unenroll_acknowledged_at, operation)?,
        unenroll_completed_at: opt_ts(unenroll_completed_at, operation)?,
        unenroll_cancelled_at: opt_ts(unenroll_cancelled_at, operation)?,
        created_at: decode_ts(&created_at, operation)?,
    })
}

fn certificate_from_mysql_row(
    row: &MySqlRow,
    operation: &'static str,
) -> Result<IssuedCertificateRecord, Error> {
    let id: Text = row.try_get("id").db(operation)?;
    let tenant_id: Text = row.try_get("tenant_id").db(operation)?;
    let device_id: Option<Text> = row.try_get("device_id").db(operation)?;
    let serial: Text = row.try_get("serial").db(operation)?;
    let issuer_id: Text = row.try_get("issuer_id").db(operation)?;
    let kind: Text = row.try_get("kind").db(operation)?;
    let certificate_chain_pem: Text = row.try_get("certificate_chain_pem").db(operation)?;
    let csr_public_key_sha256: Option<Text> = row.try_get("csr_public_key_sha256").db(operation)?;
    let issued_at: Text = row.try_get("issued_at").db(operation)?;
    let expires_at: Text = row.try_get("expires_at").db(operation)?;
    let activated_at: Option<Text> = row.try_get("activated_at").db(operation)?;
    let retired_at: Option<Text> = row.try_get("retired_at").db(operation)?;
    let revoked_at: Option<Text> = row.try_get("revoked_at").db(operation)?;
    Ok(IssuedCertificateRecord {
        id: CertificateId::new(id.into_string()),
        tenant_id: TenantId::parse(&tenant_id).db(operation)?,
        device_id: device_id.map(|id| DeviceId::new(id.into_string())),
        serial: serial.into_string(),
        issuer_id: issuer_id.into_string(),
        kind: decode_certificate_kind(&kind, operation)?,
        certificate_chain_pem: certificate_chain_pem.into_string(),
        csr_public_key_sha256: csr_public_key_sha256.map(Text::into_string),
        issued_at: decode_ts(&issued_at, operation)?,
        expires_at: decode_ts(&expires_at, operation)?,
        activated_at: opt_ts(activated_at, operation)?,
        retired_at: opt_ts(retired_at, operation)?,
        revoked_at: opt_ts(revoked_at, operation)?,
    })
}

fn session_from_mysql_row(
    row: &MySqlRow,
    operation: &'static str,
) -> Result<EnrollmentSessionRecord, Error> {
    let id: Text = row.try_get("id").db(operation)?;
    let tenant_id: Text = row.try_get("tenant_id").db(operation)?;
    let mode: Text = row.try_get("mode").db(operation)?;
    let csr_public_key_sha256: Text = row.try_get("csr_public_key_sha256").db(operation)?;
    let pkce_challenge: Text = row.try_get("pkce_challenge").db(operation)?;
    let state: Text = row.try_get("state").db(operation)?;
    let token_sha256: Option<Vec<u8>> = row.try_get("token_sha256").db(operation)?;
    let email: Option<Text> = row.try_get("email").db(operation)?;
    let code_sha256: Option<Vec<u8>> = row.try_get("code_sha256").db(operation)?;
    let approver: Option<Text> = row.try_get("approver").db(operation)?;
    let expires_at: Text = row.try_get("expires_at").db(operation)?;
    let approved_at: Option<Text> = row.try_get("approved_at").db(operation)?;
    let consumed_at: Option<Text> = row.try_get("consumed_at").db(operation)?;
    let device_id: Option<Text> = row.try_get("device_id").db(operation)?;
    let certificate_id: Option<Text> = row.try_get("certificate_id").db(operation)?;
    let created_at: Text = row.try_get("created_at").db(operation)?;
    Ok(EnrollmentSessionRecord {
        id: EnrollmentSessionId::new(id.into_string()),
        tenant_id: TenantId::parse(&tenant_id).db(operation)?,
        mode: decode_mode(&mode, operation)?,
        csr_public_key_sha256: csr_public_key_sha256.into_string(),
        pkce_challenge: pkce_challenge.into_string(),
        state: state.into_string(),
        token_sha256,
        email: decode_optional_email(email, operation)?,
        code_sha256,
        approver: decode_optional_email(approver, operation)?,
        expires_at: decode_ts(&expires_at, operation)?,
        approved_at: opt_ts(approved_at, operation)?,
        consumed_at: opt_ts(consumed_at, operation)?,
        device_id: device_id.map(|id| DeviceId::new(id.into_string())),
        certificate_id: certificate_id.map(|id| CertificateId::new(id.into_string())),
        created_at: decode_ts(&created_at, operation)?,
    })
}

async fn load_device_mysql<'e, E>(
    executor: E,
    tenant: &TenantId,
    id: &DeviceId,
    operation: &'static str,
) -> Result<Option<DeviceRecord>, Error>
where
    E: sqlx::Executor<'e, Database = MySql>,
{
    let sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ? AND id = ?");
    let row = sqlx::query(&sql)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| device_from_mysql_row(row, operation))
        .transpose()
}

async fn load_certificate_mysql<'e, E>(
    executor: E,
    tenant: &TenantId,
    id: &CertificateId,
    operation: &'static str,
) -> Result<Option<IssuedCertificateRecord>, Error>
where
    E: sqlx::Executor<'e, Database = MySql>,
{
    let sql = format!(
        "SELECT {CERTIFICATE_COLUMNS} FROM issued_certificates WHERE tenant_id = ? AND id = ?"
    );
    let row = sqlx::query(&sql)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| certificate_from_mysql_row(row, operation))
        .transpose()
}

async fn load_session_mysql<'e, E>(
    executor: E,
    id: &EnrollmentSessionId,
    operation: &'static str,
) -> Result<Option<EnrollmentSessionRecord>, Error>
where
    E: sqlx::Executor<'e, Database = MySql>,
{
    let sql = format!("SELECT {SESSION_COLUMNS} FROM enrollment_sessions WHERE id = ?");
    let row = sqlx::query(&sql)
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| session_from_mysql_row(row, operation))
        .transpose()
}

async fn load_token_mysql<'e, E>(
    executor: E,
    token_sha256: &[u8; 32],
    operation: &'static str,
) -> Result<Option<EnrollmentTokenRecord>, Error>
where
    E: sqlx::Executor<'e, Database = MySql>,
{
    let row: Option<(Vec<u8>, Text, Option<Text>, Text, Option<Text>, Text)> = sqlx::query_as(
        "SELECT token_sha256, tenant_id, mode, expires_at, consumed_at, created_at
             FROM enrollment_tokens WHERE token_sha256 = ?",
    )
    .bind(token_sha256.to_vec())
    .fetch_optional(executor)
    .await
    .db(operation)?;
    match row {
        None => Ok(None),
        Some((token_sha256, tenant_id, mode, expires_at, consumed_at, created_at)) => {
            Ok(Some(EnrollmentTokenRecord {
                token_sha256,
                tenant_id: TenantId::parse(&tenant_id).db(operation)?,
                mode: decode_optional_mode(mode, operation)?,
                expires_at: decode_ts(&expires_at, operation)?,
                consumed_at: opt_ts(consumed_at, operation)?,
                created_at: decode_ts(&created_at, operation)?,
            }))
        }
    }
}

async fn insert_device_mysql<'e, E>(
    executor: E,
    device: &DeviceRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: sqlx::Executor<'e, Database = MySql>,
{
    let facts = serde_json::to_string(&device.facts).db(operation)?;
    let statuses = serde_json::to_string(&device.statuses).db(operation)?;
    sqlx::query(
        "INSERT INTO devices
            (id, tenant_id, mode, state, user_unenroll_allowed, facts, manifest_token,
             last_status_token, statuses, last_error, current_certificate_id,
             pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at,
             last_check_in_at, unenroll_command_id, unenroll_factory_reset,
             unenroll_requested_at, unenroll_delivered_at, unenroll_acknowledged_at,
             unenroll_completed_at, unenroll_cancelled_at, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(device.id.as_str())
    .bind(device.tenant_id.as_str())
    .bind(device.mode.as_str())
    .bind(device.state.as_str())
    .bind(bool_int(device.user_unenroll_allowed))
    .bind(facts.as_str())
    .bind(device.manifest_token.as_ref().map(|token| token.as_hex()))
    .bind(
        device
            .last_status_token
            .as_ref()
            .map(|token| token.as_hex()),
    )
    .bind(statuses.as_str())
    .bind(device.last_error.as_deref())
    .bind(device.current_certificate_id.as_ref().map(|id| id.as_str()))
    .bind(device.pending_certificate_id.as_ref().map(|id| id.as_str()))
    .bind(device.csr_public_key_sha256.as_deref())
    .bind(device.approved_by.as_ref().map(|email| email.as_str()))
    .bind(encode_ts(device.enrolled_at))
    .bind(device.last_check_in_at.map(encode_ts))
    .bind(device.unenroll_command_id.as_ref().map(|id| id.as_str()))
    .bind(bool_int(device.unenroll_factory_reset))
    .bind(device.unenroll_requested_at.map(encode_ts))
    .bind(device.unenroll_delivered_at.map(encode_ts))
    .bind(device.unenroll_acknowledged_at.map(encode_ts))
    .bind(device.unenroll_completed_at.map(encode_ts))
    .bind(device.unenroll_cancelled_at.map(encode_ts))
    .bind(encode_ts(device.created_at))
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

async fn write_device_mutable_mysql<'e, E>(
    executor: E,
    device: &DeviceRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: sqlx::Executor<'e, Database = MySql>,
{
    let facts = serde_json::to_string(&device.facts).db(operation)?;
    let statuses = serde_json::to_string(&device.statuses).db(operation)?;
    sqlx::query(
        "UPDATE devices SET
            state = ?, user_unenroll_allowed = ?, facts = ?, manifest_token = ?,
            last_status_token = ?, statuses = ?, last_error = ?,
            current_certificate_id = ?, pending_certificate_id = ?, last_check_in_at = ?,
            unenroll_command_id = ?, unenroll_factory_reset = ?, unenroll_requested_at = ?,
            unenroll_delivered_at = ?, unenroll_acknowledged_at = ?,
            unenroll_completed_at = ?, unenroll_cancelled_at = ?
         WHERE tenant_id = ? AND id = ?",
    )
    .bind(device.state.as_str())
    .bind(bool_int(device.user_unenroll_allowed))
    .bind(facts.as_str())
    .bind(device.manifest_token.as_ref().map(|token| token.as_hex()))
    .bind(
        device
            .last_status_token
            .as_ref()
            .map(|token| token.as_hex()),
    )
    .bind(statuses.as_str())
    .bind(device.last_error.as_deref())
    .bind(device.current_certificate_id.as_ref().map(|id| id.as_str()))
    .bind(device.pending_certificate_id.as_ref().map(|id| id.as_str()))
    .bind(device.last_check_in_at.map(encode_ts))
    .bind(device.unenroll_command_id.as_ref().map(|id| id.as_str()))
    .bind(bool_int(device.unenroll_factory_reset))
    .bind(device.unenroll_requested_at.map(encode_ts))
    .bind(device.unenroll_delivered_at.map(encode_ts))
    .bind(device.unenroll_acknowledged_at.map(encode_ts))
    .bind(device.unenroll_completed_at.map(encode_ts))
    .bind(device.unenroll_cancelled_at.map(encode_ts))
    .bind(device.tenant_id.as_str())
    .bind(device.id.as_str())
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

async fn insert_certificate_mysql<'e, E>(
    executor: E,
    certificate: &IssuedCertificateRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: sqlx::Executor<'e, Database = MySql>,
{
    sqlx::query(
        "INSERT INTO issued_certificates
            (id, tenant_id, device_id, serial, issuer_id, kind, certificate_chain_pem,
             csr_public_key_sha256, issued_at, expires_at, activated_at, retired_at, revoked_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(certificate.id.as_str())
    .bind(certificate.tenant_id.as_str())
    .bind(certificate.device_id.as_ref().map(|id| id.as_str()))
    .bind(certificate.serial.as_str())
    .bind(certificate.issuer_id.as_str())
    .bind(certificate.kind.as_str())
    .bind(certificate.certificate_chain_pem.as_str())
    .bind(certificate.csr_public_key_sha256.as_deref())
    .bind(encode_ts(certificate.issued_at))
    .bind(encode_ts(certificate.expires_at))
    .bind(certificate.activated_at.map(encode_ts))
    .bind(certificate.retired_at.map(encode_ts))
    .bind(certificate.revoked_at.map(encode_ts))
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

async fn insert_wake_row_mysql<'e, E>(
    executor: E,
    tenant: &TenantId,
    device: &DeviceId,
    reason: WakeReason,
    now: Timestamp,
    operation: &'static str,
) -> Result<(), Error>
where
    E: sqlx::Executor<'e, Database = MySql>,
{
    sqlx::query(
        "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(tenant.as_str())
    .bind(device.as_str())
    .bind(wake_reason_str(reason))
    .bind(encode_ts(now))
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

fn tenant_from_row(row: TenantRow, operation: &'static str) -> Result<Tenant, Error> {
    let (id, name, created_at, active_version, deleted_at) = row;
    let id = TenantId::parse(&id).db(operation)?;
    let created_at = decode_ts(&created_at, operation)?;
    let active_deployment = opt_version(active_version, operation)?;
    let deleted_at = opt_ts(deleted_at, operation)?;
    let restore_by = deleted_at.map(|deleted_at| deleted_at.add_days(30));
    Ok(Tenant {
        id,
        name: name.into_string(),
        created_at,
        active_deployment,
        deleted_at,
        restore_by,
    })
}

fn deployment_from_row(
    row: DeploymentRow,
    active_version: Option<DeploymentVersion>,
    operation: &'static str,
) -> Result<Deployment, Error> {
    let (version, status, base, message, created_at, created_by, approved_at, approved_by) = row;
    let version = parse_version(version, operation)?;
    let status = decode_status(&status, operation)?;
    let base = opt_version(base, operation)?;
    let created_at = decode_ts(&created_at, operation)?;
    let created_by = decode_actor(&created_by, operation)?;
    let approved_at = opt_ts(approved_at, operation)?;
    let approved_by = match approved_by {
        Some(approved_by) => Some(decode_actor(&approved_by, operation)?),
        None => None,
    };
    Ok(Deployment {
        version,
        status,
        active: active_version == Some(version),
        base,
        message: message.map(Text::into_string),
        created_at,
        created_by,
        approved_at,
        approved_by,
    })
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

fn placeholders(count: usize) -> String {
    vec!["?"; count].join(", ")
}

/// A depot backed by a MySQL database.
#[derive(Clone, Debug)]
pub struct MysqlDepot {
    pool: MySqlPool,
}

impl MysqlDepot {
    /// Connects to the MySQL database named by a URL, applying migrations.
    ///
    /// The URL uses the standard form mysql://user:password@host:port/database.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        const OP: &str = "connect to MySQL depot";
        let pool = MySqlPoolOptions::new()
            .max_connections(10)
            .connect(url)
            .await
            .db(OP)?;
        let depot = Self { pool };
        depot.migrate().await?;
        Ok(depot)
    }

    async fn migrate(&self) -> Result<(), Error> {
        const OP: &str = "migrate MySQL depot";
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version BIGINT PRIMARY KEY,
                applied_at VARCHAR(40) NOT NULL
            ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
        )
        .execute(&self.pool)
        .await
        .db(OP)?;

        let applied: Vec<i64> = sqlx::query_scalar("SELECT version FROM schema_migrations")
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        let applied: HashSet<i64> = applied.into_iter().collect();

        for (version, sql) in MIGRATIONS {
            if applied.contains(version) {
                continue;
            }
            let mut tx = self.pool.begin().await.db(OP)?;
            sqlx::raw_sql(sql).execute(&mut *tx).await.db(OP)?;
            sqlx::query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")
                .bind(*version)
                .bind(encode_ts(Timestamp::now()))
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
        }
        Ok(())
    }
}

#[async_trait]
impl Depot for MysqlDepot {
    fn kind(&self) -> &'static str {
        "mysql"
    }

    async fn health(&self) -> Result<(), Error> {
        const OP: &str = "check MySQL depot";
        sqlx::query_scalar::<_, i64>("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .db(OP)?;
        Ok(())
    }

    async fn tenant_create(&self, tenant: NewTenant, owner: &Email) -> Result<TenantCreate, Error> {
        const OP: &str = "create tenant";
        let NewTenant {
            id,
            name,
            created_at,
        } = tenant;
        let mut tx = self.pool.begin().await.db(OP)?;

        let active_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
             FROM tenants t
             JOIN tenant_accounts ta ON ta.tenant_id = t.id
             WHERE ta.email = ? AND t.deleted_at IS NULL",
        )
        .bind(owner.as_str())
        .fetch_one(&mut *tx)
        .await
        .db(OP)?;
        if active_count >= 5 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantCreate::EmailLimitReached { max: 5 });
        }

        sqlx::query(
            "INSERT INTO tenants
                (id, name, latest_version, active_version, created_at, deleted_at, purge_started_at)
             VALUES (?, ?, 0, NULL, ?, NULL, NULL)",
        )
        .bind(id.as_str())
        .bind(&name)
        .bind(encode_ts(created_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;

        sqlx::query("INSERT INTO tenant_accounts (tenant_id, email) VALUES (?, ?)")
            .bind(id.as_str())
            .bind(owner.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;

        tx.commit().await.db(OP)?;
        Ok(TenantCreate::Created {
            tenant: Tenant {
                id,
                name,
                created_at,
                active_deployment: None,
                deleted_at: None,
                restore_by: None,
            },
        })
    }

    async fn tenant_list_for(
        &self,
        email: &Email,
        include_deleted: bool,
    ) -> Result<Vec<Tenant>, Error> {
        const OP: &str = "list tenants";
        let sql = if include_deleted {
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at
             FROM tenants t
             JOIN tenant_accounts ta ON ta.tenant_id = t.id
             WHERE ta.email = ?
             ORDER BY t.created_at, t.id"
        } else {
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at
             FROM tenants t
             JOIN tenant_accounts ta ON ta.tenant_id = t.id
             WHERE ta.email = ? AND t.deleted_at IS NULL
             ORDER BY t.created_at, t.id"
        };
        let rows: Vec<TenantRow> = sqlx::query_as(sql)
            .bind(email.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.into_iter()
            .map(|row| tenant_from_row(row, OP))
            .collect()
    }

    async fn tenant_get_for(&self, email: &Email, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let row: Option<TenantRow> = sqlx::query_as(
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at
             FROM tenants t
             JOIN tenant_accounts ta ON ta.tenant_id = t.id
             WHERE ta.email = ? AND t.id = ? AND t.deleted_at IS NULL",
        )
        .bind(email.as_str())
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    async fn tenant_list_active(&self) -> Result<Vec<Tenant>, Error> {
        const OP: &str = "list active tenants";
        let rows: Vec<TenantRow> = sqlx::query_as(
            "SELECT id, name, created_at, active_version, deleted_at
             FROM tenants WHERE deleted_at IS NULL
             ORDER BY created_at, id",
        )
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(|row| tenant_from_row(row, OP))
            .collect()
    }

    async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let row: Option<TenantRow> = sqlx::query_as(
            "SELECT id, name, created_at, active_version, deleted_at
             FROM tenants WHERE id = ? AND deleted_at IS NULL",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    async fn tenant_delete(&self, id: &TenantId, email: &Email) -> Result<TenantDelete, Error> {
        const OP: &str = "delete tenant";
        let now = Timestamp::now();
        let mut tx = self.pool.begin().await.db(OP)?;
        let result = sqlx::query(
            "UPDATE tenants SET deleted_at = ?
             WHERE id = ? AND deleted_at IS NULL
               AND EXISTS (
                   SELECT 1 FROM tenant_accounts
                   WHERE tenant_id = ? AND email = ?
               )",
        )
        .bind(encode_ts(now))
        .bind(id.as_str())
        .bind(id.as_str())
        .bind(email.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantDelete::NotFound);
        }
        let row: TenantRow = sqlx::query_as(
            "SELECT id, name, created_at, active_version, deleted_at
             FROM tenants WHERE id = ?",
        )
        .bind(id.as_str())
        .fetch_one(&mut *tx)
        .await
        .db(OP)?;
        let tenant = tenant_from_row(row, OP)?;
        tx.commit().await.db(OP)?;
        Ok(TenantDelete::Deleted(tenant))
    }

    async fn tenant_restore(&self, id: &TenantId, email: &Email) -> Result<TenantRestore, Error> {
        const OP: &str = "restore tenant";
        let now = Timestamp::now();
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(Text, Text, Text, Option<i64>, Option<Text>, Option<Text>)> =
            sqlx::query_as(
                "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at, t.purge_started_at
                 FROM tenants t
                 WHERE t.id = ?
                   AND EXISTS (
                       SELECT 1 FROM tenant_accounts ta
                       WHERE ta.tenant_id = t.id AND ta.email = ?
                   )",
            )
            .bind(id.as_str())
            .bind(email.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        let Some((row_id, name, created_at, active_version, deleted_at, purge_started_at)) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::NotFound);
        };

        let Some(deleted_at_raw) = deleted_at else {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::NotDeleted);
        };
        if purge_started_at.is_some() {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::Expired);
        }
        let deleted_at = decode_ts(&deleted_at_raw, OP)?;
        if now > deleted_at.add_days(30) {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::Expired);
        }

        let result = sqlx::query(
            "UPDATE tenants SET deleted_at = NULL
             WHERE id = ? AND deleted_at IS NOT NULL AND purge_started_at IS NULL",
        )
        .bind(row_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::Expired);
        }
        tx.commit().await.db(OP)?;

        let tenant = Tenant {
            id: TenantId::parse(&row_id).db(OP)?,
            name: name.into_string(),
            created_at: decode_ts(&created_at, OP)?,
            active_deployment: opt_version(active_version, OP)?,
            deleted_at: None,
            restore_by: None,
        };
        Ok(TenantRestore::Restored(tenant))
    }

    async fn tenant_claim_purge(&self, now: Timestamp, limit: u32) -> Result<Vec<TenantId>, Error> {
        const OP: &str = "claim tenant purge";
        let due_before = encode_ts(now.add_days(-30));
        let stale_before = encode_ts(now.add_seconds(-3600));
        let now_text = encode_ts(now);
        let mut tx = self.pool.begin().await.db(OP)?;
        let rows: Vec<(Text,)> = sqlx::query_as(
            "SELECT id FROM tenants
             WHERE deleted_at IS NOT NULL
               AND deleted_at <= ?
               AND (purge_started_at IS NULL OR purge_started_at < ?)
             ORDER BY deleted_at, id
             LIMIT ?",
        )
        .bind(&due_before)
        .bind(&stale_before)
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .db(OP)?;

        let mut claimed = Vec::new();
        for (id,) in rows {
            let result = sqlx::query(
                "UPDATE tenants SET purge_started_at = ?
                 WHERE id = ?
                   AND deleted_at IS NOT NULL
                   AND deleted_at <= ?
                   AND (purge_started_at IS NULL OR purge_started_at < ?)",
            )
            .bind(&now_text)
            .bind(id.as_str())
            .bind(&due_before)
            .bind(&stale_before)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if result.rows_affected() > 0 {
                claimed.push(TenantId::parse(&id).db(OP)?);
            }
        }
        tx.commit().await.db(OP)?;
        Ok(claimed)
    }

    async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool, Error> {
        const OP: &str = "finish tenant purge";
        let mut tx = self.pool.begin().await.db(OP)?;
        for table in [
            "deployment_accounts",
            "deployment_secrets",
            "deployment_files",
            "deployment_android",
            "device_commands",
            "wake_rows",
            "issued_certificates",
            "devices",
            "enrollment_sessions",
            "enrollment_tokens",
            "tenant_domains",
            "android_manifests",
            "android_declarations",
            "android_policies",
            "deployments",
            "secrets",
            "files",
            "tenant_accounts",
        ] {
            let sql = format!("DELETE FROM {table} WHERE tenant_id = ?");
            sqlx::query(&sql)
                .bind(id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
        }
        let result = sqlx::query("DELETE FROM tenants WHERE id = ?")
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        tx.commit().await.db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn login_create(&self, login: NewLogin) -> Result<LoginId, Error> {
        const OP: &str = "create login";
        let NewLogin {
            id,
            email,
            code_hmac,
            created_at,
            expires_at,
        } = login;
        sqlx::query(
            "INSERT INTO logins
                (id, email, code_hmac, attempts, created_at, expires_at, used_at)
             VALUES (?, ?, ?, 0, ?, ?, NULL)",
        )
        .bind(id.as_str())
        .bind(email.as_str())
        .bind(code_hmac.to_vec())
        .bind(encode_ts(created_at))
        .bind(encode_ts(expires_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(id)
    }

    async fn login_verify(&self, id: &LoginId, code_hmac: &[u8; 32]) -> Result<LoginVerify, Error> {
        const OP: &str = "verify login";
        let now = Timestamp::now();
        let now_text = encode_ts(now);
        let mut tx = self.pool.begin().await.db(OP)?;
        let result = sqlx::query(
            "UPDATE logins SET used_at = ?
             WHERE id = ? AND used_at IS NULL
               AND expires_at > ? AND attempts < 5 AND code_hmac = ?",
        )
        .bind(&now_text)
        .bind(id.as_str())
        .bind(&now_text)
        .bind(code_hmac.to_vec())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 1 {
            let email: Text = sqlx::query_scalar("SELECT email FROM logins WHERE id = ?")
                .bind(id.as_str())
                .fetch_one(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(LoginVerify::Verified {
                email: decode_email(&email, OP)?,
            });
        }

        let row: Option<(i64, Text, Option<Text>)> =
            sqlx::query_as("SELECT attempts, expires_at, used_at FROM logins WHERE id = ?")
                .bind(id.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let Some((attempts, expires_at, used_at)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        };
        if used_at.is_some() || decode_ts(&expires_at, OP)? <= now || attempts >= 5 {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        }

        let result = sqlx::query(
            "UPDATE logins SET attempts = attempts + 1
             WHERE id = ? AND used_at IS NULL AND expires_at > ? AND attempts < 5",
        )
        .bind(id.as_str())
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        }
        let new_attempts: i64 = sqlx::query_scalar("SELECT attempts FROM logins WHERE id = ?")
            .bind(id.as_str())
            .fetch_one(&mut *tx)
            .await
            .db(OP)?;
        tx.commit().await.db(OP)?;
        let attempts_left = 5i64.saturating_sub(new_attempts).clamp(0, 255) as u8;
        Ok(LoginVerify::WrongCode { attempts_left })
    }

    async fn session_create(&self, session: NewSession) -> Result<(), Error> {
        const OP: &str = "create session";
        let NewSession {
            email,
            session_id,
            kind,
            principal,
            client_id,
            client_source,
            client_snapshot,
            scopes,
            idp,
            refresh_id,
            refresh_secret_sha256,
            access_id,
            access_secret_sha256,
            created_at,
            session_expires_at,
            access_expires_at,
        } = session;
        let mut tx = self.pool.begin().await.db(OP)?;
        sqlx::query(
            "INSERT INTO sessions
                (id, email, created_at, expires_at, revoked_at, kind, principal, client_id,
                 client_source, client_snapshot, scopes, idp)
             VALUES (?, ?, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(session_id.as_str())
        .bind(email.as_str())
        .bind(encode_ts(created_at))
        .bind(encode_ts(session_expires_at))
        .bind(kind.as_str())
        .bind(principal.as_str())
        .bind(&client_id)
        .bind(client_source.as_str())
        .bind(&client_snapshot)
        .bind(&scopes)
        .bind(&idp)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if let (Some(refresh_id), Some(refresh_secret_sha256)) = (refresh_id, refresh_secret_sha256)
        {
            sqlx::query(
                "INSERT INTO refresh_tokens
                    (id, session_id, secret_sha256, created_at, expires_at, used_at)
                 VALUES (?, ?, ?, ?, ?, NULL)",
            )
            .bind(refresh_id.as_str())
            .bind(session_id.as_str())
            .bind(refresh_secret_sha256.to_vec())
            .bind(encode_ts(created_at))
            .bind(encode_ts(session_expires_at))
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        if let (Some(access_id), Some(access_secret_sha256), Some(access_expires_at)) =
            (access_id, access_secret_sha256, access_expires_at)
        {
            sqlx::query(
                "INSERT INTO api_tokens
                    (id, email, session_id, secret_sha256, created_at, expires_at, last_used_at)
                 VALUES (?, ?, ?, ?, ?, ?, NULL)",
            )
            .bind(access_id.as_str())
            .bind(email.as_str())
            .bind(session_id.as_str())
            .bind(access_secret_sha256.to_vec())
            .bind(encode_ts(created_at))
            .bind(encode_ts(access_expires_at))
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        tx.commit().await.db(OP)?;
        Ok(())
    }

    async fn session_refresh(
        &self,
        proof: RefreshProof,
        next: NextSessionTokens,
    ) -> Result<SessionRefresh, Error> {
        const OP: &str = "refresh session";
        let RefreshProof {
            refresh_id,
            secret_sha256,
            now,
        } = proof;
        let NextSessionTokens {
            next_refresh_id,
            next_refresh_secret_sha256,
            next_refresh_expires_at,
            next_access_id,
            next_access_secret_sha256,
            next_access_expires_at,
            now: next_now,
        } = next;
        let now_text = encode_ts(now);
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(Text, Vec<u8>, Text, Option<Text>, Text, Text, Option<Text>)> =
            sqlx::query_as(
                "SELECT rt.session_id, rt.secret_sha256, rt.expires_at, rt.used_at,
                    s.email, s.expires_at, s.revoked_at
             FROM refresh_tokens rt
             JOIN sessions s ON s.id = rt.session_id
             WHERE rt.id = ?",
            )
            .bind(refresh_id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        let Some((
            session_id,
            stored_secret,
            refresh_expires_at,
            used_at,
            email,
            session_expires_at,
            session_revoked_at,
        )) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(SessionRefresh::Invalid);
        };
        if !constant_time_eq(&stored_secret, &secret_sha256)
            || decode_ts(&refresh_expires_at, OP)? <= now
            || session_revoked_at.is_some()
            || decode_ts(&session_expires_at, OP)? <= now
        {
            tx.rollback().await.db(OP)?;
            return Ok(SessionRefresh::Invalid);
        }
        if used_at.is_some() {
            sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(&now_text)
                .bind(session_id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }

        let result = sqlx::query(
            "UPDATE refresh_tokens SET used_at = ?
             WHERE id = ? AND used_at IS NULL AND secret_sha256 = ?",
        )
        .bind(&now_text)
        .bind(refresh_id.as_str())
        .bind(secret_sha256.to_vec())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(&now_text)
                .bind(session_id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }

        sqlx::query(
            "INSERT INTO refresh_tokens
                (id, session_id, secret_sha256, created_at, expires_at, used_at)
             VALUES (?, ?, ?, ?, ?, NULL)",
        )
        .bind(next_refresh_id.as_str())
        .bind(session_id.as_str())
        .bind(next_refresh_secret_sha256.to_vec())
        .bind(encode_ts(next_now))
        .bind(encode_ts(next_refresh_expires_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        sqlx::query(
            "INSERT INTO api_tokens
                (id, email, session_id, secret_sha256, created_at, expires_at, last_used_at)
             VALUES (?, ?, ?, ?, ?, ?, NULL)",
        )
        .bind(next_access_id.as_str())
        .bind(email.as_str())
        .bind(session_id.as_str())
        .bind(next_access_secret_sha256.to_vec())
        .bind(encode_ts(next_now))
        .bind(encode_ts(next_access_expires_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        tx.commit().await.db(OP)?;

        Ok(SessionRefresh::Rotated {
            email: decode_email(&email, OP)?,
            session_id: SessionId::parse(&session_id).db(OP)?,
        })
    }

    async fn session_revoke(&self, proof: RefreshProof) -> Result<bool, Error> {
        const OP: &str = "revoke session";
        let RefreshProof {
            refresh_id,
            secret_sha256,
            now,
        } = proof;
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(Text, Vec<u8>)> =
            sqlx::query_as("SELECT session_id, secret_sha256 FROM refresh_tokens WHERE id = ?")
                .bind(refresh_id.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let Some((session_id, stored_secret)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        if !constant_time_eq(&stored_secret, &secret_sha256) {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(encode_ts(now))
            .bind(session_id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    async fn token_authenticate(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<Caller>, Error> {
        const OP: &str = "authenticate token";
        let now = Timestamp::now();
        let row: Option<(
            String,
            String,
            Vec<u8>,
            String,
            Option<String>,
            Option<String>,
            String,
        )> = sqlx::query_as(
            "SELECT t.email, t.session_id, t.secret_sha256, t.expires_at,
                    s.revoked_at, s.expires_at, COALESCE(s.scopes, '')
             FROM api_tokens t
             LEFT JOIN sessions s ON s.id = t.session_id
             WHERE t.id = ?",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        let Some((
            email,
            session_id,
            stored_secret,
            token_expires_at,
            session_revoked_at,
            session_expires_at,
            scopes,
        )) = row
        else {
            return Ok(None);
        };
        if !constant_time_eq(&stored_secret, secret_sha256) {
            return Ok(None);
        }
        if decode_ts(&token_expires_at, OP)? <= now {
            return Ok(None);
        }

        if session_revoked_at.is_some() {
            return Ok(None);
        }
        let Some(session_expires_at) = session_expires_at else {
            return Ok(None);
        };
        if decode_ts(&session_expires_at, OP)? <= now {
            return Ok(None);
        }
        let caller = Caller {
            email: decode_email(&email, OP)?,
            session: Some(SessionId::parse(&session_id).db(OP)?),
            scopes: scopes.split_whitespace().map(str::to_owned).collect(),
        };

        let threshold = encode_ts(now.add_seconds(-60));
        let _ = sqlx::query(
            "UPDATE api_tokens SET last_used_at = ?
             WHERE id = ? AND (last_used_at IS NULL OR last_used_at < ?)",
        )
        .bind(encode_ts(now))
        .bind(id.as_str())
        .bind(&threshold)
        .execute(&self.pool)
        .await;
        Ok(Some(caller))
    }

    async fn token_get(&self, id: &TokenId) -> Result<Option<ApiTokenInfo>, Error> {
        const OP: &str = "get token";
        let row: Option<(Text, Text, Option<Text>)> =
            sqlx::query_as("SELECT id, expires_at, last_used_at FROM api_tokens WHERE id = ?")
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        match row {
            None => Ok(None),
            Some((id, expires_at, last_used_at)) => Ok(Some(ApiTokenInfo {
                id: TokenId::parse(&*id).db(OP)?,
                kind: TokenKind::Access,
                name: None,
                expires_at: decode_ts(&expires_at, OP)?,
                last_used_at: opt_ts(last_used_at, OP)?,
            })),
        }
    }

    async fn secret_list(&self, tenant: &TenantId) -> Result<Vec<SecretInfo>, Error> {
        const OP: &str = "list secrets";
        let rows: Vec<(Text, Text, Text)> = sqlx::query_as(
            "SELECT name, created_at, updated_at
             FROM secrets WHERE tenant_id = ? ORDER BY name",
        )
        .bind(tenant.as_str())
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(|(name, created_at, updated_at)| {
                Ok(SecretInfo {
                    name: decode_secret_name(&name, OP)?,
                    created_at: decode_ts(&created_at, OP)?,
                    updated_at: decode_ts(&updated_at, OP)?,
                })
            })
            .collect()
    }

    async fn secret_put(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<SecretPut, Error> {
        const OP: &str = "put secret";
        let now = Timestamp::now();
        let envelope_bytes = serde_json::to_vec(envelope).db(OP)?;
        let mut tx = self.pool.begin().await.db(OP)?;
        let existing: Option<Text> =
            sqlx::query_scalar("SELECT created_at FROM secrets WHERE tenant_id = ? AND name = ?")
                .bind(tenant.as_str())
                .bind(name.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        match existing {
            Some(created_at) => {
                let created_at = decode_ts(&created_at, OP)?;
                sqlx::query(
                    "UPDATE secrets SET envelope = ?, updated_at = ?
                     WHERE tenant_id = ? AND name = ?",
                )
                .bind(envelope_bytes)
                .bind(encode_ts(now))
                .bind(tenant.as_str())
                .bind(name.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
                tx.commit().await.db(OP)?;
                Ok(SecretPut::Replaced(SecretInfo {
                    name: name.clone(),
                    created_at,
                    updated_at: now,
                }))
            }
            None => {
                sqlx::query(
                    "INSERT INTO secrets (tenant_id, name, envelope, created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(tenant.as_str())
                .bind(name.as_str())
                .bind(envelope_bytes)
                .bind(encode_ts(now))
                .bind(encode_ts(now))
                .execute(&mut *tx)
                .await
                .db(OP)?;
                tx.commit().await.db(OP)?;
                Ok(SecretPut::Created(SecretInfo {
                    name: name.clone(),
                    created_at: now,
                    updated_at: now,
                }))
            }
        }
    }

    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error> {
        const OP: &str = "delete secret";
        let result = sqlx::query("DELETE FROM secrets WHERE tenant_id = ? AND name = ?")
            .bind(tenant.as_str())
            .bind(name.as_str())
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn deployment_create(
        &self,
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> Result<DeploymentCreate, Error> {
        const OP: &str = "create deployment";
        let NewDeployment {
            config,
            message,
            secrets,
            files,
            accounts,
        } = deployment;
        let created_at = Timestamp::now();
        let created_by_json = serde_json::to_string(created_by).db(OP)?;
        let secret_names: Vec<SecretName> = secrets
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let file_hashes: Vec<Sha256> = files
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let account_emails: Vec<String> = accounts
            .into_iter()
            .map(|email| email.as_str().to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let mut tx = self.pool.begin().await.db(OP)?;
        let updated =
            sqlx::query("UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?")
                .bind(tenant.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentCreate::TenantNotFound);
        }
        let (latest_version, active_version): (i64, Option<i64>) =
            sqlx::query_as("SELECT latest_version, active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_one(&mut *tx)
                .await
                .db(OP)?;
        let version = parse_version(latest_version, OP)?;
        let base = opt_version(active_version, OP)?;

        sqlx::query(
            "INSERT INTO deployments
                (tenant_id, version, base_version, status, config_sha256, message,
                 created_at, created_by, approved_at, approved_by)
             VALUES (?, ?, ?, 'pending', ?, ?, ?, ?, NULL, NULL)",
        )
        .bind(tenant.as_str())
        .bind(latest_version)
        .bind(active_version)
        .bind(config.as_hex())
        .bind(message.as_deref())
        .bind(encode_ts(created_at))
        .bind(&created_by_json)
        .execute(&mut *tx)
        .await
        .db(OP)?;

        for email in &account_emails {
            sqlx::query(
                "INSERT INTO deployment_accounts (tenant_id, version, email) VALUES (?, ?, ?)",
            )
            .bind(tenant.as_str())
            .bind(latest_version)
            .bind(email.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }

        if !secret_names.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_secrets (tenant_id, version, name, envelope)
                 SELECT tenant_id, ?, name, envelope
                 FROM secrets
                 WHERE tenant_id = ? AND name IN ({})",
                placeholders(secret_names.len())
            );
            let mut query = sqlx::query(&sql).bind(latest_version).bind(tenant.as_str());
            for name in &secret_names {
                query = query.bind(name.as_str());
            }
            let inserted = query.execute(&mut *tx).await.db(OP)?;
            if inserted.rows_affected() < secret_names.len() as u64 {
                let copied: Vec<(Text,)> = sqlx::query_as(
                    "SELECT name FROM deployment_secrets WHERE tenant_id = ? AND version = ?",
                )
                .bind(tenant.as_str())
                .bind(latest_version)
                .fetch_all(&mut *tx)
                .await
                .db(OP)?;
                let copied: HashSet<&str> = copied.iter().map(|(name,)| name.as_str()).collect();
                let missing: Vec<SecretName> = secret_names
                    .iter()
                    .filter(|name| !copied.contains(name.as_str()))
                    .cloned()
                    .collect();
                tx.rollback().await.db(OP)?;
                return Ok(DeploymentCreate::MissingSecrets(missing));
            }
        }

        if !file_hashes.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_files (tenant_id, version, sha256)
                 SELECT tenant_id, ?, sha256
                 FROM files
                 WHERE tenant_id = ? AND sha256 IN ({})",
                placeholders(file_hashes.len())
            );
            let mut query = sqlx::query(&sql).bind(latest_version).bind(tenant.as_str());
            for hash in &file_hashes {
                query = query.bind(hash.as_hex());
            }
            let inserted = query.execute(&mut *tx).await.db(OP)?;
            if inserted.rows_affected() < file_hashes.len() as u64 {
                let copied: Vec<(Text,)> = sqlx::query_as(
                    "SELECT sha256 FROM deployment_files WHERE tenant_id = ? AND version = ?",
                )
                .bind(tenant.as_str())
                .bind(latest_version)
                .fetch_all(&mut *tx)
                .await
                .db(OP)?;
                let copied: HashSet<&str> = copied.iter().map(|(sha,)| sha.as_str()).collect();
                let missing: Vec<Sha256> = file_hashes
                    .iter()
                    .filter(|sha| !copied.contains(sha.as_hex()))
                    .cloned()
                    .collect();
                tx.rollback().await.db(OP)?;
                return Ok(DeploymentCreate::MissingFiles(missing));
            }
        }

        tx.commit().await.db(OP)?;
        Ok(DeploymentCreate::Created(Deployment {
            version,
            status: DeploymentStatus::Pending,
            active: false,
            base,
            message,
            created_at,
            created_by: created_by.clone(),
            approved_at: None,
            approved_by: None,
        }))
    }

    async fn deployment_list(
        &self,
        tenant: &TenantId,
        page: Page,
    ) -> Result<DeploymentPage, Error> {
        const OP: &str = "list deployments";
        let limit = page.limit.clamp(1, 100) as i64;
        let fetch_limit = limit + 1;
        let active_row: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };

        let rows: Vec<DeploymentRow> = match page.cursor {
            Some(cursor) => sqlx::query_as(
                "SELECT version, status, base_version, message, created_at, created_by,
                            approved_at, approved_by
                     FROM deployments
                     WHERE tenant_id = ? AND version < ?
                     ORDER BY version DESC
                     LIMIT ?",
            )
            .bind(tenant.as_str())
            .bind(i64::from(cursor.get()))
            .bind(fetch_limit)
            .fetch_all(&self.pool)
            .await
            .db(OP)?,
            None => sqlx::query_as(
                "SELECT version, status, base_version, message, created_at, created_by,
                            approved_at, approved_by
                     FROM deployments
                     WHERE tenant_id = ?
                     ORDER BY version DESC
                     LIMIT ?",
            )
            .bind(tenant.as_str())
            .bind(fetch_limit)
            .fetch_all(&self.pool)
            .await
            .db(OP)?,
        };

        let mut items = Vec::new();
        let mut has_more = false;
        for (index, row) in rows.into_iter().enumerate() {
            if index == limit as usize {
                has_more = true;
                break;
            }
            items.push(deployment_from_row(row, active, OP)?);
        }
        let next_cursor = if has_more {
            items.last().map(|deployment| deployment.version)
        } else {
            None
        };
        Ok(DeploymentPage {
            items,
            active,
            next_cursor,
        })
    }

    async fn deployment_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<DeploymentDetail>, Error> {
        const OP: &str = "get deployment";
        let active_row: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };
        let row: Option<DeploymentRow> = sqlx::query_as(
            "SELECT version, status, base_version, message, created_at, created_by,
                    approved_at, approved_by
             FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let deployment = deployment_from_row(row, active, OP)?;

        let secret_rows: Vec<(Text,)> = sqlx::query_as(
            "SELECT name FROM deployment_secrets
             WHERE tenant_id = ? AND version = ? ORDER BY name",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let secrets = secret_rows
            .into_iter()
            .map(|(name,)| decode_secret_name(&name, OP))
            .collect::<Result<Vec<_>, _>>()?;

        let file_rows: Vec<(Text, i64)> = sqlx::query_as(
            "SELECT df.sha256, f.size
             FROM deployment_files df
             JOIN files f ON f.tenant_id = df.tenant_id AND f.sha256 = df.sha256
             WHERE df.tenant_id = ? AND df.version = ?
             ORDER BY df.sha256",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let files = file_rows
            .into_iter()
            .map(|(sha256, size)| {
                Ok(FileInfo {
                    sha256: decode_sha256(&sha256, OP)?,
                    size: decode_size(size, OP)?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;

        Ok(Some(DeploymentDetail {
            deployment,
            secrets,
            files,
        }))
    }

    async fn deployment_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        const OP: &str = "get deployment config";
        let config: Option<Text> = sqlx::query_scalar(
            "SELECT config_sha256 FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match config {
            Some(config) => Ok(Some(decode_sha256(&config, OP)?)),
            None => Ok(None),
        }
    }

    async fn deployment_secrets(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Vec<(SecretName, Envelope)>, Error> {
        const OP: &str = "list deployment secrets";
        let rows: Vec<(Text, Vec<u8>)> = sqlx::query_as(
            "SELECT name, envelope
             FROM deployment_secrets
             WHERE tenant_id = ? AND version = ?
             ORDER BY name",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(|(name, envelope)| {
                Ok((
                    decode_secret_name(&name, OP)?,
                    serde_json::from_slice(&envelope).db(OP)?,
                ))
            })
            .collect()
    }

    async fn deployment_approve(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        force: bool,
        approved_by: &Actor,
    ) -> Result<DeploymentApprove, Error> {
        const OP: &str = "approve deployment";
        let now = Timestamp::now();
        let now_text = encode_ts(now);
        let approved_by_json = serde_json::to_string(approved_by).db(OP)?;
        let version_value = i64::from(version.get());
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(Text, Option<i64>, Option<Text>, Text, Text)> = sqlx::query_as(
            "SELECT status, base_version, message, created_at, created_by
             FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        let Some((status, base_version, message, created_at, created_by)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotFound);
        };
        if status.as_str() != "pending" {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotPending);
        }

        let updated = sqlx::query(
            "UPDATE deployments SET status = 'approved', approved_at = ?, approved_by = ?
             WHERE tenant_id = ? AND version = ? AND status = 'pending'",
        )
        .bind(&now_text)
        .bind(&approved_by_json)
        .bind(tenant.as_str())
        .bind(version_value)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotPending);
        }

        let previous_active_row: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let previous_active = previous_active_row.and_then(|(value,)| value);
        let tenant_update = if force {
            sqlx::query("UPDATE tenants SET active_version = ? WHERE id = ?")
                .bind(version_value)
                .bind(tenant.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?
        } else {
            sqlx::query(
                "UPDATE tenants SET active_version = ?
                 WHERE id = ? AND active_version <=> ?",
            )
            .bind(version_value)
            .bind(tenant.as_str())
            .bind(base_version)
            .execute(&mut *tx)
            .await
            .db(OP)?
        };
        if tenant_update.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            let base_row: Option<(Option<i64>,)> = sqlx::query_as(
                "SELECT base_version FROM deployments WHERE tenant_id = ? AND version = ?",
            )
            .bind(tenant.as_str())
            .bind(version_value)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
            let base = match base_row {
                Some((base_version,)) => opt_version(base_version, OP)?,
                None => None,
            };
            let active_row: Option<(Option<i64>,)> =
                sqlx::query_as("SELECT active_version FROM tenants WHERE id = ?")
                    .bind(tenant.as_str())
                    .fetch_optional(&self.pool)
                    .await
                    .db(OP)?;
            let active = match active_row {
                Some((active_version,)) => opt_version(active_version, OP)?,
                None => None,
            };
            return Ok(DeploymentApprove::StaleBase { base, active });
        }

        sqlx::query("DELETE FROM tenant_accounts WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        sqlx::query(
            "INSERT INTO tenant_accounts (tenant_id, email)
             SELECT tenant_id, email FROM deployment_accounts
             WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if previous_active != Some(version_value) {
            sqlx::query(
                "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at)
                 SELECT ?, id, ?, ? FROM devices WHERE tenant_id = ?",
            )
            .bind(tenant.as_str())
            .bind(wake_reason_str(WakeReason::DesiredStateChanged))
            .bind(&now_text)
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        tx.commit().await.db(OP)?;

        Ok(DeploymentApprove::Approved(Deployment {
            version,
            status: DeploymentStatus::Approved,
            active: true,
            base: opt_version(base_version, OP)?,
            message: message.map(Text::into_string),
            created_at: decode_ts(&created_at, OP)?,
            created_by: decode_actor(&created_by, OP)?,
            approved_at: Some(now),
            approved_by: Some(approved_by.clone()),
        }))
    }

    async fn deployment_promote(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<DeploymentPromote, Error> {
        const OP: &str = "promote deployment";
        let now = Timestamp::now();
        let now_text = encode_ts(now);
        let version_value = i64::from(version.get());
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(
            Text,
            Option<i64>,
            Option<Text>,
            Text,
            Text,
            Option<Text>,
            Option<Text>,
        )> = sqlx::query_as(
            "SELECT status, base_version, message, created_at, created_by, approved_at, approved_by
             FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        let Some((status, base_version, message, created_at, created_by, approved_at, approved_by)) =
            row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentPromote::NotFound);
        };
        if status.as_str() != "approved" {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentPromote::NotApproved);
        }

        let previous_active_row: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let previous_active = previous_active_row.and_then(|(value,)| value);
        sqlx::query("UPDATE tenants SET active_version = ? WHERE id = ?")
            .bind(version_value)
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        sqlx::query("DELETE FROM tenant_accounts WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        sqlx::query(
            "INSERT INTO tenant_accounts (tenant_id, email)
             SELECT tenant_id, email FROM deployment_accounts
             WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if previous_active != Some(version_value) {
            sqlx::query(
                "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at)
                 SELECT ?, id, ?, ? FROM devices WHERE tenant_id = ?",
            )
            .bind(tenant.as_str())
            .bind(wake_reason_str(WakeReason::DesiredStateChanged))
            .bind(&now_text)
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        tx.commit().await.db(OP)?;

        let approved_by = match approved_by {
            Some(approved_by) => Some(decode_actor(&approved_by, OP)?),
            None => None,
        };
        Ok(DeploymentPromote::Promoted(Deployment {
            version,
            status: DeploymentStatus::Approved,
            active: true,
            base: opt_version(base_version, OP)?,
            message: message.map(Text::into_string),
            created_at: decode_ts(&created_at, OP)?,
            created_by: decode_actor(&created_by, OP)?,
            approved_at: opt_ts(approved_at, OP)?,
            approved_by,
        }))
    }

    async fn missing_files(
        &self,
        tenant: &TenantId,
        hashes: &[Sha256],
    ) -> Result<Vec<Sha256>, Error> {
        const OP: &str = "find missing files";
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT sha256 FROM files WHERE tenant_id = ? AND sha256 IN ({})",
            placeholders(hashes.len())
        );
        let mut query = sqlx::query_scalar::<_, Text>(&sql).bind(tenant.as_str());
        for hash in hashes {
            query = query.bind(hash.as_hex());
        }
        let present: Vec<Text> = query.fetch_all(&self.pool).await.db(OP)?;
        let present: HashSet<String> = present.into_iter().map(Text::into_string).collect();
        Ok(hashes
            .iter()
            .filter(|hash| !present.contains(hash.as_hex()))
            .cloned()
            .collect())
    }

    async fn file_record(&self, tenant: &TenantId, file: &FileInfo) -> Result<(), Error> {
        const OP: &str = "record file";
        let size = i64::try_from(file.size)
            .map_err(|_| data_error(OP, format!("file size {} is too large", file.size)))?;
        sqlx::query(
            "INSERT INTO files (tenant_id, sha256, size, created_at)
             VALUES (?, ?, ?, ?)
             ON DUPLICATE KEY UPDATE sha256 = VALUES(sha256)",
        )
        .bind(tenant.as_str())
        .bind(file.sha256.as_hex())
        .bind(size)
        .bind(encode_ts(Timestamp::now()))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Android device management
    // -----------------------------------------------------------------------

    async fn policy_mapping_get(
        &self,
        tenant: &TenantId,
        source_key: &str,
    ) -> Result<Option<(PolicyId, String)>, Error> {
        const OP: &str = "get Android policy mapping";
        let row: Option<(Text, Text)> = sqlx::query_as(
            "SELECT policy_id, revision FROM android_policies WHERE tenant_id = ? AND source_key = ?",
        )
        .bind(tenant.as_str())
        .bind(source_key)
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match row {
            Some((policy_id, revision)) => Ok(Some((
                decode_policy_id(&policy_id, OP)?,
                revision.into_string(),
            ))),
            None => Ok(None),
        }
    }

    async fn policy_mapping_put(
        &self,
        tenant: &TenantId,
        source_key: &str,
        policy_id: &PolicyId,
        revision: &str,
    ) -> Result<(), Error> {
        const OP: &str = "put Android policy mapping";
        sqlx::query(
            "INSERT INTO android_policies (tenant_id, source_key, policy_id, revision)
             VALUES (?, ?, ?, ?)
             ON DUPLICATE KEY UPDATE
                 policy_id = VALUES(policy_id),
                 revision = VALUES(revision)",
        )
        .bind(tenant.as_str())
        .bind(source_key)
        .bind(policy_id.as_str())
        .bind(revision)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn declaration_put(
        &self,
        tenant: &TenantId,
        declaration: &Declaration,
    ) -> Result<(), Error> {
        const OP: &str = "put Android declaration";
        let content = serde_json::to_string(declaration).db(OP)?;
        sqlx::query(
            "INSERT INTO android_declarations
                (tenant_id, declaration_id, token, content, created_at)
             VALUES (?, ?, ?, ?, ?)
             ON DUPLICATE KEY UPDATE declaration_id = VALUES(declaration_id)",
        )
        .bind(tenant.as_str())
        .bind(declaration.id().as_str())
        .bind(declaration.token().as_hex())
        .bind(content.as_str())
        .bind(encode_ts(Timestamp::now()))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn declarations_get(
        &self,
        tenant: &TenantId,
        refs: &[DeclarationRef],
    ) -> Result<Vec<Declaration>, Error> {
        const OP: &str = "get Android declarations";
        let mut declarations = Vec::new();
        for reference in refs {
            let content: Option<Text> = sqlx::query_scalar(
                "SELECT content FROM android_declarations
                 WHERE tenant_id = ? AND declaration_id = ? AND token = ?",
            )
            .bind(tenant.as_str())
            .bind(reference.id.as_str())
            .bind(reference.token.as_hex())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
            if let Some(content) = content {
                let declaration: Declaration = serde_json::from_str(content.as_str()).db(OP)?;
                declarations.push(declaration);
            }
        }
        Ok(declarations)
    }

    async fn manifest_put(&self, tenant: &TenantId, manifest: &Manifest) -> Result<(), Error> {
        const OP: &str = "put Android manifest";
        let content = serde_json::to_string(manifest).db(OP)?;
        sqlx::query(
            "INSERT INTO android_manifests (tenant_id, token, manifest, created_at)
             VALUES (?, ?, ?, ?)
             ON DUPLICATE KEY UPDATE token = VALUES(token)",
        )
        .bind(tenant.as_str())
        .bind(manifest.token.as_hex())
        .bind(content.as_str())
        .bind(encode_ts(Timestamp::now()))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn manifest_get(
        &self,
        tenant: &TenantId,
        token: &Sha256,
    ) -> Result<Option<Manifest>, Error> {
        const OP: &str = "get Android manifest";
        let content: Option<Text> = sqlx::query_scalar(
            "SELECT manifest FROM android_manifests WHERE tenant_id = ? AND token = ?",
        )
        .bind(tenant.as_str())
        .bind(token.as_hex())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match content {
            Some(content) => Ok(Some(serde_json::from_str(content.as_str()).db(OP)?)),
            None => Ok(None),
        }
    }

    async fn deployment_manifest_set(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        manifest_token: &Sha256,
    ) -> Result<(), Error> {
        const OP: &str = "set deployment Android manifest";
        sqlx::query(
            "INSERT INTO deployment_android (tenant_id, version, manifest_token)
             VALUES (?, ?, ?)
             ON DUPLICATE KEY UPDATE manifest_token = VALUES(manifest_token)",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .bind(manifest_token.as_hex())
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn deployment_manifest_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        const OP: &str = "get deployment Android manifest";
        let token: Option<Text> = sqlx::query_scalar(
            "SELECT manifest_token FROM deployment_android WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        token.map(|value| decode_sha256(&value, OP)).transpose()
    }

    async fn tenant_domain_set(
        &self,
        tenant: &TenantId,
        domain: Option<&str>,
    ) -> Result<(), Error> {
        const OP: &str = "set tenant domain";
        let mut tx = self.pool.begin().await.db(OP)?;
        sqlx::query("DELETE FROM tenant_domains WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        if let Some(domain) = domain {
            sqlx::query("INSERT INTO tenant_domains (tenant_id, domain) VALUES (?, ?)")
                .bind(tenant.as_str())
                .bind(domain)
                .execute(&mut *tx)
                .await
                .db(OP)?;
        }
        tx.commit().await.db(OP)?;
        Ok(())
    }

    async fn tenant_find_by_domain(&self, domain: &str) -> Result<Option<Tenant>, Error> {
        const OP: &str = "find tenant by domain";
        let row: Option<TenantRow> = sqlx::query_as(
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at
             FROM tenants t
             JOIN tenant_domains td ON td.tenant_id = t.id
             WHERE td.domain = ? AND t.deleted_at IS NULL",
        )
        .bind(domain)
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    async fn enrollment_token_create(&self, token: NewEnrollmentToken) -> Result<(), Error> {
        const OP: &str = "create enrollment token";
        let NewEnrollmentToken {
            token_sha256,
            tenant_id,
            mode,
            expires_at,
            created_at,
        } = token;
        sqlx::query(
            "INSERT INTO enrollment_tokens
                (token_sha256, tenant_id, mode, expires_at, consumed_at, created_at)
             VALUES (?, ?, ?, ?, NULL, ?)",
        )
        .bind(token_sha256.to_vec())
        .bind(tenant_id.as_str())
        .bind(mode.map(|mode| mode.as_str()))
        .bind(encode_ts(expires_at))
        .bind(encode_ts(created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn enrollment_token_get(
        &self,
        token_sha256: &[u8; 32],
    ) -> Result<Option<EnrollmentTokenRecord>, Error> {
        const OP: &str = "get enrollment token";
        load_token_mysql(&self.pool, token_sha256, OP).await
    }

    async fn enrollment_session_create(&self, session: NewEnrollmentSession) -> Result<(), Error> {
        const OP: &str = "create enrollment session";
        let NewEnrollmentSession {
            id,
            tenant_id,
            mode,
            csr_public_key_sha256,
            pkce_challenge,
            state,
            token_sha256,
            email,
            expires_at,
            created_at,
        } = session;
        sqlx::query(
            "INSERT INTO enrollment_sessions
                (id, tenant_id, mode, csr_public_key_sha256, pkce_challenge, state,
                 token_sha256, email, code_sha256, approver, expires_at, approved_at,
                 consumed_at, device_id, certificate_id, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, ?, NULL, NULL, NULL, NULL, ?)",
        )
        .bind(id.as_str())
        .bind(tenant_id.as_str())
        .bind(mode.as_str())
        .bind(csr_public_key_sha256.as_str())
        .bind(pkce_challenge.as_str())
        .bind(state.as_str())
        .bind(token_sha256.map(|value| value.to_vec()))
        .bind(email.as_ref().map(|email| email.as_str()))
        .bind(encode_ts(expires_at))
        .bind(encode_ts(created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn enrollment_session_get(
        &self,
        id: &EnrollmentSessionId,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        const OP: &str = "get enrollment session";
        load_session_mysql(&self.pool, id, OP).await
    }

    async fn enrollment_session_find_by_token_key(
        &self,
        token_sha256: &[u8; 32],
        csr_key: &str,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        const OP: &str = "find enrollment session by token key";
        let sql = format!(
            "SELECT {SESSION_COLUMNS} FROM enrollment_sessions
             WHERE token_sha256 = ? AND csr_public_key_sha256 = ?
             ORDER BY created_at DESC, id DESC LIMIT 1"
        );
        let row = sqlx::query(&sql)
            .bind(token_sha256.to_vec())
            .bind(csr_key)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.as_ref()
            .map(|row| session_from_mysql_row(row, OP))
            .transpose()
    }

    async fn enrollment_session_authorize(
        &self,
        id: &EnrollmentSessionId,
        code_sha256: [u8; 32],
        approver: &Email,
        now: Timestamp,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        const OP: &str = "authorize enrollment session";
        let now_text = encode_ts(now);
        let mut tx = self.pool.begin().await.db(OP)?;
        let result = sqlx::query(
            "UPDATE enrollment_sessions
             SET code_sha256 = ?, approver = ?, approved_at = ?
             WHERE id = ? AND consumed_at IS NULL AND approved_at IS NULL AND expires_at > ?",
        )
        .bind(code_sha256.to_vec())
        .bind(approver.as_str())
        .bind(&now_text)
        .bind(id.as_str())
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        }
        let session = load_session_mysql(&mut *tx, id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(session)
    }

    async fn enrollment_complete(
        &self,
        completion: EnrollmentCompletion,
    ) -> Result<EnrollmentCompleteOutcome, Error> {
        const OP: &str = "complete enrollment";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(session) = load_session_mysql(&mut *tx, &completion.session_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(EnrollmentCompleteOutcome::SessionNotFound);
        };
        if session.csr_public_key_sha256 != completion.csr_public_key_sha256 {
            tx.rollback().await.db(OP)?;
            return Ok(EnrollmentCompleteOutcome::CsrMismatch);
        }
        if session.mode != completion.mode {
            tx.rollback().await.db(OP)?;
            return Ok(EnrollmentCompleteOutcome::ModeMismatch);
        }
        if session.consumed_at.is_some() {
            if session.device_id.as_ref() == Some(&completion.device_id) {
                if let (Some(device_id), Some(certificate_id)) =
                    (session.device_id.clone(), session.certificate_id.clone())
                {
                    let device =
                        load_device_mysql(&mut *tx, &session.tenant_id, &device_id, OP).await?;
                    let certificate =
                        load_certificate_mysql(&mut *tx, &session.tenant_id, &certificate_id, OP)
                            .await?;
                    if let (Some(device), Some(certificate)) = (device, certificate) {
                        tx.commit().await.db(OP)?;
                        return Ok(EnrollmentCompleteOutcome::AlreadyEnrolled {
                            device,
                            certificate,
                        });
                    }
                }
            }
            tx.rollback().await.db(OP)?;
            return Ok(EnrollmentCompleteOutcome::SessionConsumed);
        }
        if session.expires_at <= completion.now {
            tx.rollback().await.db(OP)?;
            return Ok(EnrollmentCompleteOutcome::SessionExpired);
        }

        let device = DeviceRecord {
            id: completion.device_id.clone(),
            tenant_id: session.tenant_id.clone(),
            mode: completion.mode,
            state: DeviceState::Enrolled,
            user_unenroll_allowed: true,
            facts: DeviceFacts::default(),
            manifest_token: None,
            last_status_token: None,
            statuses: Vec::new(),
            last_error: None,
            current_certificate_id: Some(completion.certificate.id.clone()),
            pending_certificate_id: None,
            csr_public_key_sha256: Some(completion.csr_public_key_sha256.clone()),
            approved_by: completion.approved_by.clone(),
            enrolled_at: completion.now,
            last_check_in_at: None,
            unenroll_command_id: None,
            unenroll_factory_reset: false,
            unenroll_requested_at: None,
            unenroll_delivered_at: None,
            unenroll_acknowledged_at: None,
            unenroll_completed_at: None,
            unenroll_cancelled_at: None,
            created_at: completion.now,
        };
        insert_device_mysql(&mut *tx, &device, OP).await?;

        let new_certificate = &completion.certificate;
        let certificate = IssuedCertificateRecord {
            id: new_certificate.id.clone(),
            tenant_id: new_certificate.tenant_id.clone(),
            device_id: new_certificate.device_id.clone(),
            serial: new_certificate.serial.clone(),
            issuer_id: new_certificate.issuer_id.clone(),
            kind: new_certificate.kind,
            certificate_chain_pem: new_certificate.certificate_chain_pem.clone(),
            csr_public_key_sha256: new_certificate.csr_public_key_sha256.clone(),
            issued_at: new_certificate.issued_at,
            expires_at: new_certificate.expires_at,
            activated_at: new_certificate.activated_at,
            retired_at: None,
            revoked_at: None,
        };
        insert_certificate_mysql(&mut *tx, &certificate, OP).await?;

        let now_text = encode_ts(completion.now);
        sqlx::query(
            "UPDATE enrollment_sessions
             SET consumed_at = ?, device_id = ?, certificate_id = ?
             WHERE id = ?",
        )
        .bind(&now_text)
        .bind(completion.device_id.as_str())
        .bind(completion.certificate.id.as_str())
        .bind(completion.session_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;

        if let Some(token_sha256) = completion.token_sha256 {
            sqlx::query(
                "UPDATE enrollment_tokens SET consumed_at = ?
                 WHERE token_sha256 = ? AND consumed_at IS NULL",
            )
            .bind(&now_text)
            .bind(token_sha256.to_vec())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }

        tx.commit().await.db(OP)?;
        Ok(EnrollmentCompleteOutcome::Enrolled {
            device,
            certificate,
        })
    }

    async fn device_get(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
    ) -> Result<Option<DeviceRecord>, Error> {
        const OP: &str = "get Android device";
        load_device_mysql(&self.pool, tenant, id, OP).await
    }

    async fn device_list(
        &self,
        tenant: &TenantId,
        filter: DeviceFilter,
    ) -> Result<DevicePage, Error> {
        const OP: &str = "list Android devices";
        let limit = i64::from(filter.limit.clamp(1, 100));
        let mut sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ?");
        if filter.mode.is_some() {
            sql.push_str(" AND mode = ?");
        }
        if filter.state.is_some() {
            sql.push_str(" AND state = ?");
        }
        if filter.search.is_some() {
            sql.push_str(
                " AND (INSTR(LOWER(id), LOWER(?)) > 0 OR INSTR(LOWER(facts), LOWER(?)) > 0)",
            );
        }
        if filter.cursor.is_some() {
            sql.push_str(" AND id > ?");
        }
        sql.push_str(" ORDER BY id ASC LIMIT ?");
        let mut query = sqlx::query(&sql).bind(tenant.as_str());
        if let Some(mode) = filter.mode {
            query = query.bind(mode.as_str());
        }
        if let Some(state) = filter.state {
            query = query.bind(state.as_str());
        }
        if let Some(search) = &filter.search {
            query = query.bind(search.as_str()).bind(search.as_str());
        }
        if let Some(cursor) = &filter.cursor {
            query = query.bind(cursor.as_str());
        }
        query = query.bind(limit + 1);
        let rows = query.fetch_all(&self.pool).await.db(OP)?;
        let mut items = Vec::new();
        let mut has_more = false;
        for (index, row) in rows.iter().enumerate() {
            if index == limit as usize {
                has_more = true;
                break;
            }
            items.push(device_from_mysql_row(row, OP)?);
        }
        let next_cursor = if has_more {
            items.last().map(|device| device.id.clone())
        } else {
            None
        };
        Ok(DevicePage { items, next_cursor })
    }

    async fn device_sync(
        &self,
        update: DeviceSyncUpdate,
    ) -> Result<Option<DeviceSyncOutcome>, Error> {
        const OP: &str = "sync Android device";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(mut device) =
            load_device_mysql(&mut *tx, &update.tenant_id, &update.device_id, OP).await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(update.now);

        for ack in &update.command_acks {
            let row: Option<(Text,)> = sqlx::query_as(
                "SELECT state FROM device_commands
                 WHERE id = ? AND tenant_id = ? AND device_id = ?",
            )
            .bind(ack.id.as_str())
            .bind(update.tenant_id.as_str())
            .bind(update.device_id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
            let Some((state,)) = row else {
                continue;
            };
            match ack.outcome {
                CommandOutcome::Received => {
                    if state.as_str() != "completed"
                        && state.as_str() != "failed"
                        && state.as_str() != "cancelled"
                    {
                        sqlx::query(
                            "UPDATE device_commands
                             SET state = 'acknowledged', acknowledged_at = COALESCE(acknowledged_at, ?)
                             WHERE id = ? AND tenant_id = ? AND device_id = ?",
                        )
                        .bind(&now_text)
                        .bind(ack.id.as_str())
                        .bind(update.tenant_id.as_str())
                        .bind(update.device_id.as_str())
                        .execute(&mut *tx)
                        .await
                        .db(OP)?;
                    }
                    device.state = DeviceState::Unenrolling;
                    if device.unenroll_acknowledged_at.is_none() {
                        device.unenroll_acknowledged_at = Some(update.now);
                    }
                }
                CommandOutcome::Completed => {
                    sqlx::query(
                        "UPDATE device_commands
                         SET state = 'completed', completed_at = COALESCE(completed_at, ?),
                             detail = COALESCE(?, detail)
                         WHERE id = ? AND tenant_id = ? AND device_id = ?",
                    )
                    .bind(&now_text)
                    .bind(ack.detail.as_deref())
                    .bind(ack.id.as_str())
                    .bind(update.tenant_id.as_str())
                    .bind(update.device_id.as_str())
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                    device.state = DeviceState::Unenrolled;
                    device.unenroll_completed_at = Some(update.now);
                }
                CommandOutcome::Failed => {
                    sqlx::query(
                        "UPDATE device_commands
                         SET state = 'failed', completed_at = COALESCE(completed_at, ?),
                             detail = COALESCE(?, detail)
                         WHERE id = ? AND tenant_id = ? AND device_id = ?",
                    )
                    .bind(&now_text)
                    .bind(ack.detail.as_deref())
                    .bind(ack.id.as_str())
                    .bind(update.tenant_id.as_str())
                    .bind(update.device_id.as_str())
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                }
            }
        }

        device.facts = update.facts.clone();
        if let Some(token) = &update.manifest_token {
            device.manifest_token = Some(token.clone());
        }
        if let Some(token) = &update.status_token {
            device.last_status_token = Some(token.clone());
        }
        if let Some(statuses) = update.statuses {
            device.statuses = statuses;
        }
        device.last_error = update.last_error.clone();
        device.last_check_in_at = Some(update.now);

        let command_rows: Vec<(Text, i64, Text)> = sqlx::query_as(
            "SELECT id, factory_reset, state FROM device_commands
             WHERE tenant_id = ? AND device_id = ?
               AND state IN ('queued', 'delivered')
               AND acknowledged_at IS NULL AND completed_at IS NULL
             ORDER BY created_at, id",
        )
        .bind(update.tenant_id.as_str())
        .bind(update.device_id.as_str())
        .fetch_all(&mut *tx)
        .await
        .db(OP)?;
        let mut commands = Vec::new();
        for (command_id, factory_reset, state) in command_rows {
            let command_id = command_id.into_string();
            if state.as_str() == "queued" {
                sqlx::query(
                    "UPDATE device_commands
                     SET state = 'delivered', delivered_at = COALESCE(delivered_at, ?)
                     WHERE id = ? AND tenant_id = ? AND device_id = ?",
                )
                .bind(&now_text)
                .bind(command_id.as_str())
                .bind(update.tenant_id.as_str())
                .bind(update.device_id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            }
            if device
                .unenroll_command_id
                .as_ref()
                .is_some_and(|id| id.as_str() == command_id.as_str())
                && device.unenroll_delivered_at.is_none()
            {
                device.unenroll_delivered_at = Some(update.now);
            }
            commands.push(Command::Unenroll {
                id: CommandId::new(command_id),
                factory_reset: factory_reset != 0,
            });
        }

        let stored_status_token = device.last_status_token.clone();
        write_device_mutable_mysql(&mut *tx, &device, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(Some(DeviceSyncOutcome {
            device,
            commands,
            stored_status_token,
        }))
    }

    async fn device_set_user_unenroll(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        allowed: bool,
        now: Timestamp,
    ) -> Result<Option<DeviceRecord>, Error> {
        const OP: &str = "set device user unenroll";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(mut device) = load_device_mysql(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        sqlx::query("UPDATE devices SET user_unenroll_allowed = ? WHERE tenant_id = ? AND id = ?")
            .bind(bool_int(allowed))
            .bind(tenant.as_str())
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        device.user_unenroll_allowed = allowed;
        insert_wake_row_mysql(
            &mut *tx,
            tenant,
            id,
            WakeReason::UserUnenrollChanged,
            now,
            OP,
        )
        .await?;
        tx.commit().await.db(OP)?;
        Ok(Some(device))
    }

    async fn device_queue_unenroll(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        factory_reset: bool,
        now: Timestamp,
    ) -> Result<UnenrollQueueOutcome, Error> {
        const OP: &str = "queue device unenroll";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(mut device) = load_device_mysql(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(UnenrollQueueOutcome::NotFound);
        };
        if device.state != DeviceState::Enrolled {
            tx.rollback().await.db(OP)?;
            return Ok(UnenrollQueueOutcome::InvalidState(device));
        }
        let active: Option<(Text,)> = sqlx::query_as(
            "SELECT id FROM device_commands
             WHERE tenant_id = ? AND device_id = ? AND state IN ('queued', 'delivered')
             LIMIT 1",
        )
        .bind(tenant.as_str())
        .bind(id.as_str())
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        if active.is_some() {
            tx.rollback().await.db(OP)?;
            return Ok(UnenrollQueueOutcome::AlreadyQueued(device));
        }

        let command_id = CommandId::generate();
        let now_text = encode_ts(now);
        sqlx::query(
            "INSERT INTO device_commands
                (id, tenant_id, device_id, factory_reset, state, created_at,
                 delivered_at, acknowledged_at, completed_at, detail)
             VALUES (?, ?, ?, ?, 'queued', ?, NULL, NULL, NULL, NULL)",
        )
        .bind(command_id.as_str())
        .bind(tenant.as_str())
        .bind(id.as_str())
        .bind(bool_int(factory_reset))
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        sqlx::query(
            "UPDATE devices SET
                unenroll_command_id = ?, unenroll_factory_reset = ?,
                unenroll_requested_at = ?, unenroll_delivered_at = NULL,
                unenroll_acknowledged_at = NULL, unenroll_completed_at = NULL,
                unenroll_cancelled_at = NULL
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(command_id.as_str())
        .bind(bool_int(factory_reset))
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        device.unenroll_command_id = Some(command_id);
        device.unenroll_factory_reset = factory_reset;
        device.unenroll_requested_at = Some(now);
        device.unenroll_delivered_at = None;
        device.unenroll_acknowledged_at = None;
        device.unenroll_completed_at = None;
        device.unenroll_cancelled_at = None;
        insert_wake_row_mysql(&mut *tx, tenant, id, WakeReason::CommandQueued, now, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(UnenrollQueueOutcome::Queued(device))
    }

    async fn device_cancel_unenroll(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        now: Timestamp,
    ) -> Result<UnenrollCancelOutcome, Error> {
        const OP: &str = "cancel device unenroll";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(mut device) = load_device_mysql(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(UnenrollCancelOutcome::NotFound);
        };
        if device.unenroll_delivered_at.is_some()
            || device.unenroll_acknowledged_at.is_some()
            || device.unenroll_completed_at.is_some()
            || device.state != DeviceState::Enrolled
            || device.unenroll_command_id.is_none()
        {
            tx.rollback().await.db(OP)?;
            return Ok(UnenrollCancelOutcome::InvalidState(device));
        }
        let command_id = device.unenroll_command_id.clone();
        let now_text = encode_ts(now);
        if let Some(command_id) = &command_id {
            let updated = sqlx::query(
                "UPDATE device_commands SET state = 'cancelled'
                 WHERE id = ? AND tenant_id = ? AND device_id = ?
                   AND state IN ('queued', 'delivered')",
            )
            .bind(command_id.as_str())
            .bind(tenant.as_str())
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if updated.rows_affected() == 0 {
                tx.rollback().await.db(OP)?;
                return Ok(UnenrollCancelOutcome::InvalidState(device));
            }
        }
        sqlx::query(
            "UPDATE devices SET
                unenroll_command_id = NULL, unenroll_factory_reset = 0,
                unenroll_requested_at = NULL, unenroll_delivered_at = NULL,
                unenroll_acknowledged_at = NULL, unenroll_cancelled_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        device.unenroll_command_id = None;
        device.unenroll_factory_reset = false;
        device.unenroll_requested_at = None;
        device.unenroll_delivered_at = None;
        device.unenroll_acknowledged_at = None;
        device.unenroll_cancelled_at = Some(now);
        tx.commit().await.db(OP)?;
        Ok(UnenrollCancelOutcome::Cancelled(device))
    }

    async fn device_user_unenroll(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<Option<DeviceRecord>, Error> {
        const OP: &str = "record user unenroll";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(mut device) = load_device_mysql(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        sqlx::query(
            "UPDATE devices SET state = ?, unenroll_completed_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(DeviceState::Unenrolled.as_str())
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if let Some(command_id) = &device.unenroll_command_id {
            sqlx::query(
                "UPDATE device_commands
                 SET state = 'completed', completed_at = COALESCE(completed_at, ?),
                     detail = COALESCE(?, detail)
                 WHERE id = ? AND tenant_id = ? AND device_id = ?",
            )
            .bind(&now_text)
            .bind(reason)
            .bind(command_id.as_str())
            .bind(tenant.as_str())
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        device.state = DeviceState::Unenrolled;
        device.unenroll_completed_at = Some(now);
        tx.commit().await.db(OP)?;
        Ok(Some(device))
    }

    async fn device_report_unenrolled(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<Option<DeviceRecord>, Error> {
        const OP: &str = "record device unenrolled report";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(mut device) = load_device_mysql(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        sqlx::query(
            "UPDATE devices SET state = ?, unenroll_completed_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(DeviceState::Unenrolled.as_str())
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if let Some(command_id) = &device.unenroll_command_id {
            sqlx::query(
                "UPDATE device_commands
                 SET state = 'completed', completed_at = COALESCE(completed_at, ?),
                     detail = COALESCE(?, detail)
                 WHERE id = ? AND tenant_id = ? AND device_id = ?",
            )
            .bind(&now_text)
            .bind(reason)
            .bind(command_id.as_str())
            .bind(tenant.as_str())
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        device.state = DeviceState::Unenrolled;
        device.unenroll_completed_at = Some(now);
        tx.commit().await.db(OP)?;
        Ok(Some(device))
    }

    async fn certificate_lookup(
        &self,
        issuer_id: &str,
        serial: &str,
    ) -> Result<CertificateLookup, Error> {
        const OP: &str = "lookup certificate";
        let sql = format!(
            "SELECT {CERTIFICATE_COLUMNS} FROM issued_certificates
             WHERE issuer_id = ? AND serial = ?"
        );
        let row = sqlx::query(&sql)
            .bind(issuer_id)
            .bind(serial)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        match row {
            Some(row) => Ok(CertificateLookup::Found(certificate_from_mysql_row(
                &row, OP,
            )?)),
            None => Ok(CertificateLookup::NotFound),
        }
    }

    async fn certificate_get(
        &self,
        tenant: &TenantId,
        id: &CertificateId,
    ) -> Result<Option<IssuedCertificateRecord>, Error> {
        const OP: &str = "get certificate";
        load_certificate_mysql(&self.pool, tenant, id, OP).await
    }

    async fn certificate_set_pending(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate: NewIssuedCertificate,
        now: Timestamp,
    ) -> Result<CertificatePending, Error> {
        const OP: &str = "set pending certificate";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(mut device) = load_device_mysql(&mut *tx, tenant, device, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificatePending::NotFound);
        };
        if device.state != DeviceState::Enrolled {
            tx.rollback().await.db(OP)?;
            return Ok(CertificatePending::InvalidState);
        }
        let now_text = encode_ts(now);
        sqlx::query(
            "UPDATE issued_certificates SET retired_at = ?
             WHERE tenant_id = ? AND device_id = ? AND kind = 'pending_device'
               AND retired_at IS NULL AND revoked_at IS NULL",
        )
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(device.id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let record = IssuedCertificateRecord {
            id: certificate.id.clone(),
            tenant_id: tenant.clone(),
            device_id: Some(device.id.clone()),
            serial: certificate.serial.clone(),
            issuer_id: certificate.issuer_id.clone(),
            kind: CertificateKind::PendingDevice,
            certificate_chain_pem: certificate.certificate_chain_pem.clone(),
            csr_public_key_sha256: certificate.csr_public_key_sha256.clone(),
            issued_at: certificate.issued_at,
            expires_at: certificate.expires_at,
            activated_at: None,
            retired_at: None,
            revoked_at: None,
        };
        insert_certificate_mysql(&mut *tx, &record, OP).await?;
        sqlx::query("UPDATE devices SET pending_certificate_id = ? WHERE tenant_id = ? AND id = ?")
            .bind(record.id.as_str())
            .bind(tenant.as_str())
            .bind(device.id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        device.pending_certificate_id = Some(record.id.clone());
        tx.commit().await.db(OP)?;
        Ok(CertificatePending::Set(record))
    }

    async fn certificate_activate(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate_id: &CertificateId,
        now: Timestamp,
    ) -> Result<CertificateActivate, Error> {
        const OP: &str = "activate certificate";
        let mut tx = self.pool.begin().await.db(OP)?;
        let Some(certificate) =
            load_certificate_mysql(&mut *tx, tenant, certificate_id, OP).await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificateActivate::NotFound);
        };
        let Some(device) = load_device_mysql(&mut *tx, tenant, device, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificateActivate::NotFound);
        };
        if device.pending_certificate_id.as_ref() == Some(certificate_id)
            && certificate.kind == CertificateKind::PendingDevice
            && certificate.retired_at.is_none()
            && certificate.revoked_at.is_none()
        {
            let now_text = encode_ts(now);
            if let Some(old_id) = &device.current_certificate_id {
                sqlx::query(
                    "UPDATE issued_certificates SET retired_at = ?
                     WHERE tenant_id = ? AND id = ? AND retired_at IS NULL",
                )
                .bind(&now_text)
                .bind(tenant.as_str())
                .bind(old_id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            }
            sqlx::query(
                "UPDATE issued_certificates SET kind = 'device', activated_at = ?
                 WHERE tenant_id = ? AND id = ?",
            )
            .bind(&now_text)
            .bind(tenant.as_str())
            .bind(certificate_id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            sqlx::query(
                "UPDATE devices
                 SET current_certificate_id = ?, pending_certificate_id = NULL
                 WHERE tenant_id = ? AND id = ?",
            )
            .bind(certificate_id.as_str())
            .bind(tenant.as_str())
            .bind(device.id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            tx.commit().await.db(OP)?;
            let mut updated = certificate;
            updated.kind = CertificateKind::Device;
            updated.activated_at = Some(now);
            updated.retired_at = None;
            return Ok(CertificateActivate::Activated(updated));
        }
        if device.current_certificate_id.as_ref() == Some(certificate_id)
            && certificate.kind == CertificateKind::Device
            && certificate.retired_at.is_none()
            && certificate.revoked_at.is_none()
        {
            tx.commit().await.db(OP)?;
            return Ok(CertificateActivate::AlreadyActive(certificate));
        }
        tx.rollback().await.db(OP)?;
        Ok(CertificateActivate::InvalidState)
    }

    async fn wake_list_after(
        &self,
        device: &DeviceId,
        after_id: i64,
        limit: u32,
    ) -> Result<Vec<WakeRow>, Error> {
        const OP: &str = "list wake rows";
        let limit = i64::from(limit.clamp(1, 200));
        let rows: Vec<(i64, Text, Text, Text, Text)> = sqlx::query_as(
            "SELECT id, tenant_id, device_id, reason, created_at
             FROM wake_rows WHERE device_id = ? AND id > ?
             ORDER BY id ASC LIMIT ?",
        )
        .bind(device.as_str())
        .bind(after_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(
                |(id, tenant_id, device_id, reason, created_at)| -> Result<WakeRow, Error> {
                    Ok(WakeRow {
                        id,
                        tenant_id: TenantId::parse(&tenant_id).db(OP)?,
                        device_id: DeviceId::new(device_id.into_string()),
                        reason: decode_wake_reason(&reason, OP)?,
                        created_at: decode_ts(&created_at, OP)?,
                    })
                },
            )
            .collect()
    }

    async fn wake_latest_id(&self) -> Result<i64, Error> {
        const OP: &str = "get latest wake row id";
        let latest: Option<i64> =
            sqlx::query_scalar::<_, Option<i64>>("SELECT MAX(id) FROM wake_rows")
                .fetch_one(&self.pool)
                .await
                .db(OP)?;
        Ok(latest.unwrap_or(0))
    }

    async fn pki_state_get(&self, key: &str) -> Result<Option<PkiStateRecord>, Error> {
        const OP: &str = "get PKI state";
        let row: Option<(Text, Text, Text)> =
            sqlx::query_as("SELECT `key`, value, updated_at FROM pki_state WHERE `key` = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        match row {
            Some((key, value, updated_at)) => Ok(Some(PkiStateRecord {
                key: key.into_string(),
                value: value.into_string(),
                updated_at: decode_ts(&updated_at, OP)?,
            })),
            None => Ok(None),
        }
    }

    async fn pki_state_put(&self, key: &str, value: &str, now: Timestamp) -> Result<(), Error> {
        const OP: &str = "put PKI state";
        sqlx::query(
            "INSERT INTO pki_state (`key`, value, updated_at) VALUES (?, ?, ?)
             ON DUPLICATE KEY UPDATE
                 value = VALUES(value),
                 updated_at = VALUES(updated_at)",
        )
        .bind(key)
        .bind(value)
        .bind(encode_ts(now))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn lease_acquire(
        &self,
        name: &str,
        holder: &str,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "acquire depot lease";
        let now_text = encode_ts(now);
        let expires_text = encode_ts(expires_at);
        let mut tx = self.pool.begin().await.db(OP)?;
        let inserted = sqlx::query(
            "INSERT IGNORE INTO depot_leases (name, holder, expires_at) VALUES (?, ?, ?)",
        )
        .bind(name)
        .bind(holder)
        .bind(&expires_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();
        let acquired = if inserted > 0 {
            true
        } else {
            let updated = sqlx::query(
                "UPDATE depot_leases SET holder = ?, expires_at = ?
                 WHERE name = ? AND (holder = ? OR expires_at <= ?)",
            )
            .bind(holder)
            .bind(&expires_text)
            .bind(name)
            .bind(holder)
            .bind(&now_text)
            .execute(&mut *tx)
            .await
            .db(OP)?
            .rows_affected();
            if updated > 0 {
                true
            } else {
                let existing: Option<(Text,)> =
                    sqlx::query_as("SELECT holder FROM depot_leases WHERE name = ?")
                        .bind(name)
                        .fetch_optional(&mut *tx)
                        .await
                        .db(OP)?;
                matches!(existing, Some((existing_holder,)) if existing_holder.as_str() == holder)
            }
        };
        if acquired {
            tx.commit().await.db(OP)?;
        } else {
            tx.rollback().await.db(OP)?;
        }
        Ok(acquired)
    }

    async fn lease_release(&self, name: &str, holder: &str) -> Result<bool, Error> {
        const OP: &str = "release depot lease";
        let result = sqlx::query("DELETE FROM depot_leases WHERE name = ? AND holder = ?")
            .bind(name)
            .bind(holder)
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn android_cleanup(
        &self,
        now: Timestamp,
        pending_cert_cutoff: Timestamp,
        unenroll_window_cutoff: Timestamp,
    ) -> Result<CleanupCounts, Error> {
        const OP: &str = "Android cleanup";
        let now_text = encode_ts(now);
        let cert_cutoff = encode_ts(pending_cert_cutoff);
        let window_cutoff = encode_ts(unenroll_window_cutoff);
        let mut tx = self.pool.begin().await.db(OP)?;
        let enrollment_sessions = sqlx::query(
            "DELETE FROM enrollment_sessions
             WHERE consumed_at IS NOT NULL OR expires_at <= ?",
        )
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();
        let enrollment_tokens = sqlx::query(
            "DELETE FROM enrollment_tokens
             WHERE consumed_at IS NOT NULL OR expires_at <= ?",
        )
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();

        let pending_ids: Vec<(Text,)> = sqlx::query_as(
            "SELECT id FROM issued_certificates
             WHERE kind = 'pending_device' AND retired_at IS NULL AND revoked_at IS NULL
               AND issued_at < ?",
        )
        .bind(&cert_cutoff)
        .fetch_all(&mut *tx)
        .await
        .db(OP)?;
        let mut pending_certificates = 0u64;
        for (id,) in &pending_ids {
            let updated = sqlx::query(
                "UPDATE issued_certificates SET retired_at = ?
                 WHERE id = ? AND kind = 'pending_device' AND retired_at IS NULL
                   AND revoked_at IS NULL AND issued_at < ?",
            )
            .bind(&now_text)
            .bind(id.as_str())
            .bind(&cert_cutoff)
            .execute(&mut *tx)
            .await
            .db(OP)?
            .rows_affected();
            pending_certificates += updated;
            if updated > 0 {
                sqlx::query(
                    "UPDATE devices SET pending_certificate_id = NULL WHERE pending_certificate_id = ?",
                )
                .bind(id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            }
        }

        let manifests = sqlx::query(
            "DELETE FROM android_manifests
             WHERE created_at < ?
               AND NOT EXISTS (
                   SELECT 1 FROM deployment_android da
                   WHERE da.tenant_id = android_manifests.tenant_id
                     AND da.manifest_token = android_manifests.token
               )
               AND NOT EXISTS (
                   SELECT 1 FROM devices d
                   WHERE d.tenant_id = android_manifests.tenant_id
                     AND d.manifest_token = android_manifests.token
               )",
        )
        .bind(&cert_cutoff)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();

        sqlx::query(
            "UPDATE devices SET state = 'unenroll_unconfirmed'
             WHERE state = 'unenrolling' AND unenroll_completed_at IS NULL
               AND (
                   (unenroll_acknowledged_at IS NOT NULL AND unenroll_acknowledged_at < ?)
                   OR (unenroll_delivered_at IS NOT NULL AND unenroll_delivered_at < ?)
                   OR (unenroll_requested_at IS NOT NULL AND unenroll_requested_at < ?)
               )",
        )
        .bind(&window_cutoff)
        .bind(&window_cutoff)
        .bind(&window_cutoff)
        .execute(&mut *tx)
        .await
        .db(OP)?;

        tx.commit().await.db(OP)?;
        Ok(CleanupCounts {
            enrollment_sessions,
            enrollment_tokens,
            pending_certificates,
            manifests,
        })
    }

    async fn session_get(&self, id: &SessionId) -> Result<Option<SessionRecord>, Error> {
        const OP: &str = "get session";
        let row = sqlx::query(
            "SELECT id, email, kind, principal, client_id, client_source, client_snapshot,
                    scopes, idp, passkey_challenge, created_at, expires_at, revoked_at
             FROM sessions WHERE id = ?",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| session_from_row(&row, OP)).transpose()
    }

    async fn access_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        const OP: &str = "find session for access token";
        let row: Option<(String, Vec<u8>)> =
            sqlx::query_as("SELECT session_id, secret_sha256 FROM api_tokens WHERE id = ?")
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let Some((session_id, stored)) = row else {
            return Ok(None);
        };
        if !constant_time_eq(&stored, secret_sha256) {
            return Ok(None);
        }
        let session_id = SessionId::parse(&session_id).db(OP)?;
        self.session_get(&session_id).await
    }

    async fn refresh_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        const OP: &str = "find session for refresh token";
        let row: Option<(String, Vec<u8>)> =
            sqlx::query_as("SELECT session_id, secret_sha256 FROM refresh_tokens WHERE id = ?")
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let Some((session_id, stored)) = row else {
            return Ok(None);
        };
        if !constant_time_eq(&stored, secret_sha256) {
            return Ok(None);
        }
        let session_id = SessionId::parse(&session_id).db(OP)?;
        self.session_get(&session_id).await
    }

    async fn session_revoke_by_id(&self, id: &SessionId, now: Timestamp) -> Result<bool, Error> {
        const OP: &str = "revoke session";
        let result =
            sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(encode_ts(now))
                .bind(id.as_str())
                .execute(&self.pool)
                .await
                .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn session_set_passkey_challenge(
        &self,
        id: &SessionId,
        challenge: Option<&str>,
    ) -> Result<bool, Error> {
        const OP: &str = "set passkey challenge";
        let result = sqlx::query(
            "UPDATE sessions SET passkey_challenge = ? WHERE id = ? AND revoked_at IS NULL",
        )
        .bind(challenge)
        .bind(id.as_str())
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn oauth_request_create(&self, request: NewOAuthRequest) -> Result<(), Error> {
        const OP: &str = "create oauth request";
        sqlx::query(
            "INSERT INTO oauth_requests
                (id, client_id, client_source, client_snapshot, redirect_uri, scopes,
                 pkce_challenge, state, device_code_hash, user_code, poll_interval,
                 status, expires_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
        )
        .bind(&request.id)
        .bind(&request.client_id)
        .bind(request.client_source.as_str())
        .bind(&request.client_snapshot)
        .bind(&request.redirect_uri)
        .bind(&request.scopes)
        .bind(&request.pkce_challenge)
        .bind(&request.state)
        .bind(request.device_code_hash.map(|hash| hash.to_vec()))
        .bind(&request.user_code)
        .bind(request.poll_interval)
        .bind(encode_ts(request.expires_at))
        .bind(encode_ts(request.created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn oauth_request_get(&self, id: &str) -> Result<Option<OAuthRequestRecord>, Error> {
        const OP: &str = "get oauth request";
        let row = sqlx::query(&format!(
            "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE id = ?"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| oauth_request_from_row(&row, OP)).transpose()
    }

    async fn oauth_request_find_by_user_code(
        &self,
        user_code: &str,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        const OP: &str = "find oauth request by user code";
        let row = sqlx::query(&format!(
            "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE user_code = ?"
        ))
        .bind(user_code)
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| oauth_request_from_row(&row, OP)).transpose()
    }

    async fn oauth_request_find_by_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        const OP: &str = "find oauth request by code";
        let row = sqlx::query(&format!(
            "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE code_hash = ?"
        ))
        .bind(hash.to_vec())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| oauth_request_from_row(&row, OP)).transpose()
    }

    async fn oauth_request_find_by_device_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        const OP: &str = "find oauth request by device code";
        let row = sqlx::query(&format!(
            "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE device_code_hash = ?"
        ))
        .bind(hash.to_vec())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| oauth_request_from_row(&row, OP)).transpose()
    }

    async fn oauth_request_approve(
        &self,
        id: &str,
        session_id: &SessionId,
        email: &Email,
        code_hash: Option<&[u8; 32]>,
        code_expires_at: Option<Timestamp>,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        const OP: &str = "approve oauth request";
        let status = if code_hash.is_some() {
            OAuthRequestStatus::CodeIssued
        } else {
            OAuthRequestStatus::Approved
        };
        let result = sqlx::query(
            "UPDATE oauth_requests
             SET status = ?, session_id = ?, approved_by = ?, approved_at = ?,
                 code_hash = ?, code_expires_at = ?
             WHERE id = ? AND status = 'pending' AND expires_at > ?",
        )
        .bind(status.as_str())
        .bind(session_id.as_str())
        .bind(email.as_str())
        .bind(encode_ts(now))
        .bind(code_hash.map(|hash| hash.to_vec()))
        .bind(code_expires_at.map(encode_ts))
        .bind(id)
        .bind(encode_ts(now))
        .execute(&self.pool)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            return Ok(None);
        }
        self.oauth_request_get(id).await
    }

    async fn oauth_request_deny(
        &self,
        id: &str,
        session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        const OP: &str = "deny oauth request";
        let result = sqlx::query(
            "UPDATE oauth_requests
             SET status = 'denied', session_id = ?, approved_at = ?
             WHERE id = ? AND status = 'pending' AND expires_at > ?",
        )
        .bind(session_id.as_str())
        .bind(encode_ts(now))
        .bind(id)
        .bind(encode_ts(now))
        .execute(&self.pool)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            return Ok(None);
        }
        self.oauth_request_get(id).await
    }

    async fn oauth_request_consume(
        &self,
        id: &str,
        issued_session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        const OP: &str = "consume oauth request";
        let result = sqlx::query(
            "UPDATE oauth_requests
             SET status = 'consumed', consumed_at = ?, issued_session_id = ?
             WHERE id = ? AND status IN ('approved', 'code_issued') AND consumed_at IS NULL",
        )
        .bind(encode_ts(now))
        .bind(issued_session_id.as_str())
        .bind(id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            return Ok(None);
        }
        self.oauth_request_get(id).await
    }

    async fn oauth_request_touch_poll(&self, id: &str, at: Timestamp) -> Result<(), Error> {
        const OP: &str = "update oauth poll time";
        sqlx::query("UPDATE oauth_requests SET last_polled_at = ? WHERE id = ?")
            .bind(encode_ts(at))
            .bind(id)
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(())
    }

    async fn oauth_client_create(&self, client: NewOAuthClient) -> Result<(), Error> {
        const OP: &str = "create oauth client";
        sqlx::query(
            "INSERT INTO oauth_clients
                (client_id, metadata, redirect_uris, registered_ip, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&client.client_id)
        .bind(&client.metadata)
        .bind(&client.redirect_uris)
        .bind(&client.registered_ip)
        .bind(encode_ts(client.created_at))
        .bind(encode_ts(client.created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn oauth_client_get(&self, client_id: &str) -> Result<Option<OAuthClientRecord>, Error> {
        const OP: &str = "get oauth client";
        let row = sqlx::query(
            "SELECT client_id, metadata, redirect_uris, registered_ip, created_at, updated_at
             FROM oauth_clients WHERE client_id = ?",
        )
        .bind(client_id)
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        let Some(row) = row else { return Ok(None) };
        use sqlx::Row as _;
        let created_at: String = row.try_get("created_at").db(OP)?;
        let updated_at: String = row.try_get("updated_at").db(OP)?;
        Ok(Some(OAuthClientRecord {
            client_id: row.try_get("client_id").db(OP)?,
            metadata: row.try_get("metadata").db(OP)?,
            redirect_uris: row.try_get("redirect_uris").db(OP)?,
            registered_ip: row.try_get("registered_ip").db(OP)?,
            created_at: decode_ts(&created_at, OP)?,
            updated_at: decode_ts(&updated_at, OP)?,
        }))
    }

    async fn oauth_client_count(&self) -> Result<u64, Error> {
        const OP: &str = "count oauth clients";
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM oauth_clients")
            .fetch_one(&self.pool)
            .await
            .db(OP)?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    async fn passkey_create(&self, passkey: NewPasskey) -> Result<(), Error> {
        const OP: &str = "create passkey";
        sqlx::query(
            "INSERT INTO passkeys
                (credential_id, email, public_key, sign_count, transports, aaguid, name,
                 created_at, last_used_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL)",
        )
        .bind(&passkey.credential_id)
        .bind(passkey.email.as_str())
        .bind(&passkey.public_key)
        .bind(i64::try_from(passkey.sign_count).unwrap_or(0))
        .bind(&passkey.transports)
        .bind(&passkey.aaguid)
        .bind(&passkey.name)
        .bind(encode_ts(passkey.created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn passkey_list_for(&self, email: &Email) -> Result<Vec<PasskeyRecord>, Error> {
        const OP: &str = "list passkeys";
        let rows = sqlx::query(
            "SELECT credential_id, email, public_key, sign_count, transports, aaguid, name,
                    created_at, last_used_at
             FROM passkeys WHERE email = ? ORDER BY created_at",
        )
        .bind(email.as_str())
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.iter().map(|row| passkey_from_row(row, OP)).collect()
    }

    async fn passkey_get(&self, credential_id: &str) -> Result<Option<PasskeyRecord>, Error> {
        const OP: &str = "get passkey";
        let row = sqlx::query(
            "SELECT credential_id, email, public_key, sign_count, transports, aaguid, name,
                    created_at, last_used_at
             FROM passkeys WHERE credential_id = ?",
        )
        .bind(credential_id)
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.as_ref()
            .map(|row| passkey_from_row(row, OP))
            .transpose()
    }

    async fn passkey_update_use(
        &self,
        credential_id: &str,
        sign_count: u64,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "update passkey use";
        let result = sqlx::query(
            "UPDATE passkeys SET sign_count = ?, last_used_at = ? WHERE credential_id = ?",
        )
        .bind(i64::try_from(sign_count).unwrap_or(0))
        .bind(encode_ts(now))
        .bind(credential_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn passkey_delete(&self, email: &Email, credential_id: &str) -> Result<bool, Error> {
        const OP: &str = "delete passkey";
        let result = sqlx::query("DELETE FROM passkeys WHERE email = ? AND credential_id = ?")
            .bind(email.as_str())
            .bind(credential_id)
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(result.rows_affected() > 0)
    }
}

const OAUTH_REQUEST_COLUMNS: &str = "id, client_id, client_source, client_snapshot, redirect_uri, scopes, pkce_challenge, state, session_id, approved_by, status, code_hash, code_expires_at, device_code_hash, user_code, poll_interval, last_polled_at, issued_session_id, expires_at, created_at, approved_at, consumed_at";

fn oauth_request_from_row(row: &MySqlRow, op: &'static str) -> Result<OAuthRequestRecord, Error> {
    use sqlx::Row as _;
    let status: String = row.try_get("status").db(op)?;
    let source: String = row.try_get("client_source").db(op)?;
    let session_id: Option<String> = row.try_get("session_id").db(op)?;
    let approved_by: Option<String> = row.try_get("approved_by").db(op)?;
    let expires_at: String = row.try_get("expires_at").db(op)?;
    let created_at: String = row.try_get("created_at").db(op)?;
    let approved_at: Option<String> = row.try_get("approved_at").db(op)?;
    let consumed_at: Option<String> = row.try_get("consumed_at").db(op)?;
    let code_expires_at: Option<String> = row.try_get("code_expires_at").db(op)?;
    let last_polled_at: Option<String> = row.try_get("last_polled_at").db(op)?;
    let issued_session_id: Option<String> = row.try_get("issued_session_id").db(op)?;
    Ok(OAuthRequestRecord {
        id: row.try_get("id").db(op)?,
        client_id: row.try_get("client_id").db(op)?,
        client_source: OAuthClientSource::parse(&source)
            .ok_or_else(|| data_error(op, format!("invalid client source '{source}'")))?,
        client_snapshot: row.try_get("client_snapshot").db(op)?,
        redirect_uri: row.try_get("redirect_uri").db(op)?,
        scopes: row.try_get("scopes").db(op)?,
        pkce_challenge: row.try_get("pkce_challenge").db(op)?,
        state: row.try_get("state").db(op)?,
        session_id: session_id
            .map(|id| SessionId::parse(id).db(op))
            .transpose()?,
        approved_by: approved_by
            .map(|email| decode_email(&email, op))
            .transpose()?,
        status: OAuthRequestStatus::parse(&status)
            .ok_or_else(|| data_error(op, format!("invalid oauth status '{status}'")))?,
        code_hash: row.try_get("code_hash").db(op)?,
        code_expires_at: code_expires_at.map(|ts| decode_ts(&ts, op)).transpose()?,
        device_code_hash: row.try_get("device_code_hash").db(op)?,
        user_code: row.try_get("user_code").db(op)?,
        poll_interval: row.try_get("poll_interval").db(op)?,
        last_polled_at: last_polled_at.map(|ts| decode_ts(&ts, op)).transpose()?,
        issued_session_id: issued_session_id
            .map(|id| SessionId::parse(id).db(op))
            .transpose()?,
        expires_at: decode_ts(&expires_at, op)?,
        created_at: decode_ts(&created_at, op)?,
        approved_at: approved_at.map(|ts| decode_ts(&ts, op)).transpose()?,
        consumed_at: consumed_at.map(|ts| decode_ts(&ts, op)).transpose()?,
    })
}

fn session_from_row(row: &MySqlRow, op: &'static str) -> Result<SessionRecord, Error> {
    use sqlx::Row as _;
    let kind: String = row.try_get("kind").db(op)?;
    let principal: String = row.try_get("principal").db(op)?;
    let client_source: String = row.try_get("client_source").db(op)?;
    let created_at: String = row.try_get("created_at").db(op)?;
    let expires_at: String = row.try_get("expires_at").db(op)?;
    let revoked_at: Option<String> = row.try_get("revoked_at").db(op)?;
    Ok(SessionRecord {
        id: SessionId::parse(row.try_get::<String, _>("id").db(op)?).db(op)?,
        email: decode_email(&row.try_get::<String, _>("email").db(op)?, op)?,
        kind: SessionKind::parse(&kind)
            .ok_or_else(|| data_error(op, format!("invalid session kind '{kind}'")))?,
        principal: SessionPrincipal::parse(&principal)
            .ok_or_else(|| data_error(op, format!("invalid principal '{principal}'")))?,
        client_id: row.try_get("client_id").db(op)?,
        client_source: OAuthClientSource::parse(&client_source)
            .ok_or_else(|| data_error(op, format!("invalid client source '{client_source}'")))?,
        client_snapshot: row.try_get("client_snapshot").db(op)?,
        scopes: row.try_get("scopes").db(op)?,
        idp: row.try_get("idp").db(op)?,
        passkey_challenge: row.try_get("passkey_challenge").db(op)?,
        created_at: decode_ts(&created_at, op)?,
        expires_at: decode_ts(&expires_at, op)?,
        revoked_at: revoked_at.map(|ts| decode_ts(&ts, op)).transpose()?,
    })
}

fn passkey_from_row(row: &MySqlRow, op: &'static str) -> Result<PasskeyRecord, Error> {
    use sqlx::Row as _;
    let email: String = row.try_get("email").db(op)?;
    let sign_count: i64 = row.try_get("sign_count").db(op)?;
    let created_at: String = row.try_get("created_at").db(op)?;
    let last_used_at: Option<String> = row.try_get("last_used_at").db(op)?;
    Ok(PasskeyRecord {
        credential_id: row.try_get("credential_id").db(op)?,
        email: decode_email(&email, op)?,
        public_key: row.try_get("public_key").db(op)?,
        sign_count: u64::try_from(sign_count).unwrap_or(0),
        transports: row.try_get("transports").db(op)?,
        aaguid: row.try_get("aaguid").db(op)?,
        name: row.try_get("name").db(op)?,
        created_at: decode_ts(&created_at, op)?,
        last_used_at: last_used_at.map(|ts| decode_ts(&ts, op)).transpose()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn conformance() {
        let Ok(url) = std::env::var("MATTRAX_TEST_MYSQL_URL") else {
            return;
        };
        let depot = MysqlDepot::connect(&url)
            .await
            .expect("connect mysql depot");
        mttx_depot::conformance::run(&depot).await;
    }
}
