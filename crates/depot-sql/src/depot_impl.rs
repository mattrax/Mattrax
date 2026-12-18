//! Shared SQL depot implementation for tenants, auth, deployments and devices.

use std::collections::{BTreeSet, HashMap, HashSet};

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
    NewIssuedCertificate, PkiStateRecord, WakeRow,
};
use mttx_depot::apple::{
    AppleApnsImport, AppleApnsRequestRecord, AppleAuthenticateInput, AppleCaRecord,
    AppleCommandRecord, AppleDeviceFilter, AppleDevicePage, AppleDeviceRecord, AppleDeviceState,
    AppleEnrollmentRecord, AppleIssuedCertificateRecord, AppleScepChallengeRecord,
    AppleTokenUpdateInput, AppleUserChannelRecord, NewAppleApnsRequest, NewAppleCa,
    NewAppleCommand, NewAppleEnrollment, NewAppleIssuedCertificate, NewAppleScepChallenge,
    NewAppleUserChannel,
};
use mttx_depot::{
    Caller, DeploymentApprove, DeploymentCreate, DeploymentPage, DeploymentPromote, Depot,
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionRecord, DeviceDeleteOutcome,
    DevicePlatform, Error, LoginVerify, NewDeployment, NewDeviceAction, NewLogin, NewSession,
    NewTenant, NextSessionTokens, Page, RefreshProof, SessionRecord, SessionRefresh, TenantCreate,
    TenantDelete, TenantRestore,
};
use mttx_domain::{
    Actor, Deployment, DeploymentDetail, DeploymentStatus, DeploymentVersion, Email, Envelope,
    FileInfo, Issue, LoginId, NewOAuthClient, NewOAuthRequest, NewPasskey, OAuthClientRecord,
    OAuthClientSource, OAuthRequestRecord, OAuthRequestStatus, PasskeyRecord, SecretInfo,
    SecretName, SecretRef, SecretVersionInfo, SessionId, SessionKind, SessionPrincipal, Sha256,
    Tenant, TenantId, Timestamp, TokenId, TokenInfo,
};
use sqlx::{Database, Pool};

use crate::{
    DbResult, RowsAffected, SqlDatabase, SqlDepot, SqlRow, Text, data_error, decode_ts, encode_ts,
    opt_ts,
};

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
    Option<Text>,
);
fn row_text<'r>(
    row: &'r impl SqlRow,
    index: usize,
    operation: &'static str,
) -> Result<&'r str, Error> {
    row.text(index).db(operation)
}
fn row_opt_text<'r>(
    row: &'r impl SqlRow,
    index: usize,
    operation: &'static str,
) -> Result<Option<&'r str>, Error> {
    row.opt_text(index).db(operation)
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
const DEVICE_COLUMNS: &str = "id, tenant_id, mode, state, facts, manifest_token, last_status_token, statuses, last_error, current_certificate_id, pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at, last_check_in_at, created_at";
const DEVICE_ACTION_COLUMNS: &str = "id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error";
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
        WakeReason::Unenrolled => "unenrolled",
    }
}
fn decode_wake_reason(value: &str, operation: &'static str) -> Result<WakeReason, Error> {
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
fn decode_optional_mode(
    value: Option<Text>,
    operation: &'static str,
) -> Result<Option<ManagementMode>, Error> {
    match value {
        Some(value) => Ok(Some(decode_mode(&value, operation)?)),
        None => Ok(None),
    }
}
fn device_from_row(row: &impl SqlRow, operation: &'static str) -> Result<DeviceRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let mode = row_text(row, 2, operation)?;
    let state = row_text(row, 3, operation)?;
    let facts = row_text(row, 4, operation)?;
    let manifest_token = row_opt_text(row, 5, operation)?;
    let last_status_token = row_opt_text(row, 6, operation)?;
    let statuses = row_text(row, 7, operation)?;
    let last_error = row_opt_text(row, 8, operation)?;
    let current_certificate_id = row_opt_text(row, 9, operation)?;
    let pending_certificate_id = row_opt_text(row, 10, operation)?;
    let csr_public_key_sha256 = row_opt_text(row, 11, operation)?;
    let approved_by = row_opt_text(row, 12, operation)?;
    let enrolled_at = row_text(row, 13, operation)?;
    let last_check_in_at = row_opt_text(row, 14, operation)?;
    let created_at = row_text(row, 15, operation)?;
    Ok(DeviceRecord {
        id: DeviceId::new(id.to_owned()),
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        mode: decode_mode(mode, operation)?,
        state: decode_device_state(state, operation)?,
        facts: serde_json::from_str(facts).db(operation)?,
        manifest_token: manifest_token
            .map(|value| decode_sha256(value, operation))
            .transpose()?,
        last_status_token: last_status_token
            .map(|value| decode_sha256(value, operation))
            .transpose()?,
        statuses: serde_json::from_str(statuses).db(operation)?,
        last_error: last_error.map(str::to_owned),
        current_certificate_id: current_certificate_id.map(|id| CertificateId::new(id.to_owned())),
        pending_certificate_id: pending_certificate_id.map(|id| CertificateId::new(id.to_owned())),
        csr_public_key_sha256: csr_public_key_sha256.map(str::to_owned),
        approved_by: approved_by
            .map(|email| decode_email(email, operation))
            .transpose()?,
        enrolled_at: decode_ts(enrolled_at, operation)?,
        last_check_in_at: opt_ts(last_check_in_at, operation)?,
        created_at: decode_ts(created_at, operation)?,
    })
}
fn decode_device_platform(value: &str, operation: &'static str) -> Result<DevicePlatform, Error> {
    DevicePlatform::parse(value)
        .ok_or_else(|| data_error(operation, format!("invalid device platform '{value}'")))
}
fn device_action_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<DeviceActionRecord, Error> {
    let id = row_text(row, 0, operation)?.to_owned();
    let tenant_id = row_text(row, 1, operation)?;
    let device_id = row_text(row, 2, operation)?.to_owned();
    let platform = decode_device_platform(row_text(row, 3, operation)?, operation)?;
    let action_type = row_text(row, 4, operation)?.to_owned();
    let parameters = row_text(row, 5, operation)?.to_owned();
    let encrypted_secret = row_opt_text(row, 6, operation)?.map(str::to_owned);
    let requested_at = row_text(row, 7, operation)?;
    let requested_by = decode_actor(row_text(row, 8, operation)?, operation)?;
    let delivered_at = row_opt_text(row, 9, operation)?;
    let acknowledged_at = row_opt_text(row, 10, operation)?;
    let completed_at = row_opt_text(row, 11, operation)?;
    let cancelled_at = row_opt_text(row, 12, operation)?;
    let failed_at = row_opt_text(row, 13, operation)?;
    let error = row_opt_text(row, 14, operation)?.map(str::to_owned);
    Ok(DeviceActionRecord {
        id,
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        device_id,
        platform,
        action_type,
        parameters,
        encrypted_secret,
        requested_at: decode_ts(requested_at, operation)?,
        requested_by,
        delivered_at: opt_ts(delivered_at, operation)?,
        acknowledged_at: opt_ts(acknowledged_at, operation)?,
        completed_at: opt_ts(completed_at, operation)?,
        cancelled_at: opt_ts(cancelled_at, operation)?,
        failed_at: opt_ts(failed_at, operation)?,
        error,
    })
}
async fn load_device_action<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    device_id: &str,
    id: &str,
    operation: &'static str,
) -> Result<Option<DeviceActionRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!(
        "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
         WHERE tenant_id = ? AND device_id = ? AND id = ?"
    );
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(device_id)
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| device_action_from_row(row, operation))
        .transpose()
}
fn certificate_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<IssuedCertificateRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let device_id = row_opt_text(row, 2, operation)?;
    let serial = row_text(row, 3, operation)?;
    let issuer_id = row_text(row, 4, operation)?;
    let kind = row_text(row, 5, operation)?;
    let certificate_chain_pem = row_text(row, 6, operation)?;
    let csr_public_key_sha256 = row_opt_text(row, 7, operation)?;
    let issued_at = row_text(row, 8, operation)?;
    let expires_at = row_text(row, 9, operation)?;
    let activated_at = row_opt_text(row, 10, operation)?;
    let retired_at = row_opt_text(row, 11, operation)?;
    let revoked_at = row_opt_text(row, 12, operation)?;
    Ok(IssuedCertificateRecord {
        id: CertificateId::new(id.to_owned()),
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        device_id: device_id.map(|id| DeviceId::new(id.to_owned())),
        serial: serial.to_owned(),
        issuer_id: issuer_id.to_owned(),
        kind: decode_certificate_kind(kind, operation)?,
        certificate_chain_pem: certificate_chain_pem.to_owned(),
        csr_public_key_sha256: csr_public_key_sha256.map(str::to_owned),
        issued_at: decode_ts(issued_at, operation)?,
        expires_at: decode_ts(expires_at, operation)?,
        activated_at: opt_ts(activated_at, operation)?,
        retired_at: opt_ts(retired_at, operation)?,
        revoked_at: opt_ts(revoked_at, operation)?,
    })
}
fn enrollment_session_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<EnrollmentSessionRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let mode = row_text(row, 2, operation)?;
    let csr_public_key_sha256 = row_text(row, 3, operation)?;
    let pkce_challenge = row_text(row, 4, operation)?;
    let state = row_text(row, 5, operation)?;
    let token_sha256 = row.opt_bytes(6).db(operation)?;
    let email = row_opt_text(row, 7, operation)?;
    let code_sha256 = row.opt_bytes(8).db(operation)?;
    let approver = row_opt_text(row, 9, operation)?;
    let expires_at = row_text(row, 10, operation)?;
    let approved_at = row_opt_text(row, 11, operation)?;
    let consumed_at = row_opt_text(row, 12, operation)?;
    let device_id = row_opt_text(row, 13, operation)?;
    let certificate_id = row_opt_text(row, 14, operation)?;
    let created_at = row_text(row, 15, operation)?;
    Ok(EnrollmentSessionRecord {
        id: EnrollmentSessionId::new(id.to_owned()),
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        mode: decode_mode(mode, operation)?,
        csr_public_key_sha256: csr_public_key_sha256.to_owned(),
        pkce_challenge: pkce_challenge.to_owned(),
        state: state.to_owned(),
        token_sha256,
        email: email
            .map(|email| decode_email(email, operation))
            .transpose()?,
        code_sha256,
        approver: approver
            .map(|email| decode_email(email, operation))
            .transpose()?,
        expires_at: decode_ts(expires_at, operation)?,
        approved_at: opt_ts(approved_at, operation)?,
        consumed_at: opt_ts(consumed_at, operation)?,
        device_id: device_id.map(|id| DeviceId::new(id.to_owned())),
        certificate_id: certificate_id.map(|id| CertificateId::new(id.to_owned())),
        created_at: decode_ts(created_at, operation)?,
    })
}
async fn load_device<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    id: &DeviceId,
    operation: &'static str,
) -> Result<Option<DeviceRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ? AND id = ?");
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| device_from_row(row, operation))
        .transpose()
}
async fn load_certificate<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    id: &CertificateId,
    operation: &'static str,
) -> Result<Option<IssuedCertificateRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!(
        "SELECT {CERTIFICATE_COLUMNS} FROM issued_certificates WHERE tenant_id = ? AND id = ?"
    );
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| certificate_from_row(row, operation))
        .transpose()
}
async fn load_session<'e, D: SqlDatabase, E>(
    executor: E,
    id: &EnrollmentSessionId,
    operation: &'static str,
) -> Result<Option<EnrollmentSessionRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    load_session_sql::<D, _>(executor, id, "", operation).await
}
async fn lock_session<'e, D: SqlDatabase, E>(
    executor: E,
    id: &EnrollmentSessionId,
    operation: &'static str,
) -> Result<Option<EnrollmentSessionRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    load_session_sql::<D, _>(executor, id, D::lock_clause(), operation).await
}
async fn load_session_sql<'e, D: SqlDatabase, E>(
    executor: E,
    id: &EnrollmentSessionId,
    lock: &str,
    operation: &'static str,
) -> Result<Option<EnrollmentSessionRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!("SELECT {SESSION_COLUMNS} FROM enrollment_sessions WHERE id = ?{lock}");
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| enrollment_session_from_row(row, operation))
        .transpose()
}
type EnrollmentTokenRow = (Vec<u8>, Text, Option<Text>, Text, Option<Text>, Text);
async fn load_token<'e, D: SqlDatabase, E>(
    executor: E,
    token_sha256: &[u8; 32],
    operation: &'static str,
) -> Result<Option<EnrollmentTokenRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let row: Option<EnrollmentTokenRow> = crate::query_as::<D, _>(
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
async fn insert_device<'e, D: SqlDatabase, E>(
    executor: E,
    device: &DeviceRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let facts = serde_json::to_string(&device.facts).db(operation)?;
    let statuses = serde_json::to_string(&device.statuses).db(operation)?;
    crate::query::<D>(
        "INSERT INTO devices
            (id, tenant_id, mode, state, facts, manifest_token,
             last_status_token, statuses, last_error, current_certificate_id,
             pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at,
             last_check_in_at, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(device.id.as_str())
    .bind(device.tenant_id.as_str())
    .bind(device.mode.as_str())
    .bind(device.state.as_str())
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
    .bind(encode_ts(device.created_at))
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}
async fn write_device_mutable<'e, D: SqlDatabase, E>(
    executor: E,
    device: &DeviceRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let facts = serde_json::to_string(&device.facts).db(operation)?;
    let statuses = serde_json::to_string(&device.statuses).db(operation)?;
    crate::query::<D>(
        "UPDATE devices SET
            state = ?, facts = ?, manifest_token = ?,
            last_status_token = ?, statuses = ?, last_error = ?,
            current_certificate_id = ?, pending_certificate_id = ?, last_check_in_at = ?
         WHERE tenant_id = ? AND id = ?",
    )
    .bind(device.state.as_str())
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
    .bind(device.tenant_id.as_str())
    .bind(device.id.as_str())
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}
async fn insert_certificate<'e, D: SqlDatabase, E>(
    executor: E,
    certificate: &IssuedCertificateRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    crate::query::<D>(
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
async fn insert_wake_row<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    device: &DeviceId,
    reason: WakeReason,
    now: Timestamp,
    operation: &'static str,
) -> Result<(), Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    crate::query::<D>(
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
fn encode_warnings(warnings: &[Issue], operation: &'static str) -> Result<String, Error> {
    serde_json::to_string(warnings).db(operation)
}
fn decode_warnings(raw: Option<Text>, operation: &'static str) -> Result<Vec<Issue>, Error> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    if raw.as_str().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(raw.as_str()).db(operation)
}
fn stale_base_warning(base: Option<DeploymentVersion>, active: Option<DeploymentVersion>) -> Issue {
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
fn deployment_from_row(
    row: DeploymentRow,
    active_version: Option<DeploymentVersion>,
    operation: &'static str,
) -> Result<Deployment, Error> {
    let (
        version,
        status,
        base,
        message,
        created_at,
        created_by,
        approved_at,
        approved_by,
        warnings,
    ) = row;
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
        warnings: decode_warnings(warnings, operation)?,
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
    let mut out = String::with_capacity(count * 3);
    for index in 0..count {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('?');
    }
    out
}
fn row_placeholders(rows: usize, columns: usize) -> String {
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
const APPLE_DEVICE_COLUMNS: &str = "id, tenant_id, udid, enrollment_id, serial_number, device_name, model, model_identifier, product_name, os_version, build_version, state, certificate_id, topic, push_token, push_magic, unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at, unenrolled_at, created_at, supervised";
const APPLE_USER_CHANNEL_COLUMNS: &str = "tenant_id, device_id, user_id, enrollment_id, user_short_name, user_long_name, topic, push_token, push_magic, configured, updated_at, created_at";
const APPLE_ENROLLMENT_COLUMNS: &str =
    "id, tenant_id, token_sha256, expires_at, max_devices, created_at";
const APPLE_SCEP_COLUMNS: &str =
    "challenge_sha256, tenant_id, enrollment_id, expires_at, consumed_at, created_at";
const APPLE_CA_COLUMNS: &str = "tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at, not_after, retired_at, is_current";
const APPLE_CERTIFICATE_COLUMNS: &str = "id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem, issued_at, expires_at, revoked_at";
const APPLE_COMMAND_COLUMNS: &str = "id, tenant_id, device_id, user_id, command_type, payload, state, created_at, delivered_at, acknowledged_at, result";
const APPLE_APNS_COLUMNS: &str = "id, tenant_id, apple_id, encrypted_key, csr_der, link_id, poll_token, verification_url, state, plist, certificate_pem, topic, fingerprint, not_before, not_after, created_by, imported_by, created_at, updated_at, completed_at";
fn decode_apple_device_state(
    value: &str,
    operation: &'static str,
) -> Result<AppleDeviceState, Error> {
    AppleDeviceState::parse(value)
        .ok_or_else(|| data_error(operation, format!("invalid Apple device state '{value}'")))
}
fn decode_u32(value: i64, operation: &'static str) -> Result<u32, Error> {
    u32::try_from(value)
        .map_err(|_| data_error(operation, format!("invalid unsigned integer {value}")))
}
fn opt_u32(value: Option<i64>, operation: &'static str) -> Result<Option<u32>, Error> {
    match value {
        Some(value) => Ok(Some(decode_u32(value, operation)?)),
        None => Ok(None),
    }
}
fn apple_device_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<AppleDeviceRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let udid = row_text(row, 2, operation)?;
    let enrollment_id = row_opt_text(row, 3, operation)?;
    let serial_number = row_opt_text(row, 4, operation)?;
    let device_name = row_opt_text(row, 5, operation)?;
    let model = row_opt_text(row, 6, operation)?;
    let model_identifier = row_opt_text(row, 7, operation)?;
    let product_name = row_opt_text(row, 8, operation)?;
    let os_version = row_opt_text(row, 9, operation)?;
    let build_version = row_opt_text(row, 10, operation)?;
    let state = row_text(row, 11, operation)?;
    let certificate_id = row_opt_text(row, 12, operation)?;
    let topic = row_opt_text(row, 13, operation)?;
    let push_token = row.opt_bytes(14).db(operation)?;
    let push_magic = row_opt_text(row, 15, operation)?;
    let unlock_token = row.opt_bytes(16).db(operation)?;
    let bootstrap_token = row.opt_bytes(17).db(operation)?;
    let facts = row_text(row, 18, operation)?;
    let manifest_token = row_opt_text(row, 19, operation)?;
    let last_check_in_at = row_opt_text(row, 20, operation)?;
    let enrolled_at = row_opt_text(row, 21, operation)?;
    let unenrolled_at = row_opt_text(row, 22, operation)?;
    let created_at = row_text(row, 23, operation)?;
    let supervised = row.opt_int(24).db(operation)?;
    Ok(AppleDeviceRecord {
        id: id.to_owned(),
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        udid: udid.to_owned(),
        enrollment_id: enrollment_id.map(str::to_owned),
        serial_number: serial_number.map(str::to_owned),
        device_name: device_name.map(str::to_owned),
        model: model.map(str::to_owned),
        model_identifier: model_identifier.map(str::to_owned),
        product_name: product_name.map(str::to_owned),
        os_version: os_version.map(str::to_owned),
        build_version: build_version.map(str::to_owned),
        supervised: supervised.map(|value| value != 0),
        state: decode_apple_device_state(state, operation)?,
        certificate_id: certificate_id.map(str::to_owned),
        topic: topic.map(str::to_owned),
        push_token,
        push_magic: push_magic.map(str::to_owned),
        unlock_token,
        bootstrap_token,
        facts: facts.to_owned(),
        manifest_token: manifest_token
            .map(|value| decode_sha256(value, operation))
            .transpose()?,
        last_check_in_at: opt_ts(last_check_in_at, operation)?,
        enrolled_at: opt_ts(enrolled_at, operation)?,
        unenrolled_at: opt_ts(unenrolled_at, operation)?,
        created_at: decode_ts(created_at, operation)?,
    })
}
fn apple_user_channel_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<AppleUserChannelRecord, Error> {
    let tenant_id = row_text(row, 0, operation)?;
    let device_id = row_text(row, 1, operation)?;
    let user_id = row_text(row, 2, operation)?;
    let enrollment_id = row_opt_text(row, 3, operation)?;
    let user_short_name = row_opt_text(row, 4, operation)?;
    let user_long_name = row_opt_text(row, 5, operation)?;
    let topic = row_opt_text(row, 6, operation)?;
    let push_token = row.opt_bytes(7).db(operation)?;
    let push_magic = row_opt_text(row, 8, operation)?;
    let configured = row.int(9).db(operation)?;
    let updated_at = row_text(row, 10, operation)?;
    let created_at = row_text(row, 11, operation)?;
    Ok(AppleUserChannelRecord {
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        device_id: device_id.to_owned(),
        user_id: user_id.to_owned(),
        enrollment_id: enrollment_id.map(str::to_owned),
        user_short_name: user_short_name.map(str::to_owned),
        user_long_name: user_long_name.map(str::to_owned),
        topic: topic.map(str::to_owned),
        push_token,
        push_magic: push_magic.map(str::to_owned),
        configured: configured != 0,
        updated_at: decode_ts(updated_at, operation)?,
        created_at: decode_ts(created_at, operation)?,
    })
}
fn apple_enrollment_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<AppleEnrollmentRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let token_sha256 = row.bytes(2).db(operation)?;
    let expires_at = row_text(row, 3, operation)?;
    let max_devices = row.opt_int(4).db(operation)?;
    let created_at = row_text(row, 5, operation)?;
    Ok(AppleEnrollmentRecord {
        id: id.to_owned(),
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        token_sha256,
        expires_at: decode_ts(expires_at, operation)?,
        max_devices: opt_u32(max_devices, operation)?,
        created_at: decode_ts(created_at, operation)?,
    })
}
fn apple_scep_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<AppleScepChallengeRecord, Error> {
    let challenge_sha256 = row.bytes(0).db(operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let enrollment_id = row_text(row, 2, operation)?;
    let expires_at = row_text(row, 3, operation)?;
    let consumed_at = row_opt_text(row, 4, operation)?;
    let created_at = row_text(row, 5, operation)?;
    Ok(AppleScepChallengeRecord {
        challenge_sha256,
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        enrollment_id: enrollment_id.to_owned(),
        expires_at: decode_ts(expires_at, operation)?,
        consumed_at: opt_ts(consumed_at, operation)?,
        created_at: decode_ts(created_at, operation)?,
    })
}
fn apple_ca_from_row(row: &impl SqlRow, operation: &'static str) -> Result<AppleCaRecord, Error> {
    let tenant_id = row_text(row, 0, operation)?;
    let issuer_id = row_text(row, 1, operation)?;
    let generation = row.int(2).db(operation)?;
    let cert_pem = row_text(row, 3, operation)?;
    let key_storage_key = row_text(row, 4, operation)?;
    let created_at = row_text(row, 5, operation)?;
    let not_after = row_text(row, 6, operation)?;
    let retired_at = row_opt_text(row, 7, operation)?;
    let is_current = row.int(8).db(operation)?;
    Ok(AppleCaRecord {
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        issuer_id: issuer_id.to_owned(),
        generation: decode_u32(generation, operation)?,
        cert_pem: cert_pem.to_owned(),
        key_storage_key: key_storage_key.to_owned(),
        created_at: decode_ts(created_at, operation)?,
        not_after: decode_ts(not_after, operation)?,
        retired_at: opt_ts(retired_at, operation)?,
        is_current: is_current != 0,
    })
}
fn apple_certificate_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<AppleIssuedCertificateRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let device_id = row_opt_text(row, 2, operation)?;
    let serial = row_text(row, 3, operation)?;
    let issuer_id = row_text(row, 4, operation)?;
    let certificate_chain_pem = row_text(row, 5, operation)?;
    let issued_at = row_text(row, 6, operation)?;
    let expires_at = row_text(row, 7, operation)?;
    let revoked_at = row_opt_text(row, 8, operation)?;
    Ok(AppleIssuedCertificateRecord {
        id: id.to_owned(),
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        device_id: device_id.map(str::to_owned),
        serial: serial.to_owned(),
        issuer_id: issuer_id.to_owned(),
        certificate_chain_pem: certificate_chain_pem.to_owned(),
        issued_at: decode_ts(issued_at, operation)?,
        expires_at: decode_ts(expires_at, operation)?,
        revoked_at: opt_ts(revoked_at, operation)?,
    })
}
fn apple_command_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<AppleCommandRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let device_id = row_text(row, 2, operation)?;
    let user_id = row_opt_text(row, 3, operation)?;
    let command_type = row_text(row, 4, operation)?;
    let payload = row_text(row, 5, operation)?;
    let state = row_text(row, 6, operation)?;
    let created_at = row_text(row, 7, operation)?;
    let delivered_at = row_opt_text(row, 8, operation)?;
    let acknowledged_at = row_opt_text(row, 9, operation)?;
    let result = row_opt_text(row, 10, operation)?;
    Ok(AppleCommandRecord {
        id: id.to_owned(),
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        device_id: device_id.to_owned(),
        user_id: user_id.map(str::to_owned),
        command_type: command_type.to_owned(),
        payload: payload.to_owned(),
        state: state.to_owned(),
        created_at: decode_ts(created_at, operation)?,
        delivered_at: opt_ts(delivered_at, operation)?,
        acknowledged_at: opt_ts(acknowledged_at, operation)?,
        result: result.map(str::to_owned),
    })
}
fn apple_apns_request_from_row(
    row: &impl SqlRow,
    operation: &'static str,
) -> Result<AppleApnsRequestRecord, Error> {
    let opt_text = |index| -> Result<Option<String>, Error> {
        Ok(row_opt_text(row, index, operation)?.map(str::to_owned))
    };
    let csr_der = row.opt_bytes(4).db(operation)?;
    let plist = row.opt_bytes(9).db(operation)?;
    Ok(AppleApnsRequestRecord {
        id: row_text(row, 0, operation)?.to_owned(),
        tenant_id: TenantId::parse(row_text(row, 1, operation)?).db(operation)?,
        apple_id: row_text(row, 2, operation)?.to_owned(),
        encrypted_key: row_text(row, 3, operation)?.to_owned(),
        csr_der,
        link_id: opt_text(5)?,
        poll_token: opt_text(6)?,
        verification_url: opt_text(7)?,
        state: row_text(row, 8, operation)?.to_owned(),
        plist,
        certificate_pem: opt_text(10)?,
        topic: opt_text(11)?,
        fingerprint: opt_text(12)?,
        not_before: opt_ts(row_opt_text(row, 13, operation)?, operation)?,
        not_after: opt_ts(row_opt_text(row, 14, operation)?, operation)?,
        created_by: decode_actor(row_text(row, 15, operation)?, operation)?,
        imported_by: row_opt_text(row, 16, operation)?
            .map(|value| decode_actor(value, operation))
            .transpose()?,
        created_at: decode_ts(row_text(row, 17, operation)?, operation)?,
        updated_at: decode_ts(row_text(row, 18, operation)?, operation)?,
        completed_at: opt_ts(row_opt_text(row, 19, operation)?, operation)?,
    })
}
async fn load_apple_device<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleDeviceRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql =
        format!("SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE tenant_id = ? AND id = ?");
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_device_from_row(row, operation))
        .transpose()
}
async fn load_apple_device_by_udid<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    udid: &str,
    operation: &'static str,
) -> Result<Option<AppleDeviceRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!(
        "SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE tenant_id = ? AND udid = ?"
    );
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(udid)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_device_from_row(row, operation))
        .transpose()
}
async fn load_apple_user_channel<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    device_id: &str,
    user_id: &str,
    operation: &'static str,
) -> Result<Option<AppleUserChannelRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!(
        "SELECT {APPLE_USER_CHANNEL_COLUMNS} FROM apple_user_channels
         WHERE tenant_id = ? AND device_id = ? AND user_id = ?"
    );
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(device_id)
        .bind(user_id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_user_channel_from_row(row, operation))
        .transpose()
}
async fn load_apple_certificate<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleIssuedCertificateRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!(
        "SELECT {APPLE_CERTIFICATE_COLUMNS} FROM apple_issued_certificates
         WHERE tenant_id = ? AND id = ?"
    );
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_certificate_from_row(row, operation))
        .transpose()
}
async fn load_apple_command<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleCommandRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!(
        "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands WHERE tenant_id = ? AND id = ?"
    );
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_command_from_row(row, operation))
        .transpose()
}
async fn load_apple_apns_request<'e, D: SqlDatabase, E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleApnsRequestRecord>, Error>
where
    E: sqlx::Executor<'e, Database = D::Db>,
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    let sql = format!(
        "SELECT {APPLE_APNS_COLUMNS} FROM apple_apns_requests WHERE tenant_id = ? AND id = ?"
    );
    let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_apns_request_from_row(row, operation))
        .transpose()
}

#[async_trait]
impl<D: SqlDatabase> Depot for SqlDepot<D>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    fn kind(&self) -> &'static str {
        "mysql"
    }

    async fn health(&self) -> Result<(), Error> {
        const OP: &str = "check MySQL depot";
        crate::query_scalar::<D, i64>("SELECT 1")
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
        let mut tx = self.begin(OP).await?;

        // Lock the owner's account rows (and the index gap when there are
        // none) so concurrent creates for one email cannot both pass the
        // limit check. A losing racer gets a deadlock error instead.
        let lock_sql = format!(
            "SELECT COUNT(*)
             FROM tenant_accounts ta
             JOIN tenants t ON t.id = ta.tenant_id
             WHERE ta.email = ? AND t.deleted_at IS NULL{}",
            D::lock_clause()
        );
        let active_count: i64 = crate::query_scalar::<D, _>(sqlx::AssertSqlSafe(lock_sql.as_str()))
            .bind(owner.as_str())
            .fetch_one(&mut *tx)
            .await
            .db(OP)?;
        if active_count >= 5 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantCreate::EmailLimitReached { max: 5 });
        }

        crate::query::<D>(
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

        crate::query::<D>("INSERT INTO tenant_accounts (tenant_id, email) VALUES (?, ?)")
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
        let rows: Vec<TenantRow> = crate::query_as::<D, _>(sql)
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
        let row: Option<TenantRow> = crate::query_as::<D, _>(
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
        let rows: Vec<TenantRow> = crate::query_as::<D, _>(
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
        let row: Option<TenantRow> = crate::query_as::<D, _>(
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
        let mut tx = self.begin(OP).await?;
        let result = crate::query::<D>(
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
        let row: TenantRow = crate::query_as::<D, _>(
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
        let mut tx = self.begin(OP).await?;
        let row: Option<(Text, Text, Text, Option<i64>, Option<Text>, Option<Text>)> =
            crate::query_as::<D, _>(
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

        let result = crate::query::<D>(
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
        let mut tx = self.begin(OP).await?;
        let claim_sql = format!(
            "SELECT id FROM tenants
             WHERE deleted_at IS NOT NULL
               AND deleted_at <= ?
               AND (purge_started_at IS NULL OR purge_started_at < ?)
             ORDER BY deleted_at, id
             LIMIT ?{}",
            D::lock_clause()
        );
        let rows: Vec<(Text,)> = crate::query_as::<D, _>(sqlx::AssertSqlSafe(claim_sql.as_str()))
            .bind(&due_before)
            .bind(&stale_before)
            .bind(i64::from(limit))
            .fetch_all(&mut *tx)
            .await
            .db(OP)?;
        if !rows.is_empty() {
            let sql = format!(
                "UPDATE tenants SET purge_started_at = ? WHERE id IN ({})",
                placeholders(rows.len())
            );
            let mut query = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str())).bind(&now_text);
            for (id,) in &rows {
                query = query.bind(id.as_str());
            }
            query.execute(&mut *tx).await.db(OP)?;
        }
        tx.commit().await.db(OP)?;
        rows.into_iter()
            .map(|(id,)| TenantId::parse(id.as_str()).db(OP))
            .collect()
    }

    async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool, Error> {
        const OP: &str = "finish tenant purge";
        let mut tx = self.begin(OP).await?;
        const PURGE_STATEMENTS: &[&str] = &[
            "DELETE FROM apple_apns_requests WHERE tenant_id = ?",
            "DELETE FROM apple_commands WHERE tenant_id = ?",
            "DELETE FROM apple_issued_certificates WHERE tenant_id = ?",
            "DELETE FROM apple_ca WHERE tenant_id = ?",
            "DELETE FROM apple_scep_challenges WHERE tenant_id = ?",
            "DELETE FROM apple_user_channels WHERE tenant_id = ?",
            "DELETE FROM apple_enrollments WHERE tenant_id = ?",
            "DELETE FROM apple_devices WHERE tenant_id = ?",
            "DELETE FROM deployment_accounts WHERE tenant_id = ?",
            "DELETE FROM deployment_secret_refs WHERE tenant_id = ?",
            "DELETE FROM deployment_files WHERE tenant_id = ?",
            "DELETE FROM deployment_android WHERE tenant_id = ?",
            "DELETE FROM device_actions WHERE tenant_id = ?",
            "DELETE FROM wake_rows WHERE tenant_id = ?",
            "DELETE FROM issued_certificates WHERE tenant_id = ?",
            "DELETE FROM devices WHERE tenant_id = ?",
            "DELETE FROM enrollment_sessions WHERE tenant_id = ?",
            "DELETE FROM enrollment_tokens WHERE tenant_id = ?",
            "DELETE FROM tenant_domains WHERE tenant_id = ?",
            "DELETE FROM android_manifests WHERE tenant_id = ?",
            "DELETE FROM android_declarations WHERE tenant_id = ?",
            "DELETE FROM android_policies WHERE tenant_id = ?",
            "DELETE FROM deployments WHERE tenant_id = ?",
            "DELETE FROM secret_versions WHERE tenant_id = ?",
            "DELETE FROM files WHERE tenant_id = ?",
            "DELETE FROM tenant_accounts WHERE tenant_id = ?",
        ];
        for sql in PURGE_STATEMENTS {
            crate::query::<D>(*sql)
                .bind(id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
        }
        let result = crate::query::<D>("DELETE FROM tenants WHERE id = ?")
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
        crate::query::<D>(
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
        let mut tx = self.begin(OP).await?;
        let result = crate::query::<D>(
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
            let email: Text = crate::query_scalar::<D, _>("SELECT email FROM logins WHERE id = ?")
                .bind(id.as_str())
                .fetch_one(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(LoginVerify::Verified {
                email: decode_email(&email, OP)?,
            });
        }

        let row: Option<(i64, Text, Option<Text>)> = crate::query_as::<D, _>(
            "SELECT attempts, expires_at, used_at FROM logins WHERE id = ?",
        )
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

        let result = crate::query::<D>(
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
        let new_attempts: i64 =
            crate::query_scalar::<D, _>("SELECT attempts FROM logins WHERE id = ?")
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
        let mut tx = self.begin(OP).await?;
        crate::query::<D>(
            "INSERT INTO sessions
                (id, email, created_at, expires_at, revoked_at, kind, principal, client_id, scopes, idp)
             VALUES (?, ?, ?, ?, NULL, ?, ?, ?, ?, ?)",
        )
        .bind(session_id.as_str())
        .bind(email.as_str())
        .bind(encode_ts(created_at))
        .bind(encode_ts(session_expires_at))
        .bind(kind.as_str())
        .bind(principal.as_str())
        .bind(&client_id)
        .bind(&scopes)
        .bind(&idp)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if let (Some(refresh_id), Some(refresh_secret_sha256)) = (refresh_id, refresh_secret_sha256)
        {
            crate::query::<D>(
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
            crate::query::<D>(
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
        let mut tx = self.begin(OP).await?;
        let row: Option<(Text, Vec<u8>, Text, Option<Text>, Text, Text, Option<Text>)> =
            crate::query_as::<D, _>(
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
            crate::query::<D>(
                "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
            )
            .bind(&now_text)
            .bind(session_id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }

        let result = crate::query::<D>(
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
            crate::query::<D>(
                "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
            )
            .bind(&now_text)
            .bind(session_id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }

        crate::query::<D>(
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
        crate::query::<D>(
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
        let mut tx = self.begin(OP).await?;
        let row: Option<(Text, Vec<u8>)> = crate::query_as::<D, _>(
            "SELECT session_id, secret_sha256 FROM refresh_tokens WHERE id = ?",
        )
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
        crate::query::<D>("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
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
        )> = crate::query_as::<D, _>(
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
            session: SessionId::parse(&session_id).db(OP)?,
            scopes: scopes.split_whitespace().map(str::to_owned).collect(),
        };

        let threshold = encode_ts(now.add_seconds(-60));
        let _ = crate::query::<D>(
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

    async fn token_get(&self, id: &TokenId) -> Result<Option<TokenInfo>, Error> {
        const OP: &str = "get token";
        let row: Option<(Text, Text, Option<Text>)> = crate::query_as::<D, _>(
            "SELECT id, expires_at, last_used_at FROM api_tokens WHERE id = ?",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match row {
            None => Ok(None),
            Some((id, expires_at, last_used_at)) => Ok(Some(TokenInfo {
                id: TokenId::parse(&*id).db(OP)?,
                expires_at: decode_ts(&expires_at, OP)?,
                last_used_at: opt_ts(last_used_at, OP)?,
            })),
        }
    }

    async fn secret_list(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<Vec<SecretInfo>, Error> {
        const OP: &str = "list secrets";
        let rows: Vec<(Text, i64, Text, Option<Text>)> = crate::query_as::<D, _>(
            "SELECT name, version, created_at, deleted_at
             FROM secret_versions WHERE tenant_id = ?
             ORDER BY name, version",
        )
        .bind(tenant.as_str())
        .fetch_all(&self.pool)
        .await
        .db(OP)?;

        struct Group {
            name: String,
            live_latest: Option<u32>,
            any_latest: u32,
            created_at: Timestamp,
            updated_at: Timestamp,
            deleted_at: Option<Timestamp>,
        }
        let mut out: Vec<SecretInfo> = Vec::new();
        let mut group: Option<Group> = None;
        let flush = |out: &mut Vec<SecretInfo>, group: Group| -> Result<(), Error> {
            if include_deleted || group.live_latest.is_some() {
                let latest_version = group.live_latest.unwrap_or(group.any_latest);
                out.push(SecretInfo {
                    name: decode_secret_name(&group.name, OP)?,
                    latest_version,
                    created_at: group.created_at,
                    updated_at: group.updated_at,
                    deleted_at: if group.live_latest.is_some() {
                        None
                    } else {
                        group.deleted_at
                    },
                });
            }
            Ok(())
        };
        for (raw_name, version, created_at, deleted) in rows {
            let raw_name = raw_name.into_string();
            if group.as_ref().is_none_or(|g| g.name != raw_name) {
                if let Some(finished) = group.take() {
                    flush(&mut out, finished)?;
                }
                group = Some(Group {
                    name: raw_name,
                    live_latest: None,
                    any_latest: 0,
                    created_at: Timestamp::UNIX_EPOCH,
                    updated_at: Timestamp::UNIX_EPOCH,
                    deleted_at: None,
                });
            }
            let version = u32::try_from(version)
                .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
            let created_at = decode_ts(&created_at, OP)?;
            let deleted = opt_ts(deleted, OP)?;
            let group = group.as_mut().expect("group is set");
            if group.any_latest == 0 {
                group.created_at = created_at;
            }
            group.any_latest = group.any_latest.max(version);
            group.updated_at = created_at;
            if deleted.is_none() {
                group.live_latest = Some(group.live_latest.map_or(version, |v| v.max(version)));
            } else if group.live_latest.is_none() {
                group.deleted_at = deleted.or(group.deleted_at);
            }
        }
        if let Some(finished) = group.take() {
            flush(&mut out, finished)?;
        }
        Ok(out)
    }

    async fn secret_create(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<SecretVersionInfo, Error> {
        const OP: &str = "create secret";
        let now = Timestamp::now();
        let envelope_bytes = serde_json::to_vec(envelope).db(OP)?;
        let mut tx = self.begin(OP).await?;
        // Serialise version allocation on the tenant row. Locking the
        // secret's own rows takes gap locks when it has no versions yet, and
        // two first creates then deadlock on insert.
        if !D::lock_clause().is_empty() {
            let lock_sql = format!("SELECT id FROM tenants WHERE id = ?{}", D::lock_clause());
            crate::query::<D>(sqlx::AssertSqlSafe(lock_sql.as_str()))
                .bind(tenant.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        }
        let max: Option<i64> = crate::query_scalar::<D, _>(
            "SELECT MAX(version) FROM secret_versions WHERE tenant_id = ? AND name = ?",
        )
        .bind(tenant.as_str())
        .bind(name.as_str())
        .fetch_one(&mut *tx)
        .await
        .db(OP)?;
        let version = max.map_or(1, |value| value.saturating_add(1));
        let version_u32 = u32::try_from(version)
            .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
        crate::query::<D>(
            "INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, deleted_at)
             VALUES (?, ?, ?, ?, ?, NULL)",
        )
        .bind(tenant.as_str())
        .bind(name.as_str())
        .bind(version)
        .bind(envelope_bytes)
        .bind(encode_ts(now))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        tx.commit().await.db(OP)?;
        Ok(SecretVersionInfo {
            name: name.clone(),
            version: version_u32,
            created_at: now,
        })
    }

    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error> {
        const OP: &str = "delete secret";
        let now = encode_ts(Timestamp::now());
        let mut tx = self.begin(OP).await?;
        let result = crate::query::<D>(
            "UPDATE secret_versions SET deleted_at = ?
             WHERE tenant_id = ? AND name = ? AND deleted_at IS NULL",
        )
        .bind(&now)
        .bind(tenant.as_str())
        .bind(name.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        crate::query::<D>(
            "DELETE FROM secret_versions
             WHERE tenant_id = ? AND name = ? AND deleted_at IS NOT NULL
               AND NOT EXISTS (
                 SELECT 1 FROM deployment_secret_refs r
                 WHERE r.tenant_id = secret_versions.tenant_id
                   AND r.name = secret_versions.name
                   AND r.version = secret_versions.version
               )",
        )
        .bind(tenant.as_str())
        .bind(name.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    async fn secret_version_get(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        version: u32,
    ) -> Result<Option<Envelope>, Error> {
        const OP: &str = "get secret version";
        let envelope: Option<(Vec<u8>,)> = crate::query_as::<D, _>(
            "SELECT envelope FROM secret_versions
             WHERE tenant_id = ? AND name = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(name.as_str())
        .bind(i64::from(version))
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match envelope {
            Some((bytes,)) => Ok(Some(serde_json::from_slice(&bytes).db(OP)?)),
            None => Ok(None),
        }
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
            warnings,
        } = deployment;
        let created_at = Timestamp::now();
        let created_by_json = serde_json::to_string(created_by).db(OP)?;
        let warnings_json = encode_warnings(&warnings, OP)?;
        let secret_refs: Vec<SecretRef> = secrets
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

        let mut tx = self.begin(OP).await?;
        let updated = crate::query::<D>(
            "UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?",
        )
        .bind(tenant.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentCreate::TenantNotFound);
        }
        let (latest_version, active_version): (i64, Option<i64>) = crate::query_as::<D, _>(
            "SELECT latest_version, active_version FROM tenants WHERE id = ?",
        )
        .bind(tenant.as_str())
        .fetch_one(&mut *tx)
        .await
        .db(OP)?;
        let version = parse_version(latest_version, OP)?;
        let base = opt_version(active_version, OP)?;

        crate::query::<D>(
            "INSERT INTO deployments
                (tenant_id, version, base_version, status, config_sha256, message,
                 created_at, created_by, approved_at, approved_by, warnings)
             VALUES (?, ?, ?, 'pending', ?, ?, ?, ?, NULL, NULL, ?)",
        )
        .bind(tenant.as_str())
        .bind(latest_version)
        .bind(active_version)
        .bind(config.as_hex())
        .bind(message.as_deref())
        .bind(encode_ts(created_at))
        .bind(&created_by_json)
        .bind(&warnings_json)
        .execute(&mut *tx)
        .await
        .db(OP)?;

        if !account_emails.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_accounts (tenant_id, version, email) VALUES {}",
                row_placeholders(account_emails.len(), 3)
            );
            let mut query = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()));
            for email in &account_emails {
                query = query
                    .bind(tenant.as_str())
                    .bind(latest_version)
                    .bind(email.as_str());
            }
            query.execute(&mut *tx).await.db(OP)?;
        }

        if !secret_refs.is_empty() {
            let sql = format!(
                "SELECT name, MAX(version) FROM secret_versions
                 WHERE tenant_id = ? AND deleted_at IS NULL AND name IN ({})
                 GROUP BY name",
                placeholders(secret_refs.len())
            );
            let mut query =
                crate::query_as::<D, (Text, Option<i64>)>(sqlx::AssertSqlSafe(sql.as_str()))
                    .bind(tenant.as_str());
            for reference in &secret_refs {
                query = query.bind(reference.name.as_str());
            }
            let latest_versions: HashMap<String, Option<i64>> = query
                .fetch_all(&mut *tx)
                .await
                .db(OP)?
                .into_iter()
                .map(|(name, version)| (name.into_string(), version))
                .collect();
            let mut missing_secrets = Vec::new();
            let mut stale_secrets = Vec::new();
            for reference in &secret_refs {
                match latest_versions
                    .get(reference.name.as_str())
                    .copied()
                    .flatten()
                {
                    None => missing_secrets.push(reference.clone()),
                    Some(latest) if latest != i64::from(reference.version) => {
                        stale_secrets.push(reference.clone())
                    }
                    Some(_) => {}
                }
            }
            if !missing_secrets.is_empty() || !stale_secrets.is_empty() {
                tx.rollback().await.db(OP)?;
                if !missing_secrets.is_empty() {
                    return Ok(DeploymentCreate::MissingSecrets(missing_secrets));
                }
                return Ok(DeploymentCreate::StaleSecrets(stale_secrets));
            }
            let sql = format!(
                "INSERT INTO deployment_secret_refs (tenant_id, deployment, name, version) VALUES {}",
                row_placeholders(secret_refs.len(), 4)
            );
            let mut query = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()));
            for reference in &secret_refs {
                query = query
                    .bind(tenant.as_str())
                    .bind(latest_version)
                    .bind(reference.name.as_str())
                    .bind(i64::from(reference.version));
            }
            query.execute(&mut *tx).await.db(OP)?;
        }

        if !file_hashes.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_files (tenant_id, version, sha256)
                 SELECT tenant_id, ?, sha256
                 FROM files
                 WHERE tenant_id = ? AND sha256 IN ({})",
                placeholders(file_hashes.len())
            );
            let mut query = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
                .bind(latest_version)
                .bind(tenant.as_str());
            for hash in &file_hashes {
                query = query.bind(hash.as_hex());
            }
            let inserted = query.execute(&mut *tx).await.db(OP)?;
            if inserted.rows_affected() < file_hashes.len() as u64 {
                let copied: Vec<(Text,)> = crate::query_as::<D, _>(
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
            warnings,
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
            crate::query_as::<D, _>("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };

        let rows: Vec<DeploymentRow> = match page.cursor {
            Some(cursor) => crate::query_as::<D, _>(
                "SELECT version, status, base_version, message, created_at, created_by,
                            approved_at, approved_by, warnings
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
            None => crate::query_as::<D, _>(
                "SELECT version, status, base_version, message, created_at, created_by,
                            approved_at, approved_by, warnings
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
            crate::query_as::<D, _>("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };
        let row: Option<DeploymentRow> = crate::query_as::<D, _>(
            "SELECT version, status, base_version, message, created_at, created_by,
                    approved_at, approved_by, warnings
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

        let secret_rows: Vec<(Text, i64)> = crate::query_as::<D, _>(
            "SELECT name, version FROM deployment_secret_refs
             WHERE tenant_id = ? AND deployment = ? ORDER BY name",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let secrets = secret_rows
            .into_iter()
            .map(|(name, version)| {
                let name = decode_secret_name(&name, OP)?;
                let version = u32::try_from(version)
                    .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
                SecretRef::new(name, version).map_err(|error| data_error(OP, error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let file_rows: Vec<(Text, i64)> = crate::query_as::<D, _>(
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
        let config: Option<Text> = crate::query_scalar::<D, _>(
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
    ) -> Result<Vec<(SecretRef, Envelope)>, Error> {
        const OP: &str = "list deployment secrets";
        let rows: Vec<(Text, i64, Vec<u8>)> = crate::query_as::<D, _>(
            "SELECT r.name, r.version, sv.envelope
             FROM deployment_secret_refs r
             JOIN secret_versions sv
               ON sv.tenant_id = r.tenant_id AND sv.name = r.name AND sv.version = r.version
             WHERE r.tenant_id = ? AND r.deployment = ?
             ORDER BY r.name",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(|(name, version, envelope)| {
                let name = decode_secret_name(&name, OP)?;
                let version = u32::try_from(version)
                    .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
                let reference = SecretRef::new(name, version)
                    .map_err(|error| data_error(OP, error.to_string()))?;
                Ok((reference, serde_json::from_slice(&envelope).db(OP)?))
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
        let mut tx = self.begin(OP).await?;
        let row: Option<(Text, Option<i64>, Option<Text>, Text, Text, Option<Text>)> =
            crate::query_as::<D, _>(
                "SELECT status, base_version, message, created_at, created_by, warnings
                 FROM deployments WHERE tenant_id = ? AND version = ?",
            )
            .bind(tenant.as_str())
            .bind(version_value)
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        let Some((status, base_version, message, created_at, created_by, warnings_raw)) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotFound);
        };
        if status.as_str() != "pending" {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotPending);
        }

        let previous_active_row: Option<(Option<i64>,)> =
            crate::query_as::<D, _>("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let previous_active = previous_active_row.and_then(|(value,)| value);
        let mut warnings = decode_warnings(warnings_raw, OP)?;
        if previous_active != base_version {
            warnings.push(stale_base_warning(
                opt_version(base_version, OP)?,
                opt_version(previous_active, OP)?,
            ));
        }
        if !warnings.is_empty() && !force {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::Warnings(warnings));
        }
        let warnings_json = encode_warnings(&warnings, OP)?;

        let updated = crate::query::<D>(
            "UPDATE deployments
             SET status = 'approved', approved_at = ?, approved_by = ?, warnings = ?
             WHERE tenant_id = ? AND version = ? AND status = 'pending'",
        )
        .bind(&now_text)
        .bind(&approved_by_json)
        .bind(&warnings_json)
        .bind(tenant.as_str())
        .bind(version_value)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotPending);
        }

        let tenant_update = if force {
            crate::query::<D>("UPDATE tenants SET active_version = ? WHERE id = ?")
                .bind(version_value)
                .bind(tenant.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?
        } else {
            let promote_sql = format!(
                "UPDATE tenants SET active_version = ?
                 WHERE id = ? AND active_version {} ?",
                D::null_safe_eq()
            );
            crate::query::<D>(sqlx::AssertSqlSafe(promote_sql.as_str()))
                .bind(version_value)
                .bind(tenant.as_str())
                .bind(base_version)
                .execute(&mut *tx)
                .await
                .db(OP)?
        };
        if tenant_update.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            let base_row: Option<(Option<i64>,)> = crate::query_as::<D, _>(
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
                crate::query_as::<D, _>("SELECT active_version FROM tenants WHERE id = ?")
                    .bind(tenant.as_str())
                    .fetch_optional(&self.pool)
                    .await
                    .db(OP)?;
            let active = match active_row {
                Some((active_version,)) => opt_version(active_version, OP)?,
                None => None,
            };
            return Ok(DeploymentApprove::Warnings(vec![stale_base_warning(
                base, active,
            )]));
        }

        crate::query::<D>("DELETE FROM tenant_accounts WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        crate::query::<D>(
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
            crate::query::<D>(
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
            warnings,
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
        let mut tx = self.begin(OP).await?;
        let row: Option<(
            Text,
            Option<i64>,
            Option<Text>,
            Text,
            Text,
            Option<Text>,
            Option<Text>,
            Option<Text>,
        )> = crate::query_as::<D, _>(
            "SELECT status, base_version, message, created_at, created_by, approved_at, approved_by,
                    warnings
             FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        let Some((
            status,
            base_version,
            message,
            created_at,
            created_by,
            approved_at,
            approved_by,
            warnings_raw,
        )) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentPromote::NotFound);
        };
        if status.as_str() != "approved" {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentPromote::NotApproved);
        }

        let previous_active_row: Option<(Option<i64>,)> =
            crate::query_as::<D, _>("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let previous_active = previous_active_row.and_then(|(value,)| value);
        crate::query::<D>("UPDATE tenants SET active_version = ? WHERE id = ?")
            .bind(version_value)
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        crate::query::<D>("DELETE FROM tenant_accounts WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        crate::query::<D>(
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
            crate::query::<D>(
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
            warnings: decode_warnings(warnings_raw, OP)?,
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
        let mut query =
            crate::query_scalar::<D, Text>(sqlx::AssertSqlSafe(sql.as_str())).bind(tenant.as_str());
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
        let sql = format!(
            "INSERT INTO files (tenant_id, sha256, size, created_at)
             VALUES (?, ?, ?, ?) {}",
            D::upsert_ignore("tenant_id, sha256", "sha256")
        );
        crate::query::<D>(sql)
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
        let row: Option<(Text, Text)> = crate::query_as::<D, _>(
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
        let sql = format!(
            "INSERT INTO android_policies (tenant_id, source_key, policy_id, revision)
             VALUES (?, ?, ?, ?) {}",
            D::upsert_update("tenant_id, source_key", &["policy_id", "revision"])
        );
        crate::query::<D>(sql)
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
        let sql = format!(
            "INSERT INTO android_declarations
                (tenant_id, declaration_id, token, content, created_at)
             VALUES (?, ?, ?, ?, ?) {}",
            D::upsert_ignore("tenant_id, declaration_id, token", "declaration_id")
        );
        crate::query::<D>(sql)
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
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT declaration_id, token, content FROM android_declarations
             WHERE tenant_id = ? AND (declaration_id, token) IN ({})",
            row_placeholders(refs.len(), 2)
        );
        let mut query = crate::query_as::<D, (Text, Text, Text)>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str());
        for reference in refs {
            query = query
                .bind(reference.id.as_str())
                .bind(reference.token.as_hex());
        }
        let rows = query.fetch_all(&self.pool).await.db(OP)?;
        let contents: HashMap<(&str, &str), &str> = rows
            .iter()
            .map(|(id, token, content)| ((id.as_str(), token.as_str()), content.as_str()))
            .collect();
        let mut declarations = Vec::with_capacity(refs.len());
        for reference in refs {
            if let Some(content) = contents.get(&(reference.id.as_str(), reference.token.as_hex()))
            {
                declarations.push(serde_json::from_str(content).db(OP)?);
            }
        }
        Ok(declarations)
    }

    async fn manifest_put(&self, tenant: &TenantId, manifest: &Manifest) -> Result<(), Error> {
        const OP: &str = "put Android manifest";
        let content = serde_json::to_string(manifest).db(OP)?;
        let sql = format!(
            "INSERT INTO android_manifests (tenant_id, token, manifest, created_at)
             VALUES (?, ?, ?, ?) {}",
            D::upsert_ignore("tenant_id, token", "token")
        );
        crate::query::<D>(sql)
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
        let content: Option<Text> = crate::query_scalar::<D, _>(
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
        let sql = format!(
            "INSERT INTO deployment_android (tenant_id, version, manifest_token)
             VALUES (?, ?, ?) {}",
            D::upsert_update("tenant_id, version", &["manifest_token"])
        );
        crate::query::<D>(sql)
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
        let token: Option<Text> = crate::query_scalar::<D, _>(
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
        let mut tx = self.begin(OP).await?;
        crate::query::<D>("DELETE FROM tenant_domains WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        if let Some(domain) = domain {
            crate::query::<D>("INSERT INTO tenant_domains (tenant_id, domain) VALUES (?, ?)")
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
        let row: Option<TenantRow> = crate::query_as::<D, _>(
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
        crate::query::<D>(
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
        load_token::<D, _>(&self.pool, token_sha256, OP).await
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
        crate::query::<D>(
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
        load_session::<D, _>(&self.pool, id, OP).await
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
        let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(token_sha256.to_vec())
            .bind(csr_key)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.as_ref()
            .map(|row| enrollment_session_from_row(row, OP))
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
        let mut tx = self.begin(OP).await?;
        let result = crate::query::<D>(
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
        let session = load_session::<D, _>(&mut *tx, id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(session)
    }

    async fn enrollment_complete(
        &self,
        completion: EnrollmentCompletion,
    ) -> Result<EnrollmentCompleteOutcome, Error> {
        const OP: &str = "complete enrollment";
        let mut tx = self.begin(OP).await?;
        let Some(session) = lock_session::<D, _>(&mut *tx, &completion.session_id, OP).await?
        else {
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
            if session.device_id.as_ref() == Some(&completion.device_id)
                && let (Some(device_id), Some(certificate_id)) =
                    (session.device_id.clone(), session.certificate_id.clone())
            {
                let device =
                    load_device::<D, _>(&mut *tx, &session.tenant_id, &device_id, OP).await?;
                let certificate =
                    load_certificate::<D, _>(&mut *tx, &session.tenant_id, &certificate_id, OP)
                        .await?;
                if let (Some(device), Some(certificate)) = (device, certificate) {
                    tx.commit().await.db(OP)?;
                    return Ok(EnrollmentCompleteOutcome::AlreadyEnrolled {
                        device,
                        certificate,
                    });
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
            created_at: completion.now,
        };
        insert_device::<D, _>(&mut *tx, &device, OP).await?;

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
        insert_certificate::<D, _>(&mut *tx, &certificate, OP).await?;

        let now_text = encode_ts(completion.now);
        crate::query::<D>(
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
            crate::query::<D>(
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
        load_device::<D, _>(&self.pool, tenant, id, OP).await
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
        let mut query = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str())).bind(tenant.as_str());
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
            items.push(device_from_row(row, OP)?);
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
        let mut tx = self.begin(OP).await?;
        let Some(mut device) =
            load_device::<D, _>(&mut *tx, &update.tenant_id, &update.device_id, OP).await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(update.now);

        type ActionStateRow = (
            Text,
            Text,
            Option<Text>,
            Option<Text>,
            Option<Text>,
            Option<Text>,
        );
        let action_states: HashMap<String, ActionStateRow> = if update.command_acks.is_empty() {
            HashMap::new()
        } else {
            let sql = format!(
                "SELECT id, action_type, acknowledged_at, completed_at, cancelled_at, failed_at
                 FROM device_actions
                 WHERE tenant_id = ? AND device_id = ? AND platform = 'android'
                   AND id IN ({})",
                placeholders(update.command_acks.len())
            );
            let mut query = crate::query_as::<D, ActionStateRow>(sqlx::AssertSqlSafe(sql.as_str()))
                .bind(update.tenant_id.as_str())
                .bind(update.device_id.as_str());
            for ack in &update.command_acks {
                query = query.bind(ack.id.as_str());
            }
            query
                .fetch_all(&mut *tx)
                .await
                .db(OP)?
                .into_iter()
                .map(|row| (row.0.as_str().to_owned(), row))
                .collect()
        };
        for ack in &update.command_acks {
            let Some((_, action_type, _, completed, cancelled, failed)) =
                action_states.get(ack.id.as_str())
            else {
                continue;
            };
            let terminal = completed.is_some() || cancelled.is_some() || failed.is_some();
            if terminal {
                continue;
            }
            match ack.outcome {
                CommandOutcome::Received => {
                    crate::query::<D>(
                        "UPDATE device_actions
                         SET acknowledged_at = COALESCE(acknowledged_at, ?)
                         WHERE id = ? AND tenant_id = ? AND device_id = ?",
                    )
                    .bind(&now_text)
                    .bind(ack.id.as_str())
                    .bind(update.tenant_id.as_str())
                    .bind(update.device_id.as_str())
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                    if matches!(action_type.as_str(), "unenroll" | "wipe")
                        && device.state == DeviceState::Enrolled
                    {
                        device.state = DeviceState::Unenrolling;
                    }
                }
                CommandOutcome::Completed => {
                    crate::query::<D>(
                        "UPDATE device_actions
                         SET acknowledged_at = COALESCE(acknowledged_at, ?),
                             completed_at = COALESCE(completed_at, ?)
                         WHERE id = ? AND tenant_id = ? AND device_id = ?",
                    )
                    .bind(&now_text)
                    .bind(&now_text)
                    .bind(ack.id.as_str())
                    .bind(update.tenant_id.as_str())
                    .bind(update.device_id.as_str())
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                    if matches!(action_type.as_str(), "unenroll" | "wipe") {
                        device.state = DeviceState::Unenrolled;
                    }
                }
                CommandOutcome::Failed | CommandOutcome::Unsupported => {
                    let error = ack.detail.as_deref().unwrap_or(
                        if matches!(ack.outcome, CommandOutcome::Unsupported) {
                            "unsupported"
                        } else {
                            "failed"
                        },
                    );
                    crate::query::<D>(
                        "UPDATE device_actions
                         SET failed_at = COALESCE(failed_at, ?), error = COALESCE(?, error)
                         WHERE id = ? AND tenant_id = ? AND device_id = ?",
                    )
                    .bind(&now_text)
                    .bind(error)
                    .bind(ack.id.as_str())
                    .bind(update.tenant_id.as_str())
                    .bind(update.device_id.as_str())
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                    if matches!(action_type.as_str(), "unenroll" | "wipe")
                        && device.state == DeviceState::Unenrolling
                    {
                        device.state = DeviceState::Enrolled;
                    }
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

        let command_rows: Vec<(Text, Text)> = crate::query_as::<D, _>(
            "SELECT id, action_type FROM device_actions
             WHERE tenant_id = ? AND device_id = ? AND platform = 'android'
               AND action_type IN ('sync', 'unenroll', 'wipe', 'restart', 'lock')
               AND cancelled_at IS NULL AND completed_at IS NULL AND failed_at IS NULL
               AND acknowledged_at IS NULL
             ORDER BY requested_at, id",
        )
        .bind(update.tenant_id.as_str())
        .bind(update.device_id.as_str())
        .fetch_all(&mut *tx)
        .await
        .db(OP)?;
        crate::query::<D>(
            "UPDATE device_actions
             SET delivered_at = COALESCE(delivered_at, ?)
             WHERE tenant_id = ? AND device_id = ? AND platform = 'android'
               AND action_type IN ('sync', 'unenroll', 'wipe', 'restart', 'lock')
               AND cancelled_at IS NULL AND completed_at IS NULL AND failed_at IS NULL
               AND acknowledged_at IS NULL",
        )
        .bind(&now_text)
        .bind(update.tenant_id.as_str())
        .bind(update.device_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let mut commands = Vec::with_capacity(command_rows.len());
        for (action_id, action_type) in command_rows {
            let id = CommandId::new(action_id.into_string());
            let command = match action_type.as_str() {
                "sync" => Command::Sync { id },
                "unenroll" => Command::Unenroll { id },
                "wipe" => Command::Wipe { id },
                "restart" => Command::Restart { id },
                "lock" => Command::Lock { id },
                _ => continue,
            };
            commands.push(command);
        }

        let stored_status_token = device.last_status_token.clone();
        write_device_mutable::<D, _>(&mut *tx, &device, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(Some(DeviceSyncOutcome {
            device,
            commands,
            stored_status_token,
        }))
    }

    async fn device_action_create(
        &self,
        action: NewDeviceAction,
    ) -> Result<DeviceActionCreateOutcome, Error> {
        const OP: &str = "create device action";
        let NewDeviceAction {
            id,
            tenant_id,
            device_id,
            platform,
            action_type,
            parameters,
            encrypted_secret,
            requested_at,
            requested_by,
        } = action;
        let mut tx = self.begin(OP).await?;
        // Lock the device row so two requests cannot both find no pending
        // action of this type and queue duplicates.
        let lock = D::lock_clause();
        let exists_sql = match platform {
            DevicePlatform::Android => {
                format!("SELECT 1 FROM devices WHERE tenant_id = ? AND id = ?{lock}")
            }
            DevicePlatform::Apple => {
                format!("SELECT 1 FROM apple_devices WHERE tenant_id = ? AND id = ?{lock}")
            }
        };
        let exists: Option<(i64,)> =
            crate::query_as::<D, _>(sqlx::AssertSqlSafe(exists_sql.as_str()))
                .bind(tenant_id.as_str())
                .bind(device_id.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        if exists.is_none() {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCreateOutcome::DeviceNotFound);
        }
        let pending_sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
             WHERE tenant_id = ? AND device_id = ? AND action_type = ?
               AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL
             ORDER BY requested_at, id LIMIT 1"
        );
        let pending = crate::query::<D>(sqlx::AssertSqlSafe(pending_sql.as_str()))
            .bind(tenant_id.as_str())
            .bind(device_id.as_str())
            .bind(action_type.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        if let Some(row) = pending {
            let record = device_action_from_row(&row, OP)?;
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCreateOutcome::AlreadyPending(record));
        }
        let requested_by = serde_json::to_string(&requested_by).db(OP)?;
        crate::query::<D>(
            "INSERT INTO device_actions
                (id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret,
                 requested_at, requested_by, delivered_at, acknowledged_at, completed_at,
                 cancelled_at, failed_at, error)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, NULL, NULL, NULL)",
        )
        .bind(id.as_str())
        .bind(tenant_id.as_str())
        .bind(device_id.as_str())
        .bind(platform.as_str())
        .bind(action_type.as_str())
        .bind(parameters.as_str())
        .bind(encrypted_secret.as_deref())
        .bind(encode_ts(requested_at))
        .bind(requested_by.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if platform == DevicePlatform::Android {
            insert_wake_row::<D, _>(
                &mut *tx,
                &tenant_id,
                &DeviceId::new(device_id.clone()),
                WakeReason::CommandQueued,
                requested_at,
                OP,
            )
            .await?;
        }
        let record = load_device_action::<D, _>(&mut *tx, &tenant_id, &device_id, &id, OP)
            .await?
            .ok_or_else(|| data_error(OP, "created device action is missing".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(DeviceActionCreateOutcome::Created(record))
    }

    async fn device_action_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        const OP: &str = "get device action";
        load_device_action::<D, _>(&self.pool, tenant, device_id, id, OP).await
    }

    async fn device_action_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        const OP: &str = "list device actions";
        let sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
             WHERE tenant_id = ? AND device_id = ?
             ORDER BY requested_at ASC, id ASC"
        );
        let rows = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str())
            .bind(device_id)
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.iter()
            .map(|row| device_action_from_row(row, OP))
            .collect()
    }

    async fn device_action_cancel(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> Result<DeviceActionCancelOutcome, Error> {
        const OP: &str = "cancel device action";
        let mut tx = self.begin(OP).await?;
        let Some(record) = load_device_action::<D, _>(&mut *tx, tenant, device_id, id, OP).await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCancelOutcome::NotFound);
        };
        if record.delivered_at.is_some()
            || record.acknowledged_at.is_some()
            || record.completed_at.is_some()
            || record.cancelled_at.is_some()
            || record.failed_at.is_some()
        {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCancelOutcome::InvalidState(record));
        }
        let now_text = encode_ts(now);
        let result = crate::query::<D>(
            "UPDATE device_actions SET cancelled_at = ?
             WHERE tenant_id = ? AND device_id = ? AND id = ?
               AND delivered_at IS NULL AND acknowledged_at IS NULL
               AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL",
        )
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(device_id)
        .bind(id)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCancelOutcome::InvalidState(record));
        }
        if record.platform == DevicePlatform::Apple {
            crate::query::<D>(
                "UPDATE apple_commands SET state = 'cancelled'
                 WHERE tenant_id = ? AND id = ? AND state = 'queued'",
            )
            .bind(tenant.as_str())
            .bind(id)
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        let mut updated = record;
        updated.cancelled_at = Some(now);
        tx.commit().await.db(OP)?;
        Ok(DeviceActionCancelOutcome::Cancelled(updated))
    }

    async fn device_action_complete_pending(
        &self,
        tenant: &TenantId,
        device_id: &str,
        platform: DevicePlatform,
        action_type: &str,
        now: Timestamp,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        const OP: &str = "complete pending device actions";
        let mut tx = self.begin(OP).await?;
        let sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
             WHERE tenant_id = ? AND device_id = ? AND platform = ? AND action_type = ?
               AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL
             ORDER BY requested_at ASC, id ASC{}",
            D::lock_clause()
        );
        let rows = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str())
            .bind(device_id)
            .bind(platform.as_str())
            .bind(action_type)
            .fetch_all(&mut *tx)
            .await
            .db(OP)?;
        let mut records = rows
            .iter()
            .map(|row| device_action_from_row(row, OP))
            .collect::<Result<Vec<_>, _>>()?;
        let now_text = encode_ts(now);
        crate::query::<D>(
            "UPDATE device_actions
             SET delivered_at = COALESCE(delivered_at, ?),
                 acknowledged_at = COALESCE(acknowledged_at, ?),
                 completed_at = COALESCE(completed_at, ?)
             WHERE tenant_id = ? AND device_id = ? AND platform = ? AND action_type = ?
               AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL",
        )
        .bind(&now_text)
        .bind(&now_text)
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(device_id)
        .bind(platform.as_str())
        .bind(action_type)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        for record in &mut records {
            if record.delivered_at.is_none() {
                record.delivered_at = Some(now);
            }
            if record.acknowledged_at.is_none() {
                record.acknowledged_at = Some(now);
            }
            record.completed_at = Some(now);
        }
        tx.commit().await.db(OP)?;
        Ok(records)
    }

    async fn device_action_mark_delivered(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        const OP: &str = "mark device action delivered";
        crate::query::<D>(
            "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?)
             WHERE tenant_id = ? AND device_id = ? AND id = ?
               AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL",
        )
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .bind(id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        load_device_action::<D, _>(&self.pool, tenant, device_id, id, OP).await
    }

    async fn device_action_fail(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        error: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        const OP: &str = "fail device action";
        crate::query::<D>(
            "UPDATE device_actions SET failed_at = ?, error = ?
             WHERE tenant_id = ? AND device_id = ? AND id = ?
               AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL",
        )
        .bind(encode_ts(now))
        .bind(error)
        .bind(tenant.as_str())
        .bind(device_id)
        .bind(id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        load_device_action::<D, _>(&self.pool, tenant, device_id, id, OP).await
    }

    async fn device_delete(
        &self,
        tenant: &TenantId,
        platform: DevicePlatform,
        device_id: &str,
    ) -> Result<DeviceDeleteOutcome, Error> {
        const OP: &str = "delete device";
        let mut tx = self.begin(OP).await?;
        match platform {
            DevicePlatform::Android => {
                let row: Option<(Text,)> = crate::query_as::<D, _>(
                    "SELECT state FROM devices WHERE tenant_id = ? AND id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
                let Some((state,)) = row else {
                    tx.rollback().await.db(OP)?;
                    return Ok(DeviceDeleteOutcome::NotFound);
                };
                let state = decode_device_state(state.as_str(), OP)?;
                if !matches!(
                    state,
                    DeviceState::Unenrolled
                        | DeviceState::UnenrollUnconfirmed
                        | DeviceState::Revoked
                ) {
                    tx.rollback().await.db(OP)?;
                    return Ok(DeviceDeleteOutcome::StillManaged);
                }
                crate::query::<D>(
                    "DELETE FROM device_actions
                     WHERE tenant_id = ? AND device_id = ? AND platform = 'android'",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                crate::query::<D>(
                    "DELETE FROM issued_certificates WHERE tenant_id = ? AND device_id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                crate::query::<D>("DELETE FROM wake_rows WHERE tenant_id = ? AND device_id = ?")
                    .bind(tenant.as_str())
                    .bind(device_id)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                crate::query::<D>("DELETE FROM devices WHERE tenant_id = ? AND id = ?")
                    .bind(tenant.as_str())
                    .bind(device_id)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
            }
            DevicePlatform::Apple => {
                let row: Option<(Text,)> = crate::query_as::<D, _>(
                    "SELECT state FROM apple_devices WHERE tenant_id = ? AND id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
                let Some((state,)) = row else {
                    tx.rollback().await.db(OP)?;
                    return Ok(DeviceDeleteOutcome::NotFound);
                };
                let state = AppleDeviceState::parse(state.as_str()).ok_or_else(|| {
                    data_error(
                        OP,
                        format!("invalid Apple device state '{}'", state.as_str()),
                    )
                })?;
                if matches!(
                    state,
                    AppleDeviceState::Enrolled | AppleDeviceState::Unenrolling
                ) {
                    tx.rollback().await.db(OP)?;
                    return Ok(DeviceDeleteOutcome::StillManaged);
                }
                crate::query::<D>(
                    "DELETE FROM device_actions
                     WHERE tenant_id = ? AND device_id = ? AND platform = 'apple'",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                crate::query::<D>(
                    "DELETE FROM apple_user_channels WHERE tenant_id = ? AND device_id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                crate::query::<D>(
                    "DELETE FROM apple_commands WHERE tenant_id = ? AND device_id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                crate::query::<D>(
                    "DELETE FROM apple_issued_certificates WHERE tenant_id = ? AND device_id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                crate::query::<D>("DELETE FROM apple_devices WHERE tenant_id = ? AND id = ?")
                    .bind(tenant.as_str())
                    .bind(device_id)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
            }
        }
        tx.commit().await.db(OP)?;
        Ok(DeviceDeleteOutcome::Deleted)
    }

    async fn device_user_unenroll(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<Option<DeviceRecord>, Error> {
        const OP: &str = "record user unenroll";
        let _ = reason;
        let mut tx = self.begin(OP).await?;
        let Some(mut device) = load_device::<D, _>(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        crate::query::<D>(
            "UPDATE devices SET state = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(DeviceState::Unenrolled.as_str())
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        crate::query::<D>(
            "UPDATE device_actions
             SET delivered_at = COALESCE(delivered_at, ?),
                 acknowledged_at = COALESCE(acknowledged_at, ?),
                 completed_at = COALESCE(completed_at, ?)
             WHERE tenant_id = ? AND device_id = ? AND platform = 'android'
               AND action_type IN ('unenroll', 'wipe')
               AND cancelled_at IS NULL AND failed_at IS NULL AND completed_at IS NULL",
        )
        .bind(&now_text)
        .bind(&now_text)
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        device.state = DeviceState::Unenrolled;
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
        let _ = reason;
        let mut tx = self.begin(OP).await?;
        let Some(mut device) = load_device::<D, _>(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        crate::query::<D>(
            "UPDATE devices SET state = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(DeviceState::Unenrolled.as_str())
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        crate::query::<D>(
            "UPDATE device_actions
             SET delivered_at = COALESCE(delivered_at, ?),
                 acknowledged_at = COALESCE(acknowledged_at, ?),
                 completed_at = COALESCE(completed_at, ?)
             WHERE tenant_id = ? AND device_id = ? AND platform = 'android'
               AND action_type IN ('unenroll', 'wipe')
               AND cancelled_at IS NULL AND failed_at IS NULL AND completed_at IS NULL",
        )
        .bind(&now_text)
        .bind(&now_text)
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        device.state = DeviceState::Unenrolled;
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
        let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(issuer_id)
            .bind(serial)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        match row {
            Some(row) => Ok(CertificateLookup::Found(certificate_from_row(&row, OP)?)),
            None => Ok(CertificateLookup::NotFound),
        }
    }

    async fn certificate_get(
        &self,
        tenant: &TenantId,
        id: &CertificateId,
    ) -> Result<Option<IssuedCertificateRecord>, Error> {
        const OP: &str = "get certificate";
        load_certificate::<D, _>(&self.pool, tenant, id, OP).await
    }

    async fn certificate_set_pending(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate: NewIssuedCertificate,
        now: Timestamp,
    ) -> Result<CertificatePending, Error> {
        const OP: &str = "set pending certificate";
        let mut tx = self.begin(OP).await?;
        let Some(mut device) = load_device::<D, _>(&mut *tx, tenant, device, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificatePending::NotFound);
        };
        if device.state != DeviceState::Enrolled {
            tx.rollback().await.db(OP)?;
            return Ok(CertificatePending::InvalidState);
        }
        let now_text = encode_ts(now);
        crate::query::<D>(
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
        insert_certificate::<D, _>(&mut *tx, &record, OP).await?;
        crate::query::<D>(
            "UPDATE devices SET pending_certificate_id = ? WHERE tenant_id = ? AND id = ?",
        )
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
        let mut tx = self.begin(OP).await?;
        let Some(certificate) =
            load_certificate::<D, _>(&mut *tx, tenant, certificate_id, OP).await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificateActivate::NotFound);
        };
        let Some(device) = load_device::<D, _>(&mut *tx, tenant, device, OP).await? else {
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
                crate::query::<D>(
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
            crate::query::<D>(
                "UPDATE issued_certificates SET kind = 'device', activated_at = ?
                 WHERE tenant_id = ? AND id = ?",
            )
            .bind(&now_text)
            .bind(tenant.as_str())
            .bind(certificate_id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            crate::query::<D>(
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
        let rows: Vec<(i64, Text, Text, Text, Text)> = crate::query_as::<D, _>(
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
            crate::query_scalar::<D, Option<i64>>("SELECT MAX(id) FROM wake_rows")
                .fetch_one(&self.pool)
                .await
                .db(OP)?;
        Ok(latest.unwrap_or(0))
    }

    async fn pki_state_get(&self, key: &str) -> Result<Option<PkiStateRecord>, Error> {
        const OP: &str = "get PKI state";
        let key_col = D::pki_key();
        let sql = format!("SELECT {key_col}, value, updated_at FROM pki_state WHERE {key_col} = ?");
        let row: Option<(Text, Text, Text)> = crate::query_as::<D, _>(sql)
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
        let key_col = D::pki_key();
        let sql = format!(
            "INSERT INTO pki_state ({key_col}, value, updated_at) VALUES (?, ?, ?) {}",
            D::upsert_update(key_col, &["value", "updated_at"])
        );
        crate::query::<D>(sql)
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
        let mut tx = self.begin(OP).await?;
        let sql = format!(
            "INSERT INTO depot_leases (name, holder, expires_at) VALUES (?, ?, ?) {}",
            D::upsert_ignore("name", "name")
        );
        let inserted = crate::query::<D>(sql)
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
            let updated = crate::query::<D>(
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
                    crate::query_as::<D, _>("SELECT holder FROM depot_leases WHERE name = ?")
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
        let result = crate::query::<D>("DELETE FROM depot_leases WHERE name = ? AND holder = ?")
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
        let mut tx = self.begin(OP).await?;
        let enrollment_sessions = crate::query::<D>(
            "DELETE FROM enrollment_sessions
             WHERE consumed_at IS NOT NULL OR expires_at <= ?",
        )
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();
        let enrollment_tokens = crate::query::<D>(
            "DELETE FROM enrollment_tokens
             WHERE consumed_at IS NOT NULL OR expires_at <= ?",
        )
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();

        crate::query::<D>(
            "UPDATE devices SET pending_certificate_id = NULL
             WHERE pending_certificate_id IN (
                 SELECT id FROM issued_certificates
                 WHERE kind = 'pending_device' AND retired_at IS NULL AND revoked_at IS NULL
                   AND issued_at < ?
             )",
        )
        .bind(&cert_cutoff)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let pending_certificates = crate::query::<D>(
            "UPDATE issued_certificates SET retired_at = ?
             WHERE kind = 'pending_device' AND retired_at IS NULL
               AND revoked_at IS NULL AND issued_at < ?",
        )
        .bind(&now_text)
        .bind(&cert_cutoff)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();

        let manifests = crate::query::<D>(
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

        crate::query::<D>(
            "UPDATE devices SET state = 'unenroll_unconfirmed'
             WHERE state = 'unenrolling'
               AND EXISTS (
                   SELECT 1 FROM device_actions a
                   WHERE a.tenant_id = devices.tenant_id AND a.device_id = devices.id
                     AND a.platform = 'android'
                     AND a.action_type IN ('unenroll', 'wipe')
                     AND a.cancelled_at IS NULL AND a.failed_at IS NULL
                     AND a.completed_at IS NULL
                     AND COALESCE(a.acknowledged_at, a.delivered_at, a.requested_at) < ?
               )",
        )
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
        session_get_sql::<D>(&self.pool, id).await
    }

    async fn access_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        token_session_sql::<D>(&self.pool, "api_tokens", id, secret_sha256).await
    }

    async fn refresh_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        token_session_sql::<D>(&self.pool, "refresh_tokens", id, secret_sha256).await
    }

    async fn session_revoke_by_id(&self, id: &SessionId, now: Timestamp) -> Result<bool, Error> {
        session_revoke_by_id_sql::<D>(&self.pool, id, now).await
    }

    async fn oauth_request_create(&self, request: NewOAuthRequest) -> Result<(), Error> {
        oauth_request_create_sql::<D>(&self.pool, request).await
    }

    async fn oauth_request_get(&self, id: &str) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_by_str_sql::<D>(&self.pool, "id", id).await
    }

    async fn oauth_request_find_by_user_code(
        &self,
        user_code: &str,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_by_str_sql::<D>(&self.pool, "user_code", user_code).await
    }

    async fn oauth_request_find_by_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_by_hash_sql::<D>(&self.pool, "code_hash", hash).await
    }

    async fn oauth_request_find_by_device_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_by_hash_sql::<D>(&self.pool, "device_code_hash", hash).await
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
        oauth_request_approve_sql::<D>(
            &self.pool,
            id,
            session_id,
            email,
            code_hash,
            code_expires_at,
            now,
        )
        .await
    }

    async fn oauth_request_deny(
        &self,
        id: &str,
        session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_deny_sql::<D>(&self.pool, id, session_id, now).await
    }

    async fn oauth_request_consume(
        &self,
        id: &str,
        issued_session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_consume_sql::<D>(&self.pool, id, issued_session_id, now).await
    }

    async fn oauth_request_touch_poll(&self, id: &str, at: Timestamp) -> Result<(), Error> {
        oauth_request_touch_poll_sql::<D>(&self.pool, id, at).await
    }

    async fn oauth_client_create(&self, client: NewOAuthClient) -> Result<(), Error> {
        oauth_client_create_sql::<D>(&self.pool, client).await
    }

    async fn oauth_client_get(&self, client_id: &str) -> Result<Option<OAuthClientRecord>, Error> {
        oauth_client_get_sql::<D>(&self.pool, client_id).await
    }

    async fn oauth_client_count(&self) -> Result<u64, Error> {
        oauth_client_count_sql::<D>(&self.pool).await
    }

    async fn passkey_create(&self, passkey: NewPasskey) -> Result<(), Error> {
        passkey_create_sql::<D>(&self.pool, passkey).await
    }

    async fn passkey_list_for(&self, email: &Email) -> Result<Vec<PasskeyRecord>, Error> {
        passkey_list_for_sql::<D>(&self.pool, email).await
    }

    async fn passkey_get(&self, credential_id: &str) -> Result<Option<PasskeyRecord>, Error> {
        passkey_get_sql::<D>(&self.pool, credential_id).await
    }

    async fn passkey_update_use(
        &self,
        credential_id: &str,
        sign_count: u64,
        now: Timestamp,
    ) -> Result<bool, Error> {
        passkey_update_use_sql::<D>(&self.pool, credential_id, sign_count, now).await
    }

    // -----------------------------------------------------------------------
    // Apple device management
    // -----------------------------------------------------------------------

    async fn apple_device_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "get Apple device";
        load_apple_device::<D, _>(&self.pool, tenant, id, OP).await
    }

    async fn apple_device_get_by_udid(
        &self,
        tenant: &TenantId,
        udid: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "get Apple device by udid";
        load_apple_device_by_udid::<D, _>(&self.pool, tenant, udid, OP).await
    }

    async fn apple_device_get_by_certificate(
        &self,
        certificate_id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "get Apple device by certificate";
        let sql = format!(
            "SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE certificate_id = ? LIMIT 1"
        );
        let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(certificate_id)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.as_ref()
            .map(|row| apple_device_from_row(row, OP))
            .transpose()
    }

    async fn apple_device_list(
        &self,
        tenant: &TenantId,
        filter: AppleDeviceFilter,
    ) -> Result<AppleDevicePage, Error> {
        const OP: &str = "list Apple devices";
        let limit = i64::from(filter.limit.clamp(1, 100));
        let mut sql =
            format!("SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE tenant_id = ?");
        if filter.state.is_some() {
            sql.push_str(" AND state = ?");
        }
        if filter.search.is_some() {
            sql.push_str(
                " AND (INSTR(LOWER(id), LOWER(?)) > 0
                    OR INSTR(LOWER(udid), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(serial_number, '')), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(device_name, '')), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(model, '')), LOWER(?)) > 0)",
            );
        }
        if filter.cursor.is_some() {
            sql.push_str(" AND id > ?");
        }
        sql.push_str(" ORDER BY id ASC LIMIT ?");
        let mut query = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str())).bind(tenant.as_str());
        if let Some(state) = filter.state {
            query = query.bind(state.as_str());
        }
        if let Some(search) = &filter.search {
            query = query
                .bind(search.as_str())
                .bind(search.as_str())
                .bind(search.as_str())
                .bind(search.as_str())
                .bind(search.as_str());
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
            items.push(apple_device_from_row(row, OP)?);
        }
        let next_cursor = if has_more {
            items.last().map(|device| device.id.clone())
        } else {
            None
        };
        Ok(AppleDevicePage { items, next_cursor })
    }

    async fn apple_device_count(&self, tenant: &TenantId) -> Result<u32, Error> {
        const OP: &str = "count Apple devices";
        let count: i64 = crate::query_scalar::<D, _>(
            "SELECT COUNT(*) FROM apple_devices
             WHERE tenant_id = ? AND state IN ('enrolling', 'enrolled')",
        )
        .bind(tenant.as_str())
        .fetch_one(&self.pool)
        .await
        .db(OP)?;
        decode_u32(count, OP)
    }

    async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> Result<AppleDeviceRecord, Error> {
        const OP: &str = "authenticate Apple device";
        let now_text = encode_ts(input.now);
        let mut tx = self.begin(OP).await?;
        let existing =
            load_apple_device_by_udid::<D, _>(&mut *tx, &input.tenant_id, &input.udid, OP).await?;
        let device_id = if let Some(existing) = existing {
            crate::query::<D>(
                "UPDATE apple_devices SET
                    enrollment_id = ?, serial_number = ?, device_name = ?, model = ?,
                    model_identifier = ?, product_name = ?, os_version = ?, build_version = ?,
                    state = 'enrolling', certificate_id = ?, topic = NULL, push_token = NULL,
                    push_magic = NULL, unlock_token = NULL, bootstrap_token = NULL,
                    facts = '{}', manifest_token = NULL, supervised = NULL,
                    last_check_in_at = ?, enrolled_at = NULL, unenrolled_at = NULL
                 WHERE tenant_id = ? AND id = ?",
            )
            .bind(input.enrollment_id.as_deref())
            .bind(input.serial_number.as_deref())
            .bind(input.device_name.as_deref())
            .bind(input.model.as_deref())
            .bind(input.model_identifier.as_deref())
            .bind(input.product_name.as_deref())
            .bind(input.os_version.as_deref())
            .bind(input.build_version.as_deref())
            .bind(input.certificate_id.as_str())
            .bind(&now_text)
            .bind(input.tenant_id.as_str())
            .bind(&existing.id)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            existing.id
        } else {
            crate::query::<D>(
                "INSERT INTO apple_devices
                    (id, tenant_id, udid, enrollment_id, serial_number, device_name, model,
                     model_identifier, product_name, os_version, build_version, state,
                     certificate_id, topic, push_token, push_magic, unlock_token,
                     bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at,
                     unenrolled_at, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'enrolling', ?, NULL, NULL, NULL,
                         NULL, NULL, '{}', NULL, ?, NULL, NULL, ?)",
            )
            .bind(input.new_device_id.as_str())
            .bind(input.tenant_id.as_str())
            .bind(input.udid.as_str())
            .bind(input.enrollment_id.as_deref())
            .bind(input.serial_number.as_deref())
            .bind(input.device_name.as_deref())
            .bind(input.model.as_deref())
            .bind(input.model_identifier.as_deref())
            .bind(input.product_name.as_deref())
            .bind(input.os_version.as_deref())
            .bind(input.build_version.as_deref())
            .bind(input.certificate_id.as_str())
            .bind(&now_text)
            .bind(&now_text)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            input.new_device_id.clone()
        };
        crate::query::<D>(
            "UPDATE apple_issued_certificates SET device_id = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(&device_id)
        .bind(input.tenant_id.as_str())
        .bind(input.certificate_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let record = load_apple_device::<D, _>(&mut *tx, &input.tenant_id, &device_id, OP)
            .await?
            .ok_or_else(|| data_error(OP, "authenticated device disappeared".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    async fn apple_device_token_update(
        &self,
        tenant: &TenantId,
        device_id: &str,
        input: AppleTokenUpdateInput,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "update Apple device token";
        let _ = input.awaiting_configuration;
        let now_text = encode_ts(input.now);
        let mut tx = self.begin(OP).await?;
        crate::query::<D>(
            "UPDATE apple_devices SET
                topic = ?, push_token = ?, push_magic = ?,
                unlock_token = COALESCE(?, unlock_token),
                enrolled_at = CASE WHEN state = 'enrolling' AND enrolled_at IS NULL
                    THEN ? ELSE enrolled_at END,
                state = CASE WHEN state = 'enrolling' THEN 'enrolled' ELSE state END,
                last_check_in_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(input.topic.as_str())
        .bind(input.token.as_slice())
        .bind(input.push_magic.as_str())
        .bind(input.unlock_token.as_deref())
        .bind(&now_text)
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let record = load_apple_device::<D, _>(&mut *tx, tenant, device_id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    async fn apple_device_checkout(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "checkout Apple device";
        let now_text = encode_ts(now);
        let mut tx = self.begin(OP).await?;
        crate::query::<D>(
            "UPDATE apple_devices SET
                state = 'unenrolled', unenrolled_at = ?, topic = NULL, push_token = NULL,
                push_magic = NULL, unlock_token = NULL, last_check_in_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(&now_text)
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let record = load_apple_device::<D, _>(&mut *tx, tenant, device_id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    async fn apple_device_set_bootstrap_token(
        &self,
        tenant: &TenantId,
        device_id: &str,
        token: Option<Vec<u8>>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple bootstrap token";
        let result = crate::query::<D>(
            "UPDATE apple_devices SET bootstrap_token = ?, last_check_in_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(token.as_deref())
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_device_set_facts(
        &self,
        tenant: &TenantId,
        device_id: &str,
        facts: &str,
        manifest_token: Option<&Sha256>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device facts";
        let result = crate::query::<D>(
            "UPDATE apple_devices SET facts = ?, manifest_token = ?, last_check_in_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(facts)
        .bind(manifest_token.map(|token| token.as_hex()))
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device supervised";
        let result = crate::query::<D>(
            "UPDATE apple_devices SET supervised = ?, last_check_in_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(bool_int(supervised))
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device manifest";
        let result = crate::query::<D>(
            "UPDATE apple_devices SET manifest_token = ?, last_check_in_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(manifest_token.as_hex())
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_device_touch(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "touch Apple device";
        let result = crate::query::<D>(
            "UPDATE apple_devices SET last_check_in_at = ? WHERE tenant_id = ? AND id = ?",
        )
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_device_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<bool, Error> {
        const OP: &str = "clear Apple device push";
        let result = crate::query::<D>(
            "UPDATE apple_devices SET topic = NULL, push_token = NULL, push_magic = NULL
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_device_set_state(
        &self,
        tenant: &TenantId,
        device_id: &str,
        state: AppleDeviceState,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "set Apple device state";
        let mut tx = self.begin(OP).await?;
        crate::query::<D>(
            "UPDATE apple_devices SET
                state = ?,
                unenrolled_at = CASE WHEN ? = 'unenrolled' THEN ? ELSE unenrolled_at END
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(state.as_str())
        .bind(state.as_str())
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let record = load_apple_device::<D, _>(&mut *tx, tenant, device_id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    async fn apple_user_channel_upsert(
        &self,
        channel: NewAppleUserChannel,
    ) -> Result<AppleUserChannelRecord, Error> {
        const OP: &str = "upsert Apple user channel";
        let mut tx = self.begin(OP).await?;
        let sql = format!(
            "INSERT INTO apple_user_channels
                (tenant_id, device_id, user_id, enrollment_id, user_short_name,
                 user_long_name, topic, push_token, push_magic, configured, updated_at,
                 created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) {}",
            D::upsert_update(
                "tenant_id, device_id, user_id",
                &[
                    "enrollment_id",
                    "user_short_name",
                    "user_long_name",
                    "topic",
                    "push_token",
                    "push_magic",
                    "configured",
                    "updated_at",
                ],
            )
        );
        crate::query::<D>(sql)
            .bind(channel.tenant_id.as_str())
            .bind(channel.device_id.as_str())
            .bind(channel.user_id.as_str())
            .bind(channel.enrollment_id.as_deref())
            .bind(channel.user_short_name.as_deref())
            .bind(channel.user_long_name.as_deref())
            .bind(channel.topic.as_deref())
            .bind(channel.push_token.as_deref())
            .bind(channel.push_magic.as_deref())
            .bind(bool_int(channel.configured))
            .bind(encode_ts(channel.now))
            .bind(encode_ts(channel.now))
            .execute(&mut *tx)
            .await
            .db(OP)?;
        let record = load_apple_user_channel::<D, _>(
            &mut *tx,
            &channel.tenant_id,
            &channel.device_id,
            &channel.user_id,
            OP,
        )
        .await?
        .ok_or_else(|| data_error(OP, "user channel disappeared".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    async fn apple_user_channel_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<AppleUserChannelRecord>, Error> {
        const OP: &str = "list Apple user channels";
        let sql = format!(
            "SELECT {APPLE_USER_CHANNEL_COLUMNS} FROM apple_user_channels
             WHERE tenant_id = ? AND device_id = ? ORDER BY user_id ASC"
        );
        let rows = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str())
            .bind(device_id)
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.iter()
            .map(|row| apple_user_channel_from_row(row, OP))
            .collect()
    }

    async fn apple_user_channel_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<Option<AppleUserChannelRecord>, Error> {
        const OP: &str = "get Apple user channel";
        load_apple_user_channel::<D, _>(&self.pool, tenant, device_id, user_id, OP).await
    }

    async fn apple_user_channel_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<bool, Error> {
        const OP: &str = "clear Apple user channel push";
        let result = crate::query::<D>(
            "UPDATE apple_user_channels SET topic = NULL, push_token = NULL, push_magic = NULL
             WHERE tenant_id = ? AND device_id = ? AND user_id = ?",
        )
        .bind(tenant.as_str())
        .bind(device_id)
        .bind(user_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_enrollment_create(
        &self,
        enrollment: NewAppleEnrollment,
    ) -> Result<AppleEnrollmentRecord, Error> {
        const OP: &str = "create Apple enrollment";
        let record = AppleEnrollmentRecord {
            id: enrollment.id.clone(),
            tenant_id: enrollment.tenant_id.clone(),
            token_sha256: enrollment.token_sha256.to_vec(),
            expires_at: enrollment.expires_at,
            max_devices: enrollment.max_devices,
            created_at: enrollment.created_at,
        };
        crate::query::<D>(
            "INSERT INTO apple_enrollments
                (id, tenant_id, token_sha256, expires_at, max_devices, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(record.id.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.token_sha256.as_slice())
        .bind(encode_ts(record.expires_at))
        .bind(record.max_devices.map(i64::from))
        .bind(encode_ts(record.created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(record)
    }

    async fn apple_enrollment_get_by_token(
        &self,
        token_sha256: &[u8; 32],
    ) -> Result<Option<AppleEnrollmentRecord>, Error> {
        const OP: &str = "get Apple enrollment by token";
        let sql = format!(
            "SELECT {APPLE_ENROLLMENT_COLUMNS} FROM apple_enrollments WHERE token_sha256 = ?"
        );
        let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(token_sha256.as_slice())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.as_ref()
            .map(|row| apple_enrollment_from_row(row, OP))
            .transpose()
    }

    async fn apple_enrollment_delete(&self, tenant: &TenantId, id: &str) -> Result<bool, Error> {
        const OP: &str = "delete Apple enrollment";
        let result =
            crate::query::<D>("DELETE FROM apple_enrollments WHERE tenant_id = ? AND id = ?")
                .bind(tenant.as_str())
                .bind(id)
                .execute(&self.pool)
                .await
                .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_scep_challenge_create(
        &self,
        challenge: NewAppleScepChallenge,
    ) -> Result<(), Error> {
        const OP: &str = "create Apple SCEP challenge";
        crate::query::<D>(
            "INSERT INTO apple_scep_challenges
                (challenge_sha256, tenant_id, enrollment_id, expires_at, consumed_at,
                 created_at)
             VALUES (?, ?, ?, ?, NULL, ?)",
        )
        .bind(challenge.challenge_sha256.as_slice())
        .bind(challenge.tenant_id.as_str())
        .bind(challenge.enrollment_id.as_str())
        .bind(encode_ts(challenge.expires_at))
        .bind(encode_ts(challenge.created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }

    async fn apple_scep_challenge_consume(
        &self,
        challenge_sha256: &[u8; 32],
        now: Timestamp,
    ) -> Result<Option<AppleScepChallengeRecord>, Error> {
        const OP: &str = "consume Apple SCEP challenge";
        let now_text = encode_ts(now);
        let mut tx = self.begin(OP).await?;
        let result = crate::query::<D>(
            "UPDATE apple_scep_challenges SET consumed_at = ?
             WHERE challenge_sha256 = ? AND consumed_at IS NULL AND expires_at > ?",
        )
        .bind(&now_text)
        .bind(challenge_sha256.as_slice())
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        }
        let sql = format!(
            "SELECT {APPLE_SCEP_COLUMNS} FROM apple_scep_challenges WHERE challenge_sha256 = ?"
        );
        let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(challenge_sha256.as_slice())
            .fetch_one(&mut *tx)
            .await
            .db(OP)?;
        let record = apple_scep_from_row(&row, OP)?;
        tx.commit().await.db(OP)?;
        Ok(Some(record))
    }

    async fn apple_ca_current(&self, tenant: &TenantId) -> Result<Option<AppleCaRecord>, Error> {
        const OP: &str = "get current Apple CA";
        let sql = format!(
            "SELECT {APPLE_CA_COLUMNS} FROM apple_ca
             WHERE tenant_id = ? AND is_current = 1
             ORDER BY generation DESC LIMIT 1"
        );
        let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.as_ref()
            .map(|row| apple_ca_from_row(row, OP))
            .transpose()
    }

    async fn apple_ca_history(&self, tenant: &TenantId) -> Result<Vec<AppleCaRecord>, Error> {
        const OP: &str = "list Apple CA history";
        let sql = format!(
            "SELECT {APPLE_CA_COLUMNS} FROM apple_ca
             WHERE tenant_id = ? ORDER BY generation DESC, issuer_id ASC"
        );
        let rows = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.iter().map(|row| apple_ca_from_row(row, OP)).collect()
    }

    async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord, Error> {
        const OP: &str = "add Apple CA";
        let mut tx = self.begin(OP).await?;
        crate::query::<D>(
            "UPDATE apple_ca SET is_current = 0, retired_at = COALESCE(retired_at, ?)
             WHERE tenant_id = ? AND is_current = 1",
        )
        .bind(encode_ts(ca.created_at))
        .bind(ca.tenant_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        crate::query::<D>(
            "INSERT INTO apple_ca
                (tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at,
                 not_after, retired_at, is_current)
             VALUES (?, ?, ?, ?, ?, ?, ?, NULL, 1)",
        )
        .bind(ca.tenant_id.as_str())
        .bind(ca.issuer_id.as_str())
        .bind(i64::from(ca.generation))
        .bind(ca.cert_pem.as_str())
        .bind(ca.key_storage_key.as_str())
        .bind(encode_ts(ca.created_at))
        .bind(encode_ts(ca.not_after))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        tx.commit().await.db(OP)?;
        Ok(AppleCaRecord {
            tenant_id: ca.tenant_id,
            issuer_id: ca.issuer_id,
            generation: ca.generation,
            cert_pem: ca.cert_pem,
            key_storage_key: ca.key_storage_key,
            created_at: ca.created_at,
            not_after: ca.not_after,
            retired_at: None,
            is_current: true,
        })
    }

    async fn apple_certificate_create(
        &self,
        cert: NewAppleIssuedCertificate,
    ) -> Result<AppleIssuedCertificateRecord, Error> {
        const OP: &str = "create Apple certificate";
        let record = AppleIssuedCertificateRecord {
            id: cert.id,
            tenant_id: cert.tenant_id,
            device_id: cert.device_id,
            serial: cert.serial,
            issuer_id: cert.issuer_id,
            certificate_chain_pem: cert.certificate_chain_pem,
            issued_at: cert.issued_at,
            expires_at: cert.expires_at,
            revoked_at: None,
        };
        crate::query::<D>(
            "INSERT INTO apple_issued_certificates
                (id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem,
                 issued_at, expires_at, revoked_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL)",
        )
        .bind(record.id.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.device_id.as_deref())
        .bind(record.serial.as_str())
        .bind(record.issuer_id.as_str())
        .bind(record.certificate_chain_pem.as_str())
        .bind(encode_ts(record.issued_at))
        .bind(encode_ts(record.expires_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(record)
    }

    async fn apple_certificate_find_by_serial(
        &self,
        serial: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        const OP: &str = "find Apple certificate by serial";
        let sql = format!(
            "SELECT {APPLE_CERTIFICATE_COLUMNS} FROM apple_issued_certificates WHERE serial = ?"
        );
        let row = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(serial)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.as_ref()
            .map(|row| apple_certificate_from_row(row, OP))
            .transpose()
    }

    async fn apple_certificate_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        const OP: &str = "get Apple certificate";
        load_apple_certificate::<D, _>(&self.pool, tenant, id, OP).await
    }

    async fn apple_certificate_bind_device(
        &self,
        tenant: &TenantId,
        certificate_id: &str,
        device_id: &str,
    ) -> Result<bool, Error> {
        const OP: &str = "bind Apple certificate to device";
        let result = crate::query::<D>(
            "UPDATE apple_issued_certificates SET device_id = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(device_id)
        .bind(tenant.as_str())
        .bind(certificate_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_certificate_revoke_for_device(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<u32, Error> {
        const OP: &str = "revoke Apple certificates for device";
        let result = crate::query::<D>(
            "UPDATE apple_issued_certificates SET revoked_at = ?
             WHERE tenant_id = ? AND device_id = ? AND revoked_at IS NULL",
        )
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        decode_u32(result.rows_affected() as i64, OP)
    }

    async fn apple_command_queue(
        &self,
        command: NewAppleCommand,
    ) -> Result<AppleCommandRecord, Error> {
        const OP: &str = "queue Apple command";
        let record = AppleCommandRecord {
            id: command.id,
            tenant_id: command.tenant_id,
            device_id: command.device_id,
            user_id: command.user_id,
            command_type: command.command_type,
            payload: command.payload,
            state: "queued".to_owned(),
            created_at: command.created_at,
            delivered_at: None,
            acknowledged_at: None,
            result: None,
        };
        crate::query::<D>(
            "INSERT INTO apple_commands
                (id, tenant_id, device_id, user_id, command_type, payload, state, created_at,
                 delivered_at, acknowledged_at, result)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL)",
        )
        .bind(record.id.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.device_id.as_str())
        .bind(record.user_id.as_deref())
        .bind(record.command_type.as_str())
        .bind(record.payload.as_str())
        .bind(record.state.as_str())
        .bind(encode_ts(record.created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(record)
    }

    async fn apple_command_next(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleCommandRecord>, Error> {
        const OP: &str = "take next Apple command";
        let mut tx = self.begin(OP).await?;
        let sql = format!(
            "SELECT id FROM apple_commands
             WHERE tenant_id = ? AND device_id = ? AND user_id IS NULL AND state = 'queued'
             ORDER BY created_at ASC, id ASC LIMIT 1{}",
            D::lock_clause()
        );
        let row: Option<(Text,)> = crate::query_as::<D, _>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str())
            .bind(device_id)
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        let Some((command_id,)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        let result = crate::query::<D>(
            "UPDATE apple_commands SET state = 'delivered', delivered_at = ?
             WHERE tenant_id = ? AND id = ? AND state = 'queued'",
        )
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(command_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        }
        crate::query::<D>(
            "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?)
             WHERE tenant_id = ? AND id = ? AND platform = 'apple'",
        )
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(command_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let record = load_apple_command::<D, _>(&mut *tx, tenant, command_id.as_str(), OP).await?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    async fn apple_command_complete(
        &self,
        tenant: &TenantId,
        command_id: &str,
        status: &str,
        result: Option<&str>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "complete Apple command";
        let now_text = encode_ts(now);
        let mut tx = self.begin(OP).await?;
        if status.eq_ignore_ascii_case("notnow") {
            let updated = crate::query::<D>(
                "UPDATE apple_commands SET state = 'queued'
                 WHERE tenant_id = ? AND id = ? AND acknowledged_at IS NULL",
            )
            .bind(tenant.as_str())
            .bind(command_id)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if updated.rows_affected() == 0 {
                tx.rollback().await.db(OP)?;
                return Ok(false);
            }
            tx.commit().await.db(OP)?;
            return Ok(true);
        }
        let updated = crate::query::<D>(
            "UPDATE apple_commands SET state = ?, acknowledged_at = ?, result = ?
             WHERE tenant_id = ? AND id = ? AND acknowledged_at IS NULL",
        )
        .bind(status)
        .bind(&now_text)
        .bind(result)
        .bind(tenant.as_str())
        .bind(command_id)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        if status.eq_ignore_ascii_case("acknowledged") {
            crate::query::<D>(
                "UPDATE device_actions
                 SET acknowledged_at = COALESCE(acknowledged_at, ?),
                     completed_at = COALESCE(completed_at, ?)
                 WHERE tenant_id = ? AND id = ? AND platform = 'apple'
                   AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL",
            )
            .bind(&now_text)
            .bind(&now_text)
            .bind(tenant.as_str())
            .bind(command_id)
            .execute(&mut *tx)
            .await
            .db(OP)?;
        } else {
            let error = result.unwrap_or(status);
            crate::query::<D>(
                "UPDATE device_actions
                 SET acknowledged_at = COALESCE(acknowledged_at, ?),
                     failed_at = COALESCE(failed_at, ?), error = COALESCE(?, error)
                 WHERE tenant_id = ? AND id = ? AND platform = 'apple'
                   AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL",
            )
            .bind(&now_text)
            .bind(&now_text)
            .bind(error)
            .bind(tenant.as_str())
            .bind(command_id)
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    async fn apple_command_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<AppleCommandRecord>, Error> {
        const OP: &str = "list Apple commands";
        let sql = format!(
            "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands
             WHERE tenant_id = ? AND device_id = ?
             ORDER BY created_at ASC, id ASC"
        );
        let rows = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str())
            .bind(device_id)
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.iter()
            .map(|row| apple_command_from_row(row, OP))
            .collect()
    }

    async fn apple_apns_request_create(
        &self,
        request: NewAppleApnsRequest,
    ) -> Result<AppleApnsRequestRecord, Error> {
        const OP: &str = "create Apple APNs request";
        let record = AppleApnsRequestRecord {
            id: request.id,
            tenant_id: request.tenant_id,
            apple_id: request.apple_id,
            encrypted_key: request.encrypted_key,
            csr_der: request.csr_der,
            link_id: request.link_id,
            poll_token: request.poll_token,
            verification_url: request.verification_url,
            state: "pending".to_owned(),
            plist: None,
            certificate_pem: None,
            topic: None,
            fingerprint: None,
            not_before: None,
            not_after: None,
            created_by: request.created_by,
            imported_by: None,
            created_at: request.created_at,
            updated_at: request.created_at,
            completed_at: None,
        };
        let created_by = serde_json::to_string(&record.created_by).db(OP)?;
        crate::query::<D>(
            "INSERT INTO apple_apns_requests
                (id, tenant_id, apple_id, encrypted_key, csr_der, link_id, poll_token,
                 verification_url, state, created_by, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(record.id.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.apple_id.as_str())
        .bind(record.encrypted_key.as_str())
        .bind(record.csr_der.as_deref())
        .bind(record.link_id.as_deref())
        .bind(record.poll_token.as_deref())
        .bind(record.verification_url.as_deref())
        .bind(record.state.as_str())
        .bind(created_by)
        .bind(encode_ts(record.created_at))
        .bind(encode_ts(record.updated_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(record)
    }

    async fn apple_apns_request_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleApnsRequestRecord>, Error> {
        const OP: &str = "get Apple APNs request";
        load_apple_apns_request::<D, _>(&self.pool, tenant, id, OP).await
    }

    async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<AppleApnsRequestRecord>, Error> {
        const OP: &str = "list Apple APNs requests";
        let sql = format!(
            "SELECT {APPLE_APNS_COLUMNS} FROM apple_apns_requests
             WHERE tenant_id = ? ORDER BY created_at DESC, id DESC"
        );
        let rows = crate::query::<D>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(tenant.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.iter()
            .map(|row| apple_apns_request_from_row(row, OP))
            .collect()
    }

    async fn apple_apns_request_set_state(
        &self,
        tenant: &TenantId,
        id: &str,
        state: &str,
        plist: Option<&[u8]>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple APNs request state";
        let result = crate::query::<D>(
            "UPDATE apple_apns_requests SET state = ?, plist = ?, updated_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(state)
        .bind(plist)
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn apple_apns_request_complete(
        &self,
        tenant: &TenantId,
        id: &str,
        import: AppleApnsImport,
    ) -> Result<bool, Error> {
        const OP: &str = "complete Apple APNs request";
        let imported_by = serde_json::to_string(&import.imported_by).db(OP)?;
        let now_text = encode_ts(import.imported_at);
        let result = crate::query::<D>(
            "UPDATE apple_apns_requests SET
                state = 'imported', certificate_pem = ?, topic = ?, fingerprint = ?,
                not_before = ?, not_after = ?, imported_by = ?, completed_at = ?, updated_at = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(import.certificate_pem.as_str())
        .bind(import.topic.as_str())
        .bind(import.fingerprint.as_str())
        .bind(encode_ts(import.not_before))
        .bind(encode_ts(import.not_after))
        .bind(imported_by)
        .bind(&now_text)
        .bind(&now_text)
        .bind(tenant.as_str())
        .bind(id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }
}

async fn token_session_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    table: &str,
    id: &TokenId,
    secret_sha256: &[u8; 32],
) -> Result<Option<SessionRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "find session for token";
    let row = crate::query::<D>(sqlx::AssertSqlSafe(format!(
        "SELECT s.id, s.email, s.kind, s.principal, s.client_id, s.scopes, s.idp,
                        s.created_at, s.expires_at, s.revoked_at, t.secret_sha256
                 FROM {table} t JOIN sessions s ON s.id = t.session_id
                 WHERE t.id = ?"
    )))
    .bind(id.as_str())
    .fetch_optional(pool)
    .await
    .db(OP)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let stored = row.bytes(10).db(OP)?;
    if !constant_time_eq(&stored, secret_sha256) {
        return Ok(None);
    }
    session_from_row(&row, OP).map(Some)
}

async fn oauth_request_by_str_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    column: &str,
    value: &str,
) -> Result<Option<OAuthRequestRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "find oauth request";
    let row = crate::query::<D>(sqlx::AssertSqlSafe(format!(
        "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE {column} = ?"
    )))
    .bind(value)
    .fetch_optional(pool)
    .await
    .db(OP)?;
    row.map(|row| oauth_request_from_row(&row, OP)).transpose()
}

async fn oauth_request_by_hash_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    column: &str,
    hash: &[u8; 32],
) -> Result<Option<OAuthRequestRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "find oauth request";
    let row = crate::query::<D>(sqlx::AssertSqlSafe(format!(
        "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE {column} = ?"
    )))
    .bind(hash.to_vec())
    .fetch_optional(pool)
    .await
    .db(OP)?;
    row.map(|row| oauth_request_from_row(&row, OP)).transpose()
}

const OAUTH_REQUEST_COLUMNS: &str = "id, client_id, client_source, client_snapshot, redirect_uri, scopes, pkce_challenge, state, session_id, approved_by, status, code_hash, code_expires_at, device_code_hash, user_code, poll_interval, last_polled_at, issued_session_id, expires_at, created_at, approved_at, consumed_at";

fn oauth_request_from_row(
    row: &impl SqlRow,
    op: &'static str,
) -> Result<OAuthRequestRecord, Error> {
    let status = row.text(10).db(op)?;
    let source = row.text(2).db(op)?;
    let session_id = row.opt_text(8).db(op)?;
    let approved_by = row.opt_text(9).db(op)?;
    let expires_at = row.text(18).db(op)?;
    let code_expires_at = row.opt_text(12).db(op)?;
    let last_polled_at = row.opt_text(16).db(op)?;
    let issued_session_id = row.opt_text(17).db(op)?;
    Ok(OAuthRequestRecord {
        id: row.text(0).db(op)?.to_owned(),
        client_id: row.text(1).db(op)?.to_owned(),
        client_source: OAuthClientSource::parse(source)
            .ok_or_else(|| data_error(op, format!("invalid client source '{source}'")))?,
        client_snapshot: row.text(3).db(op)?.to_owned(),
        redirect_uri: row.opt_text(4).db(op)?.map(str::to_owned),
        scopes: row.text(5).db(op)?.to_owned(),
        pkce_challenge: row.opt_text(6).db(op)?.map(str::to_owned),
        state: row.opt_text(7).db(op)?.map(str::to_owned),
        session_id: session_id
            .map(|id| SessionId::parse(id).db(op))
            .transpose()?,
        approved_by: approved_by
            .map(|email| decode_email(email, op))
            .transpose()?,
        status: OAuthRequestStatus::parse(status)
            .ok_or_else(|| data_error(op, format!("invalid oauth status '{status}'")))?,
        code_hash: row.opt_bytes(11).db(op)?,
        code_expires_at: code_expires_at.map(|ts| decode_ts(ts, op)).transpose()?,
        device_code_hash: row.opt_bytes(13).db(op)?,
        user_code: row.opt_text(14).db(op)?.map(str::to_owned),
        poll_interval: row.opt_int(15).db(op)?,
        last_polled_at: last_polled_at.map(|ts| decode_ts(ts, op)).transpose()?,
        issued_session_id: issued_session_id
            .map(|id| SessionId::parse(id).db(op))
            .transpose()?,
        expires_at: decode_ts(expires_at, op)?,
    })
}

fn session_from_row(row: &impl SqlRow, op: &'static str) -> Result<SessionRecord, Error> {
    let kind = row.text(2).db(op)?;
    let principal = row.text(3).db(op)?;
    let created_at = row.text(7).db(op)?;
    let expires_at = row.text(8).db(op)?;
    let revoked_at = row.opt_text(9).db(op)?;
    Ok(SessionRecord {
        id: SessionId::parse(row.text(0).db(op)?).db(op)?,
        email: decode_email(row.text(1).db(op)?, op)?,
        kind: SessionKind::parse(kind)
            .ok_or_else(|| data_error(op, format!("invalid session kind '{kind}'")))?,
        principal: SessionPrincipal::parse(principal)
            .ok_or_else(|| data_error(op, format!("invalid principal '{principal}'")))?,
        client_id: row.text(4).db(op)?.to_owned(),
        scopes: row.text(5).db(op)?.to_owned(),
        idp: row.opt_text(6).db(op)?.map(str::to_owned),
        created_at: decode_ts(created_at, op)?,
        expires_at: decode_ts(expires_at, op)?,
        revoked_at: revoked_at.map(|ts| decode_ts(ts, op)).transpose()?,
    })
}

fn passkey_from_row(row: &impl SqlRow, op: &'static str) -> Result<PasskeyRecord, Error> {
    let email = row.text(1).db(op)?;
    let sign_count = row.int(3).db(op)?;
    Ok(PasskeyRecord {
        credential_id: row.text(0).db(op)?.to_owned(),
        email: decode_email(email, op)?,
        public_key: row.bytes(2).db(op)?,
        sign_count: u64::try_from(sign_count).unwrap_or(0),
        transports: row.opt_text(4).db(op)?.map(str::to_owned),
    })
}

async fn session_get_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    id: &SessionId,
) -> Result<Option<SessionRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "get session";
    let row = crate::query::<D>(
        "SELECT id, email, kind, principal, client_id, scopes, idp, created_at,
                            expires_at, revoked_at
                     FROM sessions WHERE id = ?",
    )
    .bind(id.as_str())
    .fetch_optional(pool)
    .await
    .db(OP)?;
    row.map(|row| session_from_row(&row, OP)).transpose()
}

async fn session_revoke_by_id_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    id: &SessionId,
    now: Timestamp,
) -> Result<bool, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "revoke session";
    let result =
        crate::query::<D>("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(encode_ts(now))
            .bind(id.as_str())
            .execute(pool)
            .await
            .db(OP)?;
    Ok(result.rows_affected() > 0)
}

async fn oauth_request_create_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    request: NewOAuthRequest,
) -> Result<(), Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "create oauth request";
    crate::query::<D>(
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
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn oauth_request_approve_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    id: &str,
    session_id: &SessionId,
    email: &Email,
    code_hash: Option<&[u8; 32]>,
    code_expires_at: Option<Timestamp>,
    now: Timestamp,
) -> Result<Option<OAuthRequestRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "approve oauth request";
    let status = if code_hash.is_some() {
        OAuthRequestStatus::CodeIssued
    } else {
        OAuthRequestStatus::Approved
    };
    let result = crate::query::<D>(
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
    .execute(pool)
    .await
    .db(OP)?;
    if result.rows_affected() == 0 {
        return Ok(None);
    }
    oauth_request_by_str_sql::<D>(pool, "id", id).await
}

async fn oauth_request_deny_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    id: &str,
    session_id: &SessionId,
    now: Timestamp,
) -> Result<Option<OAuthRequestRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "deny oauth request";
    let result = crate::query::<D>(
        "UPDATE oauth_requests
                     SET status = 'denied', session_id = ?, approved_at = ?
                     WHERE id = ? AND status = 'pending' AND expires_at > ?",
    )
    .bind(session_id.as_str())
    .bind(encode_ts(now))
    .bind(id)
    .bind(encode_ts(now))
    .execute(pool)
    .await
    .db(OP)?;
    if result.rows_affected() == 0 {
        return Ok(None);
    }
    oauth_request_by_str_sql::<D>(pool, "id", id).await
}

async fn oauth_request_consume_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    id: &str,
    issued_session_id: &SessionId,
    now: Timestamp,
) -> Result<Option<OAuthRequestRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "consume oauth request";
    let result = crate::query::<D>(
                    "UPDATE oauth_requests
                     SET status = 'consumed', consumed_at = ?, issued_session_id = ?
                     WHERE id = ? AND status IN ('approved', 'code_issued') AND consumed_at IS NULL",
                )
                .bind(encode_ts(now))
                .bind(issued_session_id.as_str())
                .bind(id)
                .execute(pool)
                .await
                .db(OP)?;
    if result.rows_affected() == 0 {
        return Ok(None);
    }
    oauth_request_by_str_sql::<D>(pool, "id", id).await
}

async fn oauth_request_touch_poll_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    id: &str,
    at: Timestamp,
) -> Result<(), Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "update oauth poll time";
    crate::query::<D>("UPDATE oauth_requests SET last_polled_at = ? WHERE id = ?")
        .bind(encode_ts(at))
        .bind(id)
        .execute(pool)
        .await
        .db(OP)?;
    Ok(())
}

async fn oauth_client_create_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    client: NewOAuthClient,
) -> Result<(), Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "create oauth client";
    crate::query::<D>(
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
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn oauth_client_get_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    client_id: &str,
) -> Result<Option<OAuthClientRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "get oauth client";
    let row = crate::query_as::<D, (String, String, String)>(
        "SELECT client_id, metadata, redirect_uris FROM oauth_clients WHERE client_id = ?",
    )
    .bind(client_id)
    .fetch_optional(pool)
    .await
    .db(OP)?;
    Ok(
        row.map(|(client_id, metadata, redirect_uris)| OAuthClientRecord {
            client_id,
            metadata,
            redirect_uris,
        }),
    )
}

async fn oauth_client_count_sql<D: SqlDatabase>(pool: &Pool<D::Db>) -> Result<u64, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "count oauth clients";
    let count: i64 = crate::query_scalar::<D, _>("SELECT COUNT(*) FROM oauth_clients")
        .fetch_one(pool)
        .await
        .db(OP)?;
    Ok(u64::try_from(count).unwrap_or(0))
}

async fn passkey_create_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    passkey: NewPasskey,
) -> Result<(), Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "create passkey";
    crate::query::<D>(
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
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn passkey_list_for_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    email: &Email,
) -> Result<Vec<PasskeyRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "list passkeys";
    let rows = crate::query::<D>(
        "SELECT credential_id, email, public_key, sign_count, transports
                     FROM passkeys WHERE email = ? ORDER BY created_at",
    )
    .bind(email.as_str())
    .fetch_all(pool)
    .await
    .db(OP)?;
    rows.iter().map(|row| passkey_from_row(row, OP)).collect()
}

async fn passkey_get_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    credential_id: &str,
) -> Result<Option<PasskeyRecord>, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "get passkey";
    let row = crate::query::<D>(
        "SELECT credential_id, email, public_key, sign_count, transports
                     FROM passkeys WHERE credential_id = ?",
    )
    .bind(credential_id)
    .fetch_optional(pool)
    .await
    .db(OP)?;
    row.as_ref()
        .map(|row| passkey_from_row(row, OP))
        .transpose()
}

async fn passkey_update_use_sql<D: SqlDatabase>(
    pool: &Pool<D::Db>,
    credential_id: &str,
    sign_count: u64,
    now: Timestamp,
) -> Result<bool, Error>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    const OP: &str = "update passkey use";
    let result = crate::query::<D>(
        "UPDATE passkeys SET sign_count = ?, last_used_at = ? WHERE credential_id = ?",
    )
    .bind(i64::try_from(sign_count).unwrap_or(0))
    .bind(encode_ts(now))
    .bind(credential_id)
    .execute(pool)
    .await
    .db(OP)?;
    Ok(result.rows_affected() > 0)
}
