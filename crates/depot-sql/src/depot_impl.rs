//! Shared SQL depot implementation for tenants, auth, deployments and devices.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::marker::PhantomData;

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

use crate::query::{Bind, SqlText};
use crate::rows::SqlRecord;
use crate::{
    DbResult, RowsAffected, SqlDatabase, SqlDepot, SqlRow, Text, data_error, decode_ts, encode_ts,
    opt_ts,
};

type Result<T, E = Error> = std::result::Result<T, E>;

/// Roll back the active transaction and return an expected outcome.
macro_rules! rollback_return {
    ($tx:expr, $op:expr, $value:expr) => {{
        $tx.rollback().await.db($op)?;
        return Ok($value);
    }};
}

/// Bind a record's fields in declaration order for SQL placeholder lists.
macro_rules! bind_fields {
    ($ty:ty { $($field:ident)* }) => {
        impl Bind for &$ty {
            fn bind_into(self, params: &mut Vec<crate::query::Param>) {
                $(Bind::bind_into(&self.$field, params);)*
            }
        }
    };
}

bind_fields! {
    IssuedCertificateRecord {
        id tenant_id device_id serial issuer_id kind certificate_chain_pem
        csr_public_key_sha256 issued_at expires_at activated_at retired_at revoked_at
    }
}
bind_fields! {
    AppleEnrollmentRecord {
        id tenant_id token_sha256 expires_at max_devices created_at
    }
}
bind_fields! {
    AppleCommandRecord {
        id tenant_id device_id user_id command_type payload state created_at
    }
}
bind_fields! {
    AppleIssuedCertificateRecord {
        id tenant_id device_id serial issuer_id certificate_chain_pem issued_at expires_at
    }
}
bind_fields! {
    NewAppleScepChallenge {
        challenge_sha256 tenant_id enrollment_id expires_at created_at
    }
}
bind_fields! {
    NewEnrollmentToken {
        token_sha256 tenant_id mode expires_at created_at
    }
}
bind_fields! {
    NewEnrollmentSession {
        id tenant_id mode csr_public_key_sha256 pkce_challenge state
        token_sha256 email expires_at created_at
    }
}
bind_fields! {
    NewAppleUserChannel {
        tenant_id device_id user_id enrollment_id user_short_name user_long_name
        topic push_token push_magic configured now now
    }
}
bind_fields! {
    NewAppleCa {
        tenant_id issuer_id generation cert_pem key_storage_key created_at not_after
    }
}

bind_fields! {
    NewDeviceAction {
        id tenant_id device_id platform action_type parameters encrypted_secret requested_at requested_by
    }
}
bind_fields! {
    AppleApnsRequestRecord {
        id tenant_id apple_id encrypted_key csr_der link_id poll_token verification_url
        state created_by created_at updated_at
    }
}
bind_fields! {
    NewSession {
        session_id email created_at session_expires_at kind principal client_id scopes idp
    }
}
bind_fields! {
    NewOAuthRequest {
        id client_id client_source client_snapshot redirect_uri scopes pkce_challenge state
        device_code_hash user_code poll_interval expires_at created_at
    }
}
bind_fields! {
    NewOAuthClient {
        client_id metadata redirect_uris registered_ip created_at created_at
    }
}
bind_fields! {
    NewPasskey {
        credential_id email public_key sign_count transports aaguid name created_at
    }
}

bind_fields! {
    DeviceRecord {
        id tenant_id mode state facts manifest_token last_status_token statuses last_error
        current_certificate_id pending_certificate_id csr_public_key_sha256 approved_by
        enrolled_at last_check_in_at created_at
    }
}

bind_fields! {
    AppleAuthenticateInput {
        new_device_id tenant_id udid enrollment_id serial_number device_name model
        model_identifier product_name os_version build_version certificate_id now now
    }
}

bind_fields! {
    AppleTokenUpdateInput {
        topic token push_magic unlock_token now now
    }
}
bind_fields! {
    AppleApnsImport {
        certificate_pem topic fingerprint not_before not_after imported_by imported_at imported_at
    }
}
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
type TokenAuthRow = (
    String,
    String,
    Vec<u8>,
    String,
    Option<String>,
    Option<String>,
    String,
);

const DEVICE_ACTION_COLUMNS: &str = "id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error";
const SESSION_COLUMNS: &str = "id, tenant_id, mode, csr_public_key_sha256, pkce_challenge, state, token_sha256, email, code_sha256, approver, expires_at, approved_at, consumed_at, device_id, certificate_id, created_at";
const OAUTH_REQUEST_COLUMNS: &str = "id, client_id, client_source, client_snapshot, redirect_uri, scopes, pkce_challenge, state, session_id, approved_by, status, code_hash, code_expires_at, device_code_hash, user_code, poll_interval, last_polled_at, issued_session_id, expires_at, created_at, approved_at, consumed_at";

const ANDROID_DEVICE_DELETES: &[&str] = &[
    "DELETE FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = 'android'",
    "DELETE FROM issued_certificates WHERE tenant_id = ? AND device_id = ?",
    "DELETE FROM wake_rows WHERE tenant_id = ? AND device_id = ?",
    "DELETE FROM devices WHERE tenant_id = ? AND id = ?",
];
const APPLE_DEVICE_DELETES: &[&str] = &[
    "DELETE FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = 'apple'",
    "DELETE FROM apple_user_channels WHERE tenant_id = ? AND device_id = ?",
    "DELETE FROM apple_commands WHERE tenant_id = ? AND device_id = ?",
    "DELETE FROM apple_issued_certificates WHERE tenant_id = ? AND device_id = ?",
    "DELETE FROM apple_devices WHERE tenant_id = ? AND id = ?",
];
const ANDROID_UNENROLL_COMPLETE_SQL: &str = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?), acknowledged_at = COALESCE(acknowledged_at, ?), completed_at = COALESCE(completed_at, ?) WHERE tenant_id = ? AND device_id = ? AND platform = 'android' AND action_type IN ('unenroll', 'wipe') AND cancelled_at IS NULL AND failed_at IS NULL AND completed_at IS NULL";
const SESSION_FOR_TOKEN_SELECT: &str = "SELECT s.id, s.email, s.kind, s.principal, s.client_id, s.scopes, s.idp, s.created_at, s.expires_at, s.revoked_at, t.secret_sha256";

fn parse_version(value: i64, op: &'static str) -> Result<DeploymentVersion> {
    let value = u32::try_from(value)
        .map_err(|_| data_error(op, format!("invalid deployment version {value}")))?;
    DeploymentVersion::new(value).db(op)
}

fn opt_version(value: Option<i64>, op: &'static str) -> Result<Option<DeploymentVersion>> {
    value.map(|value| parse_version(value, op)).transpose()
}

fn decode_size(value: i64, op: &'static str) -> Result<u64> {
    u64::try_from(value).map_err(|_| data_error(op, format!("invalid file size {value}")))
}

fn decode_u32(value: i64, op: &'static str) -> Result<u32> {
    u32::try_from(value).map_err(|_| data_error(op, format!("invalid unsigned integer {value}")))
}

fn opt_u32(value: Option<i64>, op: &'static str) -> Result<Option<u32>> {
    value.map(|value| decode_u32(value, op)).transpose()
}

fn decode_mode(value: &str, op: &'static str) -> Result<ManagementMode> {
    match value {
        "work_profile" => Ok(ManagementMode::WorkProfile),
        "device_owner" => Ok(ManagementMode::DeviceOwner),
        other => Err(data_error(op, format!("invalid management mode '{other}'"))),
    }
}

fn decode_device_state(value: &str, op: &'static str) -> Result<DeviceState> {
    DeviceState::parse(value)
        .ok_or_else(|| data_error(op, format!("invalid device state '{value}'")))
}

fn decode_certificate_kind(value: &str, op: &'static str) -> Result<CertificateKind> {
    CertificateKind::parse(value)
        .ok_or_else(|| data_error(op, format!("invalid certificate kind '{value}'")))
}

fn decode_device_platform(value: &str, op: &'static str) -> Result<DevicePlatform> {
    DevicePlatform::parse(value)
        .ok_or_else(|| data_error(op, format!("invalid device platform '{value}'")))
}

fn decode_apple_device_state(value: &str, op: &'static str) -> Result<AppleDeviceState> {
    AppleDeviceState::parse(value)
        .ok_or_else(|| data_error(op, format!("invalid Apple device state '{value}'")))
}

fn wake_reason_str(reason: WakeReason) -> &'static str {
    match reason {
        WakeReason::DesiredStateChanged => "desired_state_changed",
        WakeReason::CommandQueued => "command_queued",
        WakeReason::CertificateRevoked => "certificate_revoked",
        WakeReason::Unenrolled => "unenrolled",
    }
}

fn encode_warnings(warnings: &[Issue], op: &'static str) -> Result<String> {
    serde_json::to_string(warnings).db(op)
}

fn decode_warnings(raw: Option<Text>, op: &'static str) -> Result<Vec<Issue>> {
    let Some(raw) = raw.filter(|raw| !raw.as_str().is_empty()) else {
        return Ok(Vec::new());
    };
    serde_json::from_str(raw.as_str()).db(op)
}

fn stale_base_warning(base: Option<DeploymentVersion>, active: Option<DeploymentVersion>) -> Issue {
    let show = |version: Option<DeploymentVersion>| {
        version
            .map(|v| v.to_string())
            .unwrap_or_else(|| "none".to_owned())
    };
    Issue {
        code: "stale-base".to_owned(),
        pointer: "/base".to_owned(),
        message: format!(
            "the active deployment changed since this one was created (base {}, active {})",
            show(base),
            show(active)
        ),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (l, r)| diff | (l ^ r)) == 0
}

fn placeholders(count: usize) -> String {
    vec!["?"; count].join(", ")
}

fn row_placeholders(rows: usize, columns: usize) -> String {
    let row = format!("({})", placeholders(columns));
    vec![row; rows].join(", ")
}

fn sorted_unique<T: Ord>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    items
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn decode_secret_ref(name: Text, version: i64, op: &'static str) -> Result<SecretRef> {
    let name = SecretName::parse(&name).db(op)?;
    let version = u32::try_from(version)
        .map_err(|_| data_error(op, format!("invalid secret version {version}")))?;
    SecretRef::new(name, version).map_err(|error| data_error(op, error.to_string()))
}

fn issued_certificate(certificate: NewIssuedCertificate) -> IssuedCertificateRecord {
    IssuedCertificateRecord {
        id: certificate.id,
        tenant_id: certificate.tenant_id,
        device_id: certificate.device_id,
        serial: certificate.serial,
        issuer_id: certificate.issuer_id,
        kind: certificate.kind,
        certificate_chain_pem: certificate.certificate_chain_pem,
        csr_public_key_sha256: certificate.csr_public_key_sha256,
        issued_at: certificate.issued_at,
        expires_at: certificate.expires_at,
        activated_at: certificate.activated_at,
        retired_at: None,
        revoked_at: None,
    }
}

fn deployment_from_row(
    row: DeploymentRow,
    active_version: Option<DeploymentVersion>,
    op: &'static str,
) -> Result<Deployment> {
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
    let version = parse_version(version, op)?;
    Ok(Deployment {
        version,
        status: match status.as_str() {
            "pending" => DeploymentStatus::Pending,
            "approved" => DeploymentStatus::Approved,
            other => {
                return Err(data_error(
                    op,
                    format!("invalid deployment status '{other}'"),
                ));
            }
        },
        active: active_version == Some(version),
        base: opt_version(base, op)?,
        message: message.map(Text::into_string),
        created_at: decode_ts(&created_at, op)?,
        created_by: serde_json::from_str(&created_by).db(op)?,
        approved_at: opt_ts(approved_at, op)?,
        approved_by: approved_by
            .map(|value| serde_json::from_str(&value).db(op))
            .transpose()?,
        warnings: decode_warnings(warnings, op)?,
    })
}

/// Records decoded from a backend row, with the operation attached for errors.
trait FromRecord: Sized {
    fn from_record<R: SqlRow>(row: &R, operation: &'static str) -> Result<Self>;
}

macro_rules! from_record {
    ($ty:ty, |$r:ident, $op:ident| $body:block) => {
        impl FromRecord for $ty {
            fn from_record<R: SqlRow>(row: &R, op: &'static str) -> Result<Self> {
                let $r = SqlRecord::new(row, op);
                let $op = op;
                let _ = $op;
                $body
            }
        }
    };
}

macro_rules! record_fields {
    ($ty:ty, $r:ident, $op:ident, { $($field:ident: $value:expr),* $(,)? }) => {
        from_record! { $ty, |$r, $op| { Ok(Self { $($field: $value),* }) } }
    };
}

record_fields! { DeviceRecord, r, op, {
        id: DeviceId::new(r.string(0)?),
        tenant_id: r.tenant_id(1)?,
        mode: decode_mode(r.text(2)?, op)?,
        state: decode_device_state(r.text(3)?, op)?,
        facts: serde_json::from_str(r.text(4)?).db(op)?,
        manifest_token: r.opt_sha256(5)?,
        last_status_token: r.opt_sha256(6)?,
        statuses: serde_json::from_str(r.text(7)?).db(op)?,
        last_error: r.opt_string(8)?,
        current_certificate_id: r.opt_text(9)?.map(|id| CertificateId::new(id.to_owned())),
        pending_certificate_id: r.opt_text(10)?.map(|id| CertificateId::new(id.to_owned())),
        csr_public_key_sha256: r.opt_string(11)?,
        approved_by: r.opt_email(12)?,
        enrolled_at: r.ts(13)?,
        last_check_in_at: r.opt_ts(14)?,
        created_at: r.ts(15)?,
} }

record_fields! { DeviceActionRecord, r, op, {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        device_id: r.string(2)?,
        platform: decode_device_platform(r.text(3)?, op)?,
        action_type: r.string(4)?,
        parameters: r.string(5)?,
        encrypted_secret: r.opt_string(6)?,
        requested_at: r.ts(7)?,
        requested_by: serde_json::from_str(r.text(8)?).db(op)?,
        delivered_at: r.opt_ts(9)?,
        acknowledged_at: r.opt_ts(10)?,
        completed_at: r.opt_ts(11)?,
        cancelled_at: r.opt_ts(12)?,
        failed_at: r.opt_ts(13)?,
        error: r.opt_string(14)?,
} }

record_fields! { IssuedCertificateRecord, r, op, {
        id: CertificateId::new(r.string(0)?),
        tenant_id: r.tenant_id(1)?,
        device_id: r.opt_text(2)?.map(|id| DeviceId::new(id.to_owned())),
        serial: r.string(3)?,
        issuer_id: r.string(4)?,
        kind: decode_certificate_kind(r.text(5)?, op)?,
        certificate_chain_pem: r.string(6)?,
        csr_public_key_sha256: r.opt_string(7)?,
        issued_at: r.ts(8)?,
        expires_at: r.ts(9)?,
        activated_at: r.opt_ts(10)?,
        retired_at: r.opt_ts(11)?,
        revoked_at: r.opt_ts(12)?,
} }

record_fields! { EnrollmentSessionRecord, r, op, {
        id: EnrollmentSessionId::new(r.string(0)?),
        tenant_id: r.tenant_id(1)?,
        mode: decode_mode(r.text(2)?, op)?,
        csr_public_key_sha256: r.string(3)?,
        pkce_challenge: r.string(4)?,
        state: r.string(5)?,
        token_sha256: r.opt_bytes(6)?,
        email: r.opt_email(7)?,
        code_sha256: r.opt_bytes(8)?,
        approver: r.opt_email(9)?,
        expires_at: r.ts(10)?,
        approved_at: r.opt_ts(11)?,
        consumed_at: r.opt_ts(12)?,
        device_id: r.opt_text(13)?.map(|id| DeviceId::new(id.to_owned())),
        certificate_id: r.opt_text(14)?.map(|id| CertificateId::new(id.to_owned())),
        created_at: r.ts(15)?,
} }

record_fields! { AppleDeviceRecord, r, op, {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        udid: r.string(2)?,
        enrollment_id: r.opt_string(3)?,
        serial_number: r.opt_string(4)?,
        device_name: r.opt_string(5)?,
        model: r.opt_string(6)?,
        model_identifier: r.opt_string(7)?,
        product_name: r.opt_string(8)?,
        os_version: r.opt_string(9)?,
        build_version: r.opt_string(10)?,
        supervised: r.opt_int(24)?.map(|value| value != 0),
        state: decode_apple_device_state(r.text(11)?, op)?,
        certificate_id: r.opt_string(12)?,
        topic: r.opt_string(13)?,
        push_token: r.opt_bytes(14)?,
        push_magic: r.opt_string(15)?,
        unlock_token: r.opt_bytes(16)?,
        bootstrap_token: r.opt_bytes(17)?,
        facts: r.string(18)?,
        manifest_token: r.opt_sha256(19)?,
        last_check_in_at: r.opt_ts(20)?,
        enrolled_at: r.opt_ts(21)?,
        unenrolled_at: r.opt_ts(22)?,
        created_at: r.ts(23)?,
} }

record_fields! { AppleUserChannelRecord, r, op, {
        tenant_id: r.tenant_id(0)?,
        device_id: r.string(1)?,
        user_id: r.string(2)?,
        enrollment_id: r.opt_string(3)?,
        user_short_name: r.opt_string(4)?,
        user_long_name: r.opt_string(5)?,
        topic: r.opt_string(6)?,
        push_token: r.opt_bytes(7)?,
        push_magic: r.opt_string(8)?,
        configured: r.int(9)? != 0,
        updated_at: r.ts(10)?,
        created_at: r.ts(11)?,
} }

record_fields! { AppleEnrollmentRecord, r, op, {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        token_sha256: r.bytes(2)?,
        expires_at: r.ts(3)?,
        max_devices: opt_u32(r.opt_int(4)?, op)?,
        created_at: r.ts(5)?,
} }

record_fields! { AppleScepChallengeRecord, r, op, {
        challenge_sha256: r.bytes(0)?,
        tenant_id: r.tenant_id(1)?,
        enrollment_id: r.string(2)?,
        expires_at: r.ts(3)?,
        consumed_at: r.opt_ts(4)?,
        created_at: r.ts(5)?,
} }

record_fields! { AppleCaRecord, r, op, {
        tenant_id: r.tenant_id(0)?,
        issuer_id: r.string(1)?,
        generation: decode_u32(r.int(2)?, op)?,
        cert_pem: r.string(3)?,
        key_storage_key: r.string(4)?,
        created_at: r.ts(5)?,
        not_after: r.ts(6)?,
        retired_at: r.opt_ts(7)?,
        is_current: r.int(8)? != 0,
} }

record_fields! { AppleIssuedCertificateRecord, r, op, {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        device_id: r.opt_string(2)?,
        serial: r.string(3)?,
        issuer_id: r.string(4)?,
        certificate_chain_pem: r.string(5)?,
        issued_at: r.ts(6)?,
        expires_at: r.ts(7)?,
        revoked_at: r.opt_ts(8)?,
} }

record_fields! { AppleCommandRecord, r, op, {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        device_id: r.string(2)?,
        user_id: r.opt_string(3)?,
        command_type: r.string(4)?,
        payload: r.string(5)?,
        state: r.string(6)?,
        created_at: r.ts(7)?,
        delivered_at: r.opt_ts(8)?,
        acknowledged_at: r.opt_ts(9)?,
        result: r.opt_string(10)?,
} }

record_fields! { AppleApnsRequestRecord, r, op, {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        apple_id: r.string(2)?,
        encrypted_key: r.string(3)?,
        csr_der: r.opt_bytes(4)?,
        link_id: r.opt_string(5)?,
        poll_token: r.opt_string(6)?,
        verification_url: r.opt_string(7)?,
        state: r.string(8)?,
        plist: r.opt_bytes(9)?,
        certificate_pem: r.opt_string(10)?,
        topic: r.opt_string(11)?,
        fingerprint: r.opt_string(12)?,
        not_before: r.opt_ts(13)?,
        not_after: r.opt_ts(14)?,
        created_by: serde_json::from_str(r.text(15)?).db(op)?,
        imported_by: r
            .opt_text(16)?
            .map(|value| serde_json::from_str(value).db(op))
            .transpose()?,
        created_at: r.ts(17)?,
        updated_at: r.ts(18)?,
        completed_at: r.opt_ts(19)?,
} }

from_record! { OAuthRequestRecord, |r, op| {
    let source = r.text(2)?;
    let status = r.text(10)?;
    Ok(Self {
        id: r.string(0)?,
        client_id: r.string(1)?,
        client_source: OAuthClientSource::parse(source)
            .ok_or_else(|| data_error(op, format!("invalid client source '{source}'")))?,
        client_snapshot: r.string(3)?,
        redirect_uri: r.opt_string(4)?,
        scopes: r.string(5)?,
        pkce_challenge: r.opt_string(6)?,
        state: r.opt_string(7)?,
        session_id: r
            .opt_text(8)?
            .map(|id| SessionId::parse(id).db(op))
            .transpose()?,
        approved_by: r.opt_email(9)?,
        status: OAuthRequestStatus::parse(status)
            .ok_or_else(|| data_error(op, format!("invalid oauth status '{status}'")))?,
        code_hash: r.opt_bytes(11)?,
        code_expires_at: r.opt_ts(12)?,
        device_code_hash: r.opt_bytes(13)?,
        user_code: r.opt_string(14)?,
        poll_interval: r.opt_int(15)?,
        last_polled_at: r.opt_ts(16)?,
        issued_session_id: r
            .opt_text(17)?
            .map(|id| SessionId::parse(id).db(op))
            .transpose()?,
        expires_at: r.ts(18)?,
    })

} }

from_record! { SessionRecord, |r, op| {
    let kind = r.text(2)?;
    let principal = r.text(3)?;
    Ok(Self {
        id: SessionId::parse(r.text(0)?).db(op)?,
        email: Email::parse(r.text(1)?).db(op)?,
        kind: SessionKind::parse(kind)
            .ok_or_else(|| data_error(op, format!("invalid session kind '{kind}'")))?,
        principal: SessionPrincipal::parse(principal)
            .ok_or_else(|| data_error(op, format!("invalid principal '{principal}'")))?,
        client_id: r.string(4)?,
        scopes: r.string(5)?,
        idp: r.opt_string(6)?,
        created_at: r.ts(7)?,
        expires_at: r.ts(8)?,
        revoked_at: r.opt_ts(9)?,
    })

} }

record_fields! { PasskeyRecord, r, op, {
        credential_id: r.string(0)?,
        email: Email::parse(r.text(1)?).db(op)?,
        public_key: r.bytes(2)?,
        sign_count: u64::try_from(r.int(3)?).unwrap_or(0),
        transports: r.opt_string(4)?,
} }

from_record! { Tenant, |r, op| {
    let deleted_at = r.opt_ts(4)?;
    Ok(Self {
        id: r.tenant_id(0)?,
        name: r.string(1)?,
        created_at: r.ts(2)?,
        active_deployment: opt_version(r.opt_int(3)?, op)?,
        deleted_at,
        restore_by: deleted_at.map(|deleted_at| deleted_at.add_days(30)),
    })
} }

from_record! { EnrollmentTokenRecord, |r, op| {
    Ok(Self {
        token_sha256: r.bytes(0)?,
        tenant_id: r.tenant_id(1)?,
        mode: r.opt_text(2)?.map(|value| decode_mode(value, op)).transpose()?,
        expires_at: r.ts(3)?,
        consumed_at: r.opt_ts(4)?,
        created_at: r.ts(5)?,
    })
} }

from_record! { WakeRow, |r, op| {
    Ok(Self {
        id: r.int(0)?,
        tenant_id: r.tenant_id(1)?,
        device_id: DeviceId::new(r.string(2)?),
        reason: match r.text(3)? {
            "desired_state_changed" => WakeReason::DesiredStateChanged,
            "command_queued" => WakeReason::CommandQueued,
            "certificate_revoked" => WakeReason::CertificateRevoked,
            "unenrolled" => WakeReason::Unenrolled,
            other => return Err(data_error(op, format!("invalid wake reason '{other}'"))),
        },
        created_at: r.ts(4)?,
    })
} }

from_record! { OAuthClientRecord, |r, _op| {
    Ok(Self {
        client_id: r.string(0)?,
        metadata: r.string(1)?,
        redirect_uris: r.string(2)?,
    })
} }

from_record! { PkiStateRecord, |r, _op| {
    Ok(Self {
        key: r.string(0)?,
        value: r.string(1)?,
        updated_at: r.ts(2)?,
    })
} }

from_record! { TokenInfo, |r, op| {
    Ok(Self {
        id: TokenId::parse(r.text(0)?).db(op)?,
        expires_at: r.ts(1)?,
        last_used_at: r.opt_ts(2)?,
    })
} }

from_record! { FileInfo, |r, op| {
    Ok(Self {
        sha256: r.sha256(0)?,
        size: decode_size(r.int(1)?, op)?,
    })
} }

#[derive(Clone, Copy)]
enum TokenTable {
    Access,
    Refresh,
}

impl TokenTable {
    fn name(self) -> &'static str {
        match self {
            Self::Access => "api_tokens",
            Self::Refresh => "refresh_tokens",
        }
    }
}

#[derive(Clone, Copy)]
enum OAuthColumn {
    Id,
    UserCode,
    CodeHash,
    DeviceCodeHash,
}

impl OAuthColumn {
    fn name(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::UserCode => "user_code",
            Self::CodeHash => "code_hash",
            Self::DeviceCodeHash => "device_code_hash",
        }
    }
}

impl<D: SqlDatabase> SqlDepot<D>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    /// Open the database named by a URL and apply pending migrations.
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = D::connect(url).await?;
        let depot = Self {
            pool,
            marker: PhantomData,
        };
        depot.migrate().await?;
        Ok(depot)
    }

    pub fn pool(&self) -> &Pool<D::Db> {
        &self.pool
    }

    pub(crate) async fn begin(
        &self,
        operation: &'static str,
    ) -> Result<sqlx::Transaction<'static, D::Db>> {
        self.pool.begin_with(D::BEGIN_SQL).await.db(operation)
    }

    async fn migrate(&self) -> Result<()> {
        const OP: &str = "migrate depot";
        sqlx::query(D::SCHEMA_TABLE_SQL)
            .execute(&self.pool)
            .await
            .db(OP)?;
        let applied: HashSet<i64> =
            crate::query_as::<D, _>("SELECT version FROM schema_migrations")
                .fetch_all(&self.pool)
                .await
                .db(OP)?
                .into_iter()
                .collect();
        for (version, sql) in D::MIGRATIONS {
            if applied.contains(version) {
                continue;
            }
            let mut tx = self.begin(OP).await?;
            sqlx::raw_sql(*sql).execute(&mut *tx).await.db(OP)?;
            crate::query::<D>("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")
                .bind_all((*version, encode_ts(Timestamp::now())))
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
        }
        if let Some(sql) = D::AFTER_MIGRATE_SQL {
            sqlx::query(sql).execute(&self.pool).await.db(OP)?;
        }
        Ok(())
    }

    async fn exec<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<u64> {
        Ok(crate::query::<D>(sql)
            .bind_all(binds)
            .execute(executor)
            .await
            .db(operation)?
            .rows_affected())
    }

    async fn exec_bool<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<bool> {
        Ok(self.exec(executor, operation, sql, binds).await? > 0)
    }

    async fn exec_void<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<()> {
        self.exec(executor, operation, sql, binds).await?;
        Ok(())
    }

    async fn opt<'e, T: crate::FromSqlRow>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<Option<T>> {
        crate::query_as::<D, T>(sql)
            .bind_all(binds)
            .fetch_optional(executor)
            .await
            .db(operation)
    }

    async fn all<'e, T: crate::FromSqlRow>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<Vec<T>> {
        crate::query_as::<D, T>(sql)
            .bind_all(binds)
            .fetch_all(executor)
            .await
            .db(operation)
    }

    async fn one<'e, T: crate::FromSqlRow>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<T> {
        crate::query_as::<D, T>(sql)
            .bind_all(binds)
            .fetch_one(executor)
            .await
            .db(operation)
    }

    async fn row_opt<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<Option<<D::Db as Database>::Row>> {
        crate::query::<D>(sql)
            .bind_all(binds)
            .fetch_optional(executor)
            .await
            .db(operation)
    }

    async fn record_opt<'e, T: FromRecord>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<Option<T>> {
        match self.row_opt(executor, operation, sql, binds).await? {
            Some(row) => Ok(Some(T::from_record(&row, operation)?)),
            None => Ok(None),
        }
    }

    async fn records<'e, T: FromRecord>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<Vec<T>> {
        let rows = crate::query::<D>(sql)
            .bind_all(binds)
            .fetch_all(executor)
            .await
            .db(operation)?;
        rows.iter()
            .map(|row| T::from_record(row, operation))
            .collect()
    }

    async fn active_version_raw<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        tenant: &TenantId,
    ) -> Result<Option<i64>> {
        let sql = "SELECT active_version FROM tenants WHERE id = ?";
        let row: Option<(Option<i64>,)> = self.opt(executor, operation, sql, tenant).await?;
        Ok(row.and_then(|(version,)| version))
    }

    async fn run_deletes<'e>(
        &self,
        tx: &mut sqlx::Transaction<'e, D::Db>,
        operation: &'static str,
        statements: &[&'static str],
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<()> {
        for sql in statements {
            let binds = (tenant, device_id);
            self.exec(&mut **tx, operation, *sql, binds).await?;
        }
        Ok(())
    }

    async fn load_deployment_row<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        tenant: &TenantId,
        version: i64,
    ) -> Result<Option<DeploymentRow>> {
        const SQL: &str = "SELECT version, status, base_version, message, created_at, created_by, approved_at, approved_by, warnings FROM deployments WHERE tenant_id = ? AND version = ?";
        self.opt(executor, operation, SQL, (tenant, version)).await
    }

    async fn load_device_action<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        operation: &'static str,
    ) -> Result<Option<DeviceActionRecord>> {
        let sql = "SELECT id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error FROM device_actions WHERE tenant_id = ? AND device_id = ? AND id = ?";
        let binds = (tenant, device_id, id);
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_device<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        id: &DeviceId,
        operation: &'static str,
    ) -> Result<Option<DeviceRecord>> {
        let sql = "SELECT id, tenant_id, mode, state, facts, manifest_token, last_status_token, statuses, last_error, current_certificate_id, pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at, last_check_in_at, created_at FROM devices WHERE tenant_id = ? AND id = ?";
        let binds = (tenant, id.as_str());
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_certificate<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        id: &CertificateId,
        operation: &'static str,
    ) -> Result<Option<IssuedCertificateRecord>> {
        let sql = "SELECT id, tenant_id, device_id, serial, issuer_id, kind, certificate_chain_pem, csr_public_key_sha256, issued_at, expires_at, activated_at, retired_at, revoked_at FROM issued_certificates WHERE tenant_id = ? AND id = ?";
        let binds = (tenant, id.as_str());
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_session<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        id: &EnrollmentSessionId,
        lock: &str,
        operation: &'static str,
    ) -> Result<Option<EnrollmentSessionRecord>> {
        let sql = format!("SELECT {SESSION_COLUMNS} FROM enrollment_sessions WHERE id = ?{lock}");
        self.record_opt(executor, operation, sql, id.as_str()).await
    }

    async fn insert_refresh_token<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        id: impl Bind,
        session_id: impl Bind,
        secret_sha256: &[u8; 32],
        created_at: Timestamp,
        expires_at: Timestamp,
        operation: &'static str,
    ) -> Result<()> {
        let sql = "INSERT INTO refresh_tokens (id, session_id, secret_sha256, created_at, expires_at, used_at) VALUES (?, ?, ?, ?, ?, NULL)";
        let binds = (id, session_id, secret_sha256, &created_at, &expires_at);
        self.exec_void(executor, operation, sql, binds).await
    }

    async fn insert_api_token<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        id: impl Bind,
        email: impl Bind,
        session_id: impl Bind,
        secret_sha256: &[u8; 32],
        created_at: Timestamp,
        expires_at: Timestamp,
        operation: &'static str,
    ) -> Result<()> {
        let sql = "INSERT INTO api_tokens (id, email, session_id, secret_sha256, created_at, expires_at, last_used_at) VALUES (?, ?, ?, ?, ?, ?, NULL)";
        let binds = (
            id,
            email,
            session_id,
            secret_sha256,
            &created_at,
            &expires_at,
        );
        self.exec_void(executor, operation, sql, binds).await
    }

    async fn insert_certificate<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        certificate: &IssuedCertificateRecord,
        operation: &'static str,
    ) -> Result<()> {
        let sql = "INSERT INTO issued_certificates (id, tenant_id, device_id, serial, issuer_id, kind, certificate_chain_pem, csr_public_key_sha256, issued_at, expires_at, activated_at, retired_at, revoked_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
        self.exec_void(executor, operation, sql, certificate).await
    }

    async fn load_apple_device<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        id: &str,
        operation: &'static str,
    ) -> Result<Option<AppleDeviceRecord>> {
        let sql = "SELECT id, tenant_id, udid, enrollment_id, serial_number, device_name, model, model_identifier, product_name, os_version, build_version, state, certificate_id, topic, push_token, push_magic, unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at, unenrolled_at, created_at, supervised FROM apple_devices WHERE tenant_id = ? AND id = ?";
        let binds = (tenant, id);
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_apple_device_by_udid<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        udid: &str,
        operation: &'static str,
    ) -> Result<Option<AppleDeviceRecord>> {
        let sql = "SELECT id, tenant_id, udid, enrollment_id, serial_number, device_name, model, model_identifier, product_name, os_version, build_version, state, certificate_id, topic, push_token, push_magic, unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at, unenrolled_at, created_at, supervised FROM apple_devices WHERE tenant_id = ? AND udid = ?";
        let binds = (tenant, udid);
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_apple_user_channel<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
        operation: &'static str,
    ) -> Result<Option<AppleUserChannelRecord>> {
        let sql = "SELECT tenant_id, device_id, user_id, enrollment_id, user_short_name, user_long_name, topic, push_token, push_magic, configured, updated_at, created_at FROM apple_user_channels WHERE tenant_id = ? AND device_id = ? AND user_id = ?";
        let binds = (tenant, device_id, user_id);
        self.record_opt(executor, operation, sql, binds).await
    }

    /// Apply an Apple device update and return the device's new state in one transaction.
    async fn apply_apple_device_update(
        &self,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Option<AppleDeviceRecord>> {
        let mut tx = self.begin(operation).await?;
        self.exec_void(&mut *tx, operation, sql, binds).await?;
        let record = self
            .load_apple_device(&mut *tx, tenant, device_id, operation)
            .await?;
        tx.commit().await.db(operation)?;
        Ok(record)
    }

    async fn revoke_session_tx<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        session_id: &str,
        now_ts: impl Bind,
    ) -> Result<()> {
        let sql = "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL";
        self.exec_void(executor, operation, sql, (now_ts, session_id))
            .await
    }

    async fn missing_file_hashes<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        tenant: &TenantId,
        hashes: &[Sha256],
    ) -> Result<Vec<Sha256>> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let sql = "SELECT sha256 FROM files WHERE tenant_id = ? AND sha256 IN ({})"
            .replace("{}", &*placeholders(hashes.len()));
        let present: HashSet<String> = crate::query_as::<D, Text>(sql)
            .bind_all(tenant)
            .bind_each(hashes.iter())
            .fetch_all(executor)
            .await
            .db(operation)?
            .into_iter()
            .map(Text::into_string)
            .collect();
        Ok(hashes
            .iter()
            .filter(|sha| !present.contains(sha.as_hex()))
            .cloned()
            .collect())
    }

    async fn token_session(
        &self,
        table: TokenTable,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>> {
        const OP: &str = "find session for token";
        let sql = format!(
            "{SESSION_FOR_TOKEN_SELECT} FROM {} t JOIN sessions s ON s.id = t.session_id WHERE t.id = ?",
            table.name()
        );
        let Some(row) = self.row_opt(&self.pool, OP, sql, id.as_str()).await? else {
            return Ok(None);
        };
        let stored = SqlRecord::new(&row, OP).bytes(10)?;
        if !constant_time_eq(&stored, secret_sha256) {
            return Ok(None);
        }
        SessionRecord::from_record(&row, OP).map(Some)
    }

    async fn oauth_request_by(
        &self,
        column: OAuthColumn,
        value: impl Bind,
    ) -> Result<Option<OAuthRequestRecord>> {
        let sql = format!(
            "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE {} = ?",
            column.name()
        );
        self.record_opt(&self.pool, "find oauth request", sql, value)
            .await
    }

    async fn activate_deployment_accounts<'e>(
        &self,
        tx: &mut sqlx::Transaction<'e, D::Db>,
        tenant: &TenantId,
        version: DeploymentVersion,
        previous_active: Option<DeploymentVersion>,
        now_ts: impl Bind,
        operation: &'static str,
    ) -> Result<()> {
        let version_value = i64::from(version.get());
        let sql = "DELETE FROM tenant_accounts WHERE tenant_id = ?";
        self.exec_void(&mut **tx, operation, sql, tenant).await?;
        let sql = "INSERT INTO tenant_accounts (tenant_id, email) SELECT tenant_id, email FROM deployment_accounts WHERE tenant_id = ? AND version = ?";
        self.exec_void(&mut **tx, operation, sql, (tenant, version_value))
            .await?;
        if previous_active != Some(version) {
            let sql = "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at) SELECT ?, id, ?, ? FROM devices WHERE tenant_id = ?";
            let binds = (
                tenant,
                wake_reason_str(WakeReason::DesiredStateChanged),
                now_ts,
                tenant,
            );
            self.exec_void(&mut **tx, operation, sql, binds).await?;
        }
        Ok(())
    }
    async fn record_device_unrolled<'e>(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        now: Timestamp,
        operation: &'static str,
    ) -> Result<Option<DeviceRecord>> {
        let mut tx = self.begin(operation).await?;
        let Some(mut device) = self.load_device(&mut *tx, tenant, id, operation).await? else {
            rollback_return!(tx, operation, None);
        };
        let sql = "UPDATE devices SET state = ? WHERE tenant_id = ? AND id = ?";
        let binds = (DeviceState::Unenrolled.as_str(), tenant, id.as_str());
        self.exec(&mut *tx, operation, sql, binds).await?;
        let binds2 = (&now, &now, &now, tenant, id.as_str());
        self.exec(&mut *tx, operation, ANDROID_UNENROLL_COMPLETE_SQL, binds2)
            .await?;
        device.state = DeviceState::Unenrolled;
        tx.commit().await.db(operation)?;
        Ok(Some(device))
    }
}
#[async_trait]
impl<D: SqlDatabase> Depot for SqlDepot<D>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: sqlx::Executor<'c, Database = D::Db>,
{
    fn kind(&self) -> &'static str {
        D::KIND
    }

    async fn health(&self) -> Result<()> {
        self.one::<i64>(&self.pool, "check MySQL depot", "SELECT 1", ())
            .await?;
        Ok(())
    }

    async fn tenant_create(&self, tenant: NewTenant, owner: &Email) -> Result<TenantCreate> {
        const OP: &str = "create tenant";
        let mut tx = self.begin(OP).await?;
        // Lock the owner's account rows (and the index gap when there are none) so concurrent creates for one email cannot both pass the limit check. A losing racer gets a deadlock error instead.
        let sql = "SELECT COUNT(*) FROM tenant_accounts ta JOIN tenants t ON t.id = ta.tenant_id WHERE ta.email = ? AND t.deleted_at IS NULL{}".replace("{}", &*D::lock_clause());
        let active_count: i64 = self.one(&mut *tx, OP, sql, owner).await?;
        if active_count >= 5 {
            rollback_return!(tx, OP, TenantCreate::EmailLimitReached { max: 5 });
        }
        let sql = "INSERT INTO tenants (id, name, latest_version, active_version, created_at, deleted_at, purge_started_at) VALUES (?, ?, 0, NULL, ?, NULL, NULL)";
        let binds = (&tenant.id, &tenant.name, &tenant.created_at);
        self.exec_void(&mut *tx, OP, sql, binds).await?;
        let sql = "INSERT INTO tenant_accounts (tenant_id, email) VALUES (?, ?)";
        self.exec_void(&mut *tx, OP, sql, (&tenant.id, owner))
            .await?;
        tx.commit().await.db(OP)?;
        Ok(TenantCreate::Created {
            tenant: Tenant {
                id: tenant.id,
                name: tenant.name,
                created_at: tenant.created_at,
                active_deployment: None,
                deleted_at: None,
                restore_by: None,
            },
        })
    }
    async fn tenant_list_for(&self, email: &Email, with_deleted: bool) -> Result<Vec<Tenant>> {
        const OP: &str = "list tenants";
        let deleted = if with_deleted {
            ""
        } else {
            " AND t.deleted_at IS NULL"
        };
        let sql = format!(
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at FROM tenants t JOIN tenant_accounts ta ON ta.tenant_id = t.id WHERE ta.email = ?{deleted} ORDER BY t.created_at, t.id"
        );
        self.records(&self.pool, OP, sql, email).await
    }
    async fn tenant_get_for(&self, email: &Email, id: &TenantId) -> Result<Option<Tenant>> {
        const OP: &str = "get tenant";
        let sql = "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at FROM tenants t JOIN tenant_accounts ta ON ta.tenant_id = t.id WHERE ta.email = ? AND t.id = ? AND t.deleted_at IS NULL";
        self.record_opt(&self.pool, OP, sql, (email, id)).await
    }
    async fn tenant_list_active(&self) -> Result<Vec<Tenant>> {
        const OP: &str = "list active tenants";
        let sql = "SELECT id, name, created_at, active_version, deleted_at FROM tenants WHERE deleted_at IS NULL ORDER BY created_at, id";
        self.records(&self.pool, OP, sql, ()).await
    }
    async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>> {
        const OP: &str = "get tenant";
        let sql = "SELECT id, name, created_at, active_version, deleted_at FROM tenants WHERE id = ? AND deleted_at IS NULL";
        self.record_opt(&self.pool, OP, sql, id).await
    }
    async fn tenant_delete(&self, id: &TenantId, email: &Email) -> Result<TenantDelete> {
        const OP: &str = "delete tenant";
        let now = Timestamp::now();
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE tenants SET deleted_at = ? WHERE id = ? AND deleted_at IS NULL AND EXISTS ( SELECT 1 FROM tenant_accounts WHERE tenant_id = ? AND email = ? )";
        if !self
            .exec_bool(&mut *tx, OP, sql, (&now, id, id, email))
            .await?
        {
            rollback_return!(tx, OP, TenantDelete::NotFound);
        }
        let sql =
            "SELECT id, name, created_at, active_version, deleted_at FROM tenants WHERE id = ?";
        let tenant = self
            .record_opt(&mut *tx, OP, sql, id)
            .await?
            .ok_or_else(|| data_error(OP, "deleted tenant disappeared".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(TenantDelete::Deleted(tenant))
    }
    async fn tenant_restore(&self, id: &TenantId, email: &Email) -> Result<TenantRestore> {
        const OP: &str = "restore tenant";
        let now = Timestamp::now();
        let mut tx = self.begin(OP).await?;
        let sql = "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at, t.purge_started_at FROM tenants t WHERE t.id = ? AND EXISTS ( SELECT 1 FROM tenant_accounts ta WHERE ta.tenant_id = t.id AND ta.email = ? )";
        let row: Option<(Text, Text, Text, Option<i64>, Option<Text>, Option<Text>)> =
            self.opt(&mut *tx, OP, sql, (id, email)).await?;
        let Some((row_id, name, created_at, active_version, deleted_at, purge_started_at)) = row
        else {
            rollback_return!(tx, OP, TenantRestore::NotFound);
        };
        let Some(deleted_at_raw) = deleted_at else {
            rollback_return!(tx, OP, TenantRestore::NotDeleted);
        };
        if purge_started_at.is_some() || now > decode_ts(&deleted_at_raw, OP)?.add_days(30) {
            rollback_return!(tx, OP, TenantRestore::Expired);
        }
        let sql = "UPDATE tenants SET deleted_at = NULL WHERE id = ? AND deleted_at IS NOT NULL AND purge_started_at IS NULL";
        if !self.exec_bool(&mut *tx, OP, sql, &row_id).await? {
            rollback_return!(tx, OP, TenantRestore::Expired);
        }
        tx.commit().await.db(OP)?;
        Ok(TenantRestore::Restored(Tenant {
            id: TenantId::parse(&row_id).db(OP)?,
            name: name.into_string(),
            created_at: decode_ts(&created_at, OP)?,
            active_deployment: opt_version(active_version, OP)?,
            deleted_at: None,
            restore_by: None,
        }))
    }
    async fn tenant_claim_purge(&self, now: Timestamp, limit: u32) -> Result<Vec<TenantId>> {
        const OP: &str = "claim tenant purge";
        let due_before = now.add_days(-30);
        let stale_before = now.add_seconds(-3600);
        let mut tx = self.begin(OP).await?;
        let sql = "SELECT id FROM tenants WHERE deleted_at IS NOT NULL AND deleted_at <= ? AND (purge_started_at IS NULL OR purge_started_at < ?) ORDER BY deleted_at, id LIMIT ?{}".replace("{}", &*D::lock_clause());
        let rows: Vec<(Text,)> = self
            .all(
                &mut *tx,
                OP,
                sql,
                (&due_before, &stale_before, i64::from(limit)),
            )
            .await?;
        if !rows.is_empty() {
            let sql = "UPDATE tenants SET purge_started_at = ? WHERE id IN ({})"
                .replace("{}", &*placeholders(rows.len()));
            let mut query = crate::query::<D>(sql).bind_all(&now);
            for (id,) in &rows {
                query = query.bind(id);
            }
            query.execute(&mut *tx).await.db(OP)?;
        }
        tx.commit().await.db(OP)?;
        rows.into_iter()
            .map(|(id,)| TenantId::parse(&id).db(OP))
            .collect()
    }
    async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool> {
        const OP: &str = "finish tenant purge";
        const TABLES: &str = "apple_apns_requests apple_commands apple_issued_certificates apple_ca apple_scep_challenges apple_user_channels apple_enrollments apple_devices deployment_accounts deployment_secret_refs deployment_files deployment_android device_actions wake_rows issued_certificates devices enrollment_sessions enrollment_tokens tenant_domains android_manifests android_declarations android_policies deployments secret_versions files tenant_accounts";
        let mut tx = self.begin(OP).await?;
        for table in TABLES.split_whitespace() {
            let sql = format!("DELETE FROM {table} WHERE tenant_id = ?");
            self.exec_void(&mut *tx, OP, sql, id).await?;
        }
        let removed = self
            .exec_bool(&mut *tx, OP, "DELETE FROM tenants WHERE id = ?", id)
            .await?;
        tx.commit().await.db(OP)?;
        Ok(removed)
    }
    async fn login_create(&self, login: NewLogin) -> Result<LoginId> {
        let sql = "INSERT INTO logins (id, email, code_hmac, attempts, created_at, expires_at, used_at) VALUES (?, ?, ?, 0, ?, ?, NULL)";
        let binds = (
            &login.id,
            &login.email,
            &login.code_hmac,
            &login.created_at,
            &login.expires_at,
        );
        self.exec_void(&self.pool, "create login", sql, binds)
            .await?;
        Ok(login.id)
    }
    async fn login_verify(&self, id: &LoginId, code_hmac: &[u8; 32]) -> Result<LoginVerify> {
        const OP: &str = "verify login";
        let now = Timestamp::now();
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE logins SET used_at = ? WHERE id = ? AND used_at IS NULL AND expires_at > ? AND attempts < 5 AND code_hmac = ?";
        let binds = (&now, id, &now, code_hmac);
        if self.exec_bool(&mut *tx, OP, sql, binds).await? {
            let sql = "SELECT email FROM logins WHERE id = ?";
            let email: Text = self.one(&mut *tx, OP, sql, id).await?;
            tx.commit().await.db(OP)?;
            return Ok(LoginVerify::Verified {
                email: Email::parse(&email).db(OP)?,
            });
        }
        let sql = "SELECT attempts, expires_at, used_at FROM logins WHERE id = ?";
        let row: Option<(i64, Text, Option<Text>)> = self.opt(&mut *tx, OP, sql, id).await?;
        let Some((attempts, expires_at, used_at)) = row else {
            rollback_return!(tx, OP, LoginVerify::Gone);
        };
        if used_at.is_some() || decode_ts(&expires_at, OP)? <= now || attempts >= 5 {
            rollback_return!(tx, OP, LoginVerify::Gone);
        }
        let sql = "UPDATE logins SET attempts = attempts + 1 WHERE id = ? AND used_at IS NULL AND expires_at > ? AND attempts < 5";
        if !self.exec_bool(&mut *tx, OP, sql, (id, &now)).await? {
            rollback_return!(tx, OP, LoginVerify::Gone);
        }
        let sql = "SELECT attempts FROM logins WHERE id = ?";
        let new_attempts: i64 = self.one(&mut *tx, OP, sql, id).await?;
        tx.commit().await.db(OP)?;
        let attempts_left = 5i64.saturating_sub(new_attempts).clamp(0, 255) as u8;
        Ok(LoginVerify::WrongCode { attempts_left })
    }
    async fn session_create(&self, session: NewSession) -> Result<()> {
        const OP: &str = "create session";
        let mut tx = self.begin(OP).await?;
        let sql = "INSERT INTO sessions (id, email, created_at, expires_at, revoked_at, kind, principal, client_id, scopes, idp) VALUES (?, ?, ?, ?, NULL, ?, ?, ?, ?, ?)";
        self.exec_void(&mut *tx, OP, sql, &session).await?;
        if let (Some(refresh_id), Some(secret)) =
            (&session.refresh_id, &session.refresh_secret_sha256)
        {
            self.insert_refresh_token(
                &mut *tx,
                refresh_id.as_str(),
                session.session_id.as_str(),
                secret,
                session.created_at,
                session.session_expires_at,
                OP,
            )
            .await?;
        }
        if let (Some(access_id), Some(secret), Some(expires_at)) = (
            &session.access_id,
            &session.access_secret_sha256,
            session.access_expires_at,
        ) {
            self.insert_api_token(
                &mut *tx,
                access_id.as_str(),
                session.email.as_str(),
                session.session_id.as_str(),
                secret,
                session.created_at,
                expires_at,
                OP,
            )
            .await?;
        }
        tx.commit().await.db(OP)?;
        Ok(())
    }
    async fn session_refresh(
        &self,
        proof: RefreshProof,
        next: NextSessionTokens,
    ) -> Result<SessionRefresh> {
        const OP: &str = "refresh session";
        let mut tx = self.begin(OP).await?;
        let sql = "SELECT rt.session_id, rt.secret_sha256, rt.expires_at, rt.used_at, s.email, s.expires_at, s.revoked_at FROM refresh_tokens rt JOIN sessions s ON s.id = rt.session_id WHERE rt.id = ?";
        let row: Option<(Text, Vec<u8>, Text, Option<Text>, Text, Text, Option<Text>)> =
            self.opt(&mut *tx, OP, sql, &proof.refresh_id).await?;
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
            rollback_return!(tx, OP, SessionRefresh::Invalid);
        };
        if !constant_time_eq(&stored_secret, &proof.secret_sha256)
            || decode_ts(&refresh_expires_at, OP)? <= proof.now
            || session_revoked_at.is_some()
            || decode_ts(&session_expires_at, OP)? <= proof.now
        {
            rollback_return!(tx, OP, SessionRefresh::Invalid);
        }
        if used_at.is_some() {
            self.revoke_session_tx(&mut *tx, OP, &session_id, &proof.now)
                .await?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }
        let sql = "UPDATE refresh_tokens SET used_at = ? WHERE id = ? AND used_at IS NULL AND secret_sha256 = ?";
        let binds = (&proof.now, &proof.refresh_id, &proof.secret_sha256);
        if !self.exec_bool(&mut *tx, OP, sql, binds).await? {
            self.revoke_session_tx(&mut *tx, OP, &session_id, &proof.now)
                .await?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }
        self.insert_refresh_token(
            &mut *tx,
            next.next_refresh_id.as_str(),
            session_id.as_str(),
            &next.next_refresh_secret_sha256,
            next.now,
            next.next_refresh_expires_at,
            OP,
        )
        .await?;
        self.insert_api_token(
            &mut *tx,
            next.next_access_id.as_str(),
            email.as_str(),
            session_id.as_str(),
            &next.next_access_secret_sha256,
            next.now,
            next.next_access_expires_at,
            OP,
        )
        .await?;
        tx.commit().await.db(OP)?;
        Ok(SessionRefresh::Rotated {
            email: Email::parse(&email).db(OP)?,
            session_id: SessionId::parse(&session_id).db(OP)?,
        })
    }
    async fn session_revoke(&self, proof: RefreshProof) -> Result<bool> {
        const OP: &str = "revoke session";
        let mut tx = self.begin(OP).await?;
        let sql = "SELECT session_id, secret_sha256 FROM refresh_tokens WHERE id = ?";
        let row: Option<(Text, Vec<u8>)> = self.opt(&mut *tx, OP, sql, &proof.refresh_id).await?;
        let Some((session_id, stored_secret)) = row else {
            rollback_return!(tx, OP, false);
        };
        if !constant_time_eq(&stored_secret, &proof.secret_sha256) {
            rollback_return!(tx, OP, false);
        }
        self.revoke_session_tx(&mut *tx, OP, &session_id, &proof.now)
            .await?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }
    async fn token_authenticate(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<Caller>> {
        const OP: &str = "authenticate token";
        let now = Timestamp::now();
        let sql = "SELECT t.email, t.session_id, t.secret_sha256, t.expires_at, s.revoked_at, s.expires_at, COALESCE(s.scopes, '') FROM api_tokens t LEFT JOIN sessions s ON s.id = t.session_id WHERE t.id = ?";
        let Some(row) = self.opt::<TokenAuthRow>(&self.pool, OP, sql, id).await? else {
            return Ok(None);
        };
        if !constant_time_eq(&row.2, secret_sha256)
            || decode_ts(&row.3, OP)? <= now
            || row.4.is_some()
        {
            return Ok(None);
        }
        let Some(session_expires_at) = row.5 else {
            return Ok(None);
        };
        if decode_ts(&session_expires_at, OP)? <= now {
            return Ok(None);
        }
        let caller = Caller {
            email: Email::parse(&row.0).db(OP)?,
            session: SessionId::parse(&row.1).db(OP)?,
            scopes: row.6.split_whitespace().map(str::to_owned).collect(),
        };
        let threshold = now.add_seconds(-60);
        let sql = "UPDATE api_tokens SET last_used_at = ? WHERE id = ? AND (last_used_at IS NULL OR last_used_at < ?)";
        let _ = self.exec(&self.pool, OP, sql, (&now, id, &threshold)).await;
        Ok(Some(caller))
    }
    async fn token_get(&self, id: &TokenId) -> Result<Option<TokenInfo>> {
        const OP: &str = "get token";
        let sql = "SELECT id, expires_at, last_used_at FROM api_tokens WHERE id = ?";
        self.record_opt(&self.pool, OP, sql, id).await
    }
    async fn secret_list(&self, tenant: &TenantId, with_deleted: bool) -> Result<Vec<SecretInfo>> {
        const OP: &str = "list secrets";
        let sql = "SELECT name, version, created_at, deleted_at FROM secret_versions WHERE tenant_id = ? ORDER BY name, version";
        let rows: Vec<(Text, i64, Text, Option<Text>)> =
            self.all(&self.pool, OP, sql, tenant).await?;
        let mut groups: BTreeMap<String, Vec<(i64, Text, Option<Text>)>> = BTreeMap::new();
        for (name, version, created_at, deleted_at) in rows {
            groups
                .entry(name.into_string())
                .or_default()
                .push((version, created_at, deleted_at));
        }
        let mut out = Vec::with_capacity(groups.len());
        for (name, rows) in groups {
            let mut live_latest = None;
            let mut any_latest = 0u32;
            let mut created_at = Timestamp::UNIX_EPOCH;
            let mut updated_at = Timestamp::UNIX_EPOCH;
            let mut deleted_at = None;
            for (version, created, deleted) in rows {
                let version = u32::try_from(version)
                    .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
                let created = decode_ts(&created, OP)?;
                let deleted = opt_ts(deleted, OP)?;
                if any_latest == 0 {
                    created_at = created;
                }
                any_latest = any_latest.max(version);
                updated_at = created;
                if deleted.is_none() {
                    live_latest = Some(live_latest.map_or(version, |v: u32| v.max(version)));
                } else if live_latest.is_none() {
                    deleted_at = deleted.or(deleted_at);
                }
            }
            if with_deleted || live_latest.is_some() {
                out.push(SecretInfo {
                    name: SecretName::parse(&name).db(OP)?,
                    latest_version: live_latest.unwrap_or(any_latest),
                    created_at,
                    updated_at,
                    deleted_at: live_latest.is_none().then_some(deleted_at).flatten(),
                });
            }
        }
        Ok(out)
    }
    async fn secret_create(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<SecretVersionInfo> {
        const OP: &str = "create secret";
        let now = Timestamp::now();
        let envelope_bytes = serde_json::to_vec(envelope).db(OP)?;
        let mut tx = self.begin(OP).await?;
        // Serialise version allocation on the tenant row. Locking the
        // secret's own rows takes gap locks when it has no versions yet, and
        // two first creates then deadlock on insert.
        if !D::lock_clause().is_empty() {
            let sql = format!("SELECT id FROM tenants WHERE id = ?{}", D::lock_clause());
            self.row_opt(&mut *tx, OP, sql, tenant).await?;
        }
        let sql = "SELECT MAX(version) FROM secret_versions WHERE tenant_id = ? AND name = ?";
        let max: Option<i64> = self.one(&mut *tx, OP, sql, (tenant, name)).await?;
        let version = max.map_or(1, |value| value.saturating_add(1));
        let sql = "INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, deleted_at) VALUES (?, ?, ?, ?, ?, NULL)";
        let binds = (tenant, name, version, envelope_bytes, &now);
        self.exec_void(&mut *tx, OP, sql, binds).await?;
        tx.commit().await.db(OP)?;
        Ok(SecretVersionInfo {
            name: name.clone(),
            version: u32::try_from(version)
                .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?,
            created_at: now,
        })
    }
    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool> {
        const OP: &str = "delete secret";
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE secret_versions SET deleted_at = ? WHERE tenant_id = ? AND name = ? AND deleted_at IS NULL";
        if !self
            .exec_bool(&mut *tx, OP, sql, (&Timestamp::now(), tenant, name))
            .await?
        {
            rollback_return!(tx, OP, false);
        }
        let sql = "DELETE FROM secret_versions WHERE tenant_id = ? AND name = ? AND deleted_at IS NOT NULL AND NOT EXISTS ( SELECT 1 FROM deployment_secret_refs r WHERE r.tenant_id = secret_versions.tenant_id AND r.name = secret_versions.name AND r.version = secret_versions.version )";
        self.exec_void(&mut *tx, OP, sql, (tenant, name)).await?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }
    async fn secret_version_get(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        version: u32,
    ) -> Result<Option<Envelope>> {
        const OP: &str = "get secret version";
        let sql =
            "SELECT envelope FROM secret_versions WHERE tenant_id = ? AND name = ? AND version = ?";
        let envelope: Option<Vec<u8>> = self
            .opt(&self.pool, OP, sql, (tenant, name, i64::from(version)))
            .await?;
        envelope
            .map(|bytes| serde_json::from_slice(&bytes).db(OP))
            .transpose()
    }
    async fn deployment_create(
        &self,
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> Result<DeploymentCreate> {
        const OP: &str = "create deployment";
        let created_at = Timestamp::now();
        let created_by_json = serde_json::to_string(created_by).db(OP)?;
        let warnings_json = encode_warnings(&deployment.warnings, OP)?;
        let secret_refs = sorted_unique(deployment.secrets);
        let file_hashes = sorted_unique(deployment.files);
        let account_emails = sorted_unique(
            deployment
                .accounts
                .into_iter()
                .map(|email| email.as_str().to_owned()),
        );
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?";
        if !self.exec_bool(&mut *tx, OP, sql, tenant).await? {
            rollback_return!(tx, OP, DeploymentCreate::TenantNotFound);
        }
        let sql = "SELECT latest_version, active_version FROM tenants WHERE id = ?";
        let (latest_version, active_version): (i64, Option<i64>) =
            self.one(&mut *tx, OP, sql, tenant).await?;
        let version = parse_version(latest_version, OP)?;
        let base = opt_version(active_version, OP)?;
        let sql = "INSERT INTO deployments (tenant_id, version, base_version, status, config_sha256, message, created_at, created_by, approved_at, approved_by, warnings) VALUES (?, ?, ?, 'pending', ?, ?, ?, ?, NULL, NULL, ?)";
        let binds = (
            tenant,
            latest_version,
            active_version,
            &deployment.config,
            deployment.message.as_deref(),
            &created_at,
            created_by_json.as_str(),
            warnings_json.as_str(),
        );
        self.exec_void(&mut *tx, OP, sql, binds).await?;
        if !account_emails.is_empty() {
            let sql = "INSERT INTO deployment_accounts (tenant_id, version, email) VALUES {}"
                .replace("{}", &*row_placeholders(account_emails.len(), 3));
            let mut query = crate::query::<D>(sql);
            for email in &account_emails {
                query = query.bind_all((tenant, latest_version, email));
            }
            query.execute(&mut *tx).await.db(OP)?;
        }
        if !secret_refs.is_empty() {
            let sql = "SELECT name, MAX(version) FROM secret_versions WHERE tenant_id = ? AND deleted_at IS NULL AND name IN ({}) GROUP BY name".replace("{}", &*placeholders(secret_refs.len()));
            let mut query = crate::query_as::<D, (Text, Option<i64>)>(sql);
            query = query
                .bind_all(tenant)
                .bind_each(secret_refs.iter().map(|reference| reference.name.as_str()));
            let rows = query.fetch_all(&mut *tx).await.db(OP)?;
            let latest: HashMap<String, Option<i64>> = rows
                .into_iter()
                .map(|(name, version)| (name.into_string(), version))
                .collect();
            let mut missing = Vec::new();
            let mut stale = Vec::new();
            for reference in &secret_refs {
                let latest = latest.get(reference.name.as_str()).copied().flatten();
                if latest.is_none() {
                    missing.push(reference.clone());
                } else if latest != Some(i64::from(reference.version)) {
                    stale.push(reference.clone());
                }
            }
            if !missing.is_empty() {
                rollback_return!(tx, OP, DeploymentCreate::MissingSecrets(missing));
            }
            if !stale.is_empty() {
                rollback_return!(tx, OP, DeploymentCreate::StaleSecrets(stale));
            }
            let sql = "INSERT INTO deployment_secret_refs (tenant_id, deployment, name, version) VALUES {}".replace("{}", &*row_placeholders(secret_refs.len(), 4));
            let mut query = crate::query::<D>(sql);
            for reference in &secret_refs {
                query = query.bind_all((
                    tenant,
                    latest_version,
                    &reference.name,
                    i64::from(reference.version),
                ));
            }
            query.execute(&mut *tx).await.db(OP)?;
        }
        if !file_hashes.is_empty() {
            let missing = self
                .missing_file_hashes(&mut *tx, OP, tenant, &file_hashes)
                .await?;
            if !missing.is_empty() {
                rollback_return!(tx, OP, DeploymentCreate::MissingFiles(missing));
            }
            let sql = "INSERT INTO deployment_files (tenant_id, version, sha256) SELECT tenant_id, ?, sha256 FROM files WHERE tenant_id = ? AND sha256 IN ({})".replace("{}", &*placeholders(file_hashes.len()));
            crate::query::<D>(sql)
                .bind_all((latest_version, tenant))
                .bind_each(file_hashes.iter())
                .execute(&mut *tx)
                .await
                .db(OP)?;
        }
        tx.commit().await.db(OP)?;
        Ok(DeploymentCreate::Created(Deployment {
            version,
            status: DeploymentStatus::Pending,
            active: false,
            base,
            message: deployment.message,
            created_at,
            created_by: created_by.clone(),
            approved_at: None,
            approved_by: None,
            warnings: deployment.warnings,
        }))
    }
    async fn deployment_list(&self, tenant: &TenantId, page: Page) -> Result<DeploymentPage> {
        const OP: &str = "list deployments";
        let limit = page.limit.clamp(1, 100);
        let fetch_limit = i64::from(limit) + 1;
        let active = opt_version(self.active_version_raw(&self.pool, OP, tenant).await?, OP)?;
        let filter = if page.cursor.is_some() {
            " AND version < ?"
        } else {
            ""
        };
        let sql = format!(
            "SELECT version, status, base_version, message, created_at, created_by, approved_at, approved_by, warnings FROM deployments WHERE tenant_id = ?{filter} ORDER BY version DESC LIMIT ?"
        );
        let mut query = crate::query_as::<D, DeploymentRow>(sql).bind_all(tenant);
        if let Some(cursor) = page.cursor {
            query = query.bind(i64::from(cursor.get()));
        }
        let rows = query.bind(fetch_limit).fetch_all(&self.pool).await.db(OP)?;
        let has_more = rows.len() > limit as usize;
        let items = rows
            .into_iter()
            .take(limit as usize)
            .map(|row| deployment_from_row(row, active, OP))
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = has_more
            .then(|| items.last().map(|deployment| deployment.version))
            .flatten();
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
    ) -> Result<Option<DeploymentDetail>> {
        const OP: &str = "get deployment";
        let active = opt_version(self.active_version_raw(&self.pool, OP, tenant).await?, OP)?;
        let version_value = i64::from(version.get());
        let Some(row) = self
            .load_deployment_row(&self.pool, OP, tenant, version_value)
            .await?
        else {
            return Ok(None);
        };
        let deployment = deployment_from_row(row, active, OP)?;
        let sql = "SELECT name, version FROM deployment_secret_refs WHERE tenant_id = ? AND deployment = ? ORDER BY name";
        let secret_rows: Vec<(Text, i64)> = self
            .all(&self.pool, OP, sql, (tenant, version_value))
            .await?;
        let secrets = secret_rows
            .into_iter()
            .map(|(name, version)| decode_secret_ref(name, version, OP))
            .collect::<Result<Vec<_>, _>>()?;
        let sql = "SELECT df.sha256, f.size FROM deployment_files df JOIN files f ON f.tenant_id = df.tenant_id AND f.sha256 = df.sha256 WHERE df.tenant_id = ? AND df.version = ? ORDER BY df.sha256";
        let files: Vec<FileInfo> = self
            .records(&self.pool, OP, sql, (tenant, version_value))
            .await?;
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
    ) -> Result<Option<Sha256>> {
        const OP: &str = "get deployment config";
        let sql = "SELECT config_sha256 FROM deployments WHERE tenant_id = ? AND version = ?";
        let binds = (tenant, i64::from(version.get()));
        let config: Option<Text> = self.opt(&self.pool, OP, sql, binds).await?;
        config
            .map(|config| Sha256::from_hex(&config).db(OP))
            .transpose()
    }

    async fn deployment_secrets(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Vec<(SecretRef, Envelope)>> {
        const OP: &str = "list deployment secrets";
        let sql = "SELECT r.name, r.version, sv.envelope FROM deployment_secret_refs r JOIN secret_versions sv ON sv.tenant_id = r.tenant_id AND sv.name = r.name AND sv.version = r.version WHERE r.tenant_id = ? AND r.deployment = ? ORDER BY r.name";
        let binds = (tenant, i64::from(version.get()));
        let rows: Vec<(Text, i64, Vec<u8>)> = self.all(&self.pool, OP, sql, binds).await?;
        rows.into_iter()
            .map(|(name, version, envelope)| {
                Ok((
                    decode_secret_ref(name, version, OP)?,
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
    ) -> Result<DeploymentApprove> {
        const OP: &str = "approve deployment";
        let now = Timestamp::now();
        let approved_by_json = serde_json::to_string(approved_by).db(OP)?;
        let version_value = i64::from(version.get());
        let mut tx = self.begin(OP).await?;
        let Some(row) = self
            .load_deployment_row(&mut *tx, OP, tenant, version_value)
            .await?
        else {
            rollback_return!(tx, OP, DeploymentApprove::NotFound);
        };
        let mut deployment = deployment_from_row(row, Some(version), OP)?;
        if deployment.status != DeploymentStatus::Pending {
            rollback_return!(tx, OP, DeploymentApprove::NotPending);
        }
        let previous_active =
            opt_version(self.active_version_raw(&mut *tx, OP, tenant).await?, OP)?;
        let mut warnings = deployment.warnings.clone();
        if previous_active != deployment.base {
            warnings.push(stale_base_warning(deployment.base, previous_active));
        }
        if !warnings.is_empty() && !force {
            rollback_return!(tx, OP, DeploymentApprove::Warnings(warnings));
        }
        let warnings_json = encode_warnings(&warnings, OP)?;
        let sql = "UPDATE deployments SET status = 'approved', approved_at = ?, approved_by = ?, warnings = ? WHERE tenant_id = ? AND version = ? AND status = 'pending'";
        let binds = (
            &now,
            approved_by_json.as_str(),
            warnings_json.as_str(),
            tenant,
            version_value,
        );
        if !self.exec_bool(&mut *tx, OP, sql, binds).await? {
            rollback_return!(tx, OP, DeploymentApprove::NotPending);
        }
        let tenant_update = if force {
            let sql = "UPDATE tenants SET active_version = ? WHERE id = ?";
            self.exec_bool(&mut *tx, OP, sql, (version_value, tenant))
                .await?
        } else {
            let sql = "UPDATE tenants SET active_version = ? WHERE id = ? AND active_version {} ?"
                .replace("{}", &*D::null_safe_eq());
            let base = deployment.base.map(|version| i64::from(version.get()));
            crate::query::<D>(sql)
                .bind_all((version_value, tenant, base))
                .execute(&mut *tx)
                .await
                .db(OP)?
                .rows_affected()
                > 0
        };
        if !tenant_update {
            tx.rollback().await.db(OP)?;
            let active = opt_version(self.active_version_raw(&self.pool, OP, tenant).await?, OP)?;
            return Ok(DeploymentApprove::Warnings(vec![stale_base_warning(
                deployment.base,
                active,
            )]));
        }
        self.activate_deployment_accounts(&mut tx, tenant, version, previous_active, &now, OP)
            .await?;
        tx.commit().await.db(OP)?;
        deployment.status = DeploymentStatus::Approved;
        deployment.approved_at = Some(now);
        deployment.approved_by = Some(approved_by.clone());
        deployment.warnings = warnings;
        Ok(DeploymentApprove::Approved(deployment))
    }
    async fn deployment_promote(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<DeploymentPromote> {
        const OP: &str = "promote deployment";
        let now = Timestamp::now();
        let version_value = i64::from(version.get());
        let mut tx = self.begin(OP).await?;
        let Some(row) = self
            .load_deployment_row(&mut *tx, OP, tenant, version_value)
            .await?
        else {
            rollback_return!(tx, OP, DeploymentPromote::NotFound);
        };
        let mut deployment = deployment_from_row(row, Some(version), OP)?;
        if deployment.status != DeploymentStatus::Approved {
            rollback_return!(tx, OP, DeploymentPromote::NotApproved);
        }
        let previous_active =
            opt_version(self.active_version_raw(&mut *tx, OP, tenant).await?, OP)?;
        let sql = "UPDATE tenants SET active_version = ? WHERE id = ?";
        self.exec_void(&mut *tx, OP, sql, (version_value, tenant))
            .await?;
        self.activate_deployment_accounts(&mut tx, tenant, version, previous_active, &now, OP)
            .await?;
        tx.commit().await.db(OP)?;
        deployment.active = true;
        Ok(DeploymentPromote::Promoted(deployment))
    }
    async fn missing_files(&self, tenant: &TenantId, hashes: &[Sha256]) -> Result<Vec<Sha256>> {
        self.missing_file_hashes(&self.pool, "find missing files", tenant, hashes)
            .await
    }
    async fn file_record(&self, tenant: &TenantId, file: &FileInfo) -> Result<()> {
        const OP: &str = "record file";
        let size = i64::try_from(file.size)
            .map_err(|_| data_error(OP, format!("file size {} is too large", file.size)))?;
        let sql = "INSERT INTO files (tenant_id, sha256, size, created_at) VALUES (?, ?, ?, ?) {}"
            .replace("{}", &*D::upsert_ignore("tenant_id, sha256", "sha256"));
        let binds = (tenant, &file.sha256, size, encode_ts(Timestamp::now()));
        self.exec_void(&self.pool, OP, sql, binds).await
    }

    // -----------------------------------------------------------------------
    // Android device management
    // -----------------------------------------------------------------------

    async fn policy_mapping_get(
        &self,
        tenant: &TenantId,
        source_key: &str,
    ) -> Result<Option<(PolicyId, String)>> {
        const OP: &str = "get Android policy mapping";
        let sql = "SELECT policy_id, revision FROM android_policies WHERE tenant_id = ? AND source_key = ?";
        let binds = (tenant, source_key);
        let row: Option<(Text, Text)> = self.opt(&self.pool, OP, sql, binds).await?;
        row.map(|(policy_id, revision)| {
            Ok((
                PolicyId::parse(policy_id.as_str()).map_err(|error| data_error(OP, error))?,
                revision.into_string(),
            ))
        })
        .transpose()
    }

    async fn policy_mapping_put(
        &self,
        tenant: &TenantId,
        source_key: &str,
        policy_id: &PolicyId,
        revision: &str,
    ) -> Result<()> {
        let sql = format!(
            "INSERT INTO android_policies (tenant_id, source_key, policy_id, revision) VALUES (?, ?, ?, ?) {}",
            D::upsert_update("tenant_id, source_key", "policy_id, revision")
        );
        let binds = (tenant, source_key, policy_id, revision);
        self.exec_void(&self.pool, "put Android policy mapping", sql, binds)
            .await
    }

    async fn declaration_put(&self, tenant: &TenantId, declaration: &Declaration) -> Result<()> {
        const OP: &str = "put Android declaration";
        let content = serde_json::to_string(declaration).db(OP)?;
        let sql = format!(
            "INSERT INTO android_declarations (tenant_id, declaration_id, token, content, created_at) VALUES (?, ?, ?, ?, ?) {}",
            D::upsert_ignore("tenant_id, declaration_id, token", "declaration_id")
        );
        let binds = (
            tenant,
            declaration.id().as_str(),
            declaration.token(),
            content.as_str(),
            encode_ts(Timestamp::now()),
        );
        self.exec_void(&self.pool, OP, sql, binds).await
    }

    async fn declarations_get(
        &self,
        tenant: &TenantId,
        refs: &[DeclarationRef],
    ) -> Result<Vec<Declaration>> {
        const OP: &str = "get Android declarations";
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let sql = "SELECT declaration_id, token, content FROM android_declarations WHERE tenant_id = ? AND (declaration_id, token) IN ({})".replace("{}", &*row_placeholders(refs.len(), 2));
        let mut query = crate::query_as::<D, (Text, Text, Text)>(sql).bind_all(tenant);
        for reference in refs {
            query = query.bind_all((&reference.id, &reference.token));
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
    async fn manifest_put(&self, tenant: &TenantId, manifest: &Manifest) -> Result<()> {
        const OP: &str = "put Android manifest";
        let content = serde_json::to_string(manifest).db(OP)?;
        let sql = "INSERT INTO android_manifests (tenant_id, token, manifest, created_at) VALUES (?, ?, ?, ?) {}".replace("{}", &*D::upsert_ignore("tenant_id, token", "token"));
        let binds = (
            tenant,
            &manifest.token,
            content.as_str(),
            encode_ts(Timestamp::now()),
        );
        self.exec_void(&self.pool, OP, sql, binds).await
    }

    async fn manifest_get(&self, tenant: &TenantId, token: &Sha256) -> Result<Option<Manifest>> {
        const OP: &str = "get Android manifest";
        let sql = "SELECT manifest FROM android_manifests WHERE tenant_id = ? AND token = ?";
        let binds = (tenant, token.as_hex());
        let content: Option<Text> = self.opt(&self.pool, OP, sql, binds).await?;
        content
            .map(|content| serde_json::from_str(content.as_str()).db(OP))
            .transpose()
    }

    async fn deployment_manifest_set(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        manifest_token: &Sha256,
    ) -> Result<()> {
        let sql = format!(
            "INSERT INTO deployment_android (tenant_id, version, manifest_token) VALUES (?, ?, ?) {}",
            D::upsert_update("tenant_id, version", "manifest_token")
        );
        let binds = (tenant, i64::from(version.get()), manifest_token.as_hex());
        self.exec_void(&self.pool, "set deployment Android manifest", sql, binds)
            .await
    }

    async fn deployment_manifest_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>> {
        const OP: &str = "get deployment Android manifest";
        let sql =
            "SELECT manifest_token FROM deployment_android WHERE tenant_id = ? AND version = ?";
        let binds = (tenant, i64::from(version.get()));
        let token: Option<Text> = self.opt(&self.pool, OP, sql, binds).await?;
        token
            .map(|value| Sha256::from_hex(&value).db(OP))
            .transpose()
    }

    async fn tenant_domain_set(&self, tenant: &TenantId, domain: Option<&str>) -> Result<()> {
        const OP: &str = "set tenant domain";
        let mut tx = self.begin(OP).await?;
        let sql = "DELETE FROM tenant_domains WHERE tenant_id = ?";
        self.exec(&mut *tx, OP, sql, tenant).await?;
        if let Some(domain) = domain {
            let sql2 = "INSERT INTO tenant_domains (tenant_id, domain) VALUES (?, ?)";
            let binds = (tenant, domain);
            self.exec(&mut *tx, OP, sql2, binds).await?;
        }
        tx.commit().await.db(OP)?;
        Ok(())
    }

    async fn tenant_find_by_domain(&self, domain: &str) -> Result<Option<Tenant>> {
        const OP: &str = "find tenant by domain";
        let sql = "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at FROM tenants t JOIN tenant_domains td ON td.tenant_id = t.id WHERE td.domain = ? AND t.deleted_at IS NULL";
        self.record_opt(&self.pool, OP, sql, domain).await
    }
    async fn enrollment_token_create(&self, token: NewEnrollmentToken) -> Result<()> {
        let sql = "INSERT INTO enrollment_tokens (token_sha256, tenant_id, mode, expires_at, consumed_at, created_at) VALUES (?, ?, ?, ?, NULL, ?)";
        self.exec_void(&self.pool, "create enrollment token", sql, &token)
            .await
    }
    async fn enrollment_token_get(
        &self,
        token_sha256: &[u8; 32],
    ) -> Result<Option<EnrollmentTokenRecord>> {
        let sql = "SELECT token_sha256, tenant_id, mode, expires_at, consumed_at, created_at FROM enrollment_tokens WHERE token_sha256 = ?";
        self.record_opt(&self.pool, "get enrollment token", sql, token_sha256)
            .await
    }
    async fn enrollment_session_create(&self, session: NewEnrollmentSession) -> Result<()> {
        let sql = "INSERT INTO enrollment_sessions (id, tenant_id, mode, csr_public_key_sha256, pkce_challenge, state, token_sha256, email, code_sha256, approver, expires_at, approved_at, consumed_at, device_id, certificate_id, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, ?, NULL, NULL, NULL, NULL, ?)";
        self.exec_void(&self.pool, "create enrollment session", sql, &session)
            .await
    }
    async fn enrollment_session_get(
        &self,
        id: &EnrollmentSessionId,
    ) -> Result<Option<EnrollmentSessionRecord>> {
        self.load_session(&self.pool, id, "", "get enrollment session")
            .await
    }
    async fn enrollment_session_find_by_token_key(
        &self,
        token_sha256: &[u8; 32],
        csr_key: &str,
    ) -> Result<Option<EnrollmentSessionRecord>> {
        let sql = "SELECT id, tenant_id, mode, csr_public_key_sha256, pkce_challenge, state, token_sha256, email, code_sha256, approver, expires_at, approved_at, consumed_at, device_id, certificate_id, created_at FROM enrollment_sessions WHERE token_sha256 = ? AND csr_public_key_sha256 = ? ORDER BY created_at DESC, id DESC LIMIT 1";
        let op = "find enrollment session by token key";
        self.record_opt(&self.pool, op, sql, (token_sha256, csr_key))
            .await
    }
    async fn enrollment_session_authorize(
        &self,
        id: &EnrollmentSessionId,
        code_sha256: [u8; 32],
        approver: &Email,
        now: Timestamp,
    ) -> Result<Option<EnrollmentSessionRecord>> {
        const OP: &str = "authorize enrollment session";
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE enrollment_sessions SET code_sha256 = ?, approver = ?, approved_at = ? WHERE id = ? AND consumed_at IS NULL AND approved_at IS NULL AND expires_at > ?";
        let binds = (&code_sha256, approver, &now, id, &now);
        if !self.exec_bool(&mut *tx, OP, sql, binds).await? {
            rollback_return!(tx, OP, None);
        }
        let session = self.load_session(&mut *tx, id, "", OP).await?;
        tx.commit().await.db(OP)?;
        Ok(session)
    }
    async fn enrollment_complete(
        &self,
        completion: EnrollmentCompletion,
    ) -> Result<EnrollmentCompleteOutcome> {
        const OP: &str = "complete enrollment";
        let mut tx = self.begin(OP).await?;
        let Some(session) = self
            .load_session(&mut *tx, &completion.session_id, D::lock_clause(), OP)
            .await?
        else {
            rollback_return!(tx, OP, EnrollmentCompleteOutcome::SessionNotFound);
        };
        if session.csr_public_key_sha256 != completion.csr_public_key_sha256 {
            rollback_return!(tx, OP, EnrollmentCompleteOutcome::CsrMismatch);
        }
        if session.mode != completion.mode {
            rollback_return!(tx, OP, EnrollmentCompleteOutcome::ModeMismatch);
        }
        if session.consumed_at.is_some() {
            if session.device_id.as_ref() == Some(&completion.device_id)
                && let Some(certificate_id) = &session.certificate_id
            {
                let device = self
                    .load_device(&mut *tx, &session.tenant_id, &completion.device_id, OP)
                    .await?;
                let certificate = self
                    .load_certificate(&mut *tx, &session.tenant_id, certificate_id, OP)
                    .await?;
                if let (Some(device), Some(certificate)) = (device, certificate) {
                    tx.commit().await.db(OP)?;
                    return Ok(EnrollmentCompleteOutcome::AlreadyEnrolled {
                        device,
                        certificate,
                    });
                }
            }
            rollback_return!(tx, OP, EnrollmentCompleteOutcome::SessionConsumed);
        }
        if session.expires_at <= completion.now {
            rollback_return!(tx, OP, EnrollmentCompleteOutcome::SessionExpired);
        }
        let certificate = issued_certificate(completion.certificate);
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
            current_certificate_id: Some(certificate.id.clone()),
            pending_certificate_id: None,
            csr_public_key_sha256: Some(completion.csr_public_key_sha256.clone()),
            approved_by: completion.approved_by.clone(),
            enrolled_at: completion.now,
            last_check_in_at: None,
            created_at: completion.now,
        };
        let sql = "INSERT INTO devices (id, tenant_id, mode, state, facts, manifest_token, last_status_token, statuses, last_error, current_certificate_id, pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at, last_check_in_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
        self.exec_void(&mut *tx, OP, sql, &device).await?;
        self.insert_certificate(&mut *tx, &certificate, OP).await?;
        let sql = "UPDATE enrollment_sessions SET consumed_at = ?, device_id = ?, certificate_id = ? WHERE id = ?";
        let binds = (
            &completion.now,
            &completion.device_id,
            &certificate.id,
            &completion.session_id,
        );
        self.exec_void(&mut *tx, OP, sql, binds).await?;
        if let Some(token_sha256) = completion.token_sha256 {
            let sql = "UPDATE enrollment_tokens SET consumed_at = ? WHERE token_sha256 = ? AND consumed_at IS NULL";
            self.exec_void(&mut *tx, OP, sql, (&completion.now, &token_sha256))
                .await?;
        }
        tx.commit().await.db(OP)?;
        Ok(EnrollmentCompleteOutcome::Enrolled {
            device,
            certificate,
        })
    }
    async fn device_get(&self, tenant: &TenantId, id: &DeviceId) -> Result<Option<DeviceRecord>> {
        self.load_device(&self.pool, tenant, id, "get Android device")
            .await
    }

    async fn device_list(&self, tenant: &TenantId, filter: DeviceFilter) -> Result<DevicePage> {
        const OP: &str = "list Android devices";
        let limit = filter.limit.clamp(1, 100) as usize;
        let mode = filter.mode.map(ManagementMode::as_str);
        let state = filter.state.map(DeviceState::as_str);
        let mut sql = "SELECT id, tenant_id, mode, state, facts, manifest_token, last_status_token, statuses, last_error, current_certificate_id, pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at, last_check_in_at, created_at FROM devices WHERE tenant_id = ?".to_owned();
        sql.push_str(if mode.is_some() { " AND mode = ?" } else { "" });
        sql.push_str(if state.is_some() {
            " AND state = ?"
        } else {
            ""
        });
        if filter.search.is_some() {
            sql.push_str(
                " AND (INSTR(LOWER(id), LOWER(?)) > 0 OR INSTR(LOWER(facts), LOWER(?)) > 0)",
            );
        }
        sql.push_str(if filter.cursor.is_some() {
            " AND id > ?"
        } else {
            ""
        });
        sql.push_str(" ORDER BY id ASC LIMIT ?");
        let mut query = crate::query::<D>(sql).bind_all(tenant);
        if let Some(mode) = mode {
            query = query.bind(mode);
        }
        if let Some(state) = state {
            query = query.bind(state);
        }
        if let Some(search) = &filter.search {
            query = query.bind_all((search.as_str(), search.as_str()));
        }
        if let Some(cursor) = &filter.cursor {
            query = query.bind(cursor);
        }
        let rows = query
            .bind(i64::from(limit as u32) + 1)
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        let has_more = rows.len() > limit;
        let items = rows
            .iter()
            .take(limit)
            .map(|row| DeviceRecord::from_record(row, OP))
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = has_more
            .then(|| items.last().map(|d| d.id.clone()))
            .flatten();
        Ok(DevicePage { items, next_cursor })
    }
    async fn device_sync(&self, update: DeviceSyncUpdate) -> Result<Option<DeviceSyncOutcome>> {
        const OP: &str = "sync Android device";
        let mut tx = self.begin(OP).await?;
        let tenant = &update.tenant_id;
        let device_id = &update.device_id;
        let Some(mut device) = self.load_device(&mut *tx, tenant, device_id, OP).await? else {
            rollback_return!(tx, OP, None);
        };
        type ActionStateRow = (Text, Text, Option<Text>, Option<Text>, Option<Text>);
        let action_states: HashMap<String, ActionStateRow> = if update.command_acks.is_empty() {
            HashMap::new()
        } else {
            let sql = "SELECT id, action_type, completed_at, cancelled_at, failed_at FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = 'android' AND id IN ({})".replace("{}", &*placeholders(update.command_acks.len()));
            let mut query = crate::query_as::<D, ActionStateRow>(sql).bind_all((tenant, device_id));
            for ack in &update.command_acks {
                query = query.bind(&ack.id);
            }
            let rows = query.fetch_all(&mut *tx).await.db(OP)?;
            rows.into_iter()
                .map(|row| (row.0.as_str().to_owned(), row))
                .collect()
        };
        for ack in &update.command_acks {
            let Some((_, action_type, completed, cancelled, failed)) =
                action_states.get(ack.id.as_str())
            else {
                continue;
            };
            if completed.is_some() || cancelled.is_some() || failed.is_some() {
                continue;
            }
            let id = &ack.id;
            let is_unenroll = matches!(action_type.as_str(), "unenroll" | "wipe");
            match ack.outcome {
                CommandOutcome::Received => {
                    let sql = "UPDATE device_actions SET acknowledged_at = COALESCE(acknowledged_at, ?) WHERE id = ? AND tenant_id = ? AND device_id = ?";
                    self.exec_void(&mut *tx, OP, sql, (&update.now, id, tenant, device_id))
                        .await?;
                    if is_unenroll && device.state == DeviceState::Enrolled {
                        device.state = DeviceState::Unenrolling;
                    }
                }
                CommandOutcome::Completed => {
                    let sql = "UPDATE device_actions SET acknowledged_at = COALESCE(acknowledged_at, ?), completed_at = COALESCE(completed_at, ?) WHERE id = ? AND tenant_id = ? AND device_id = ?";
                    let binds = (&update.now, &update.now, id, tenant, device_id);
                    self.exec_void(&mut *tx, OP, sql, binds).await?;
                    if is_unenroll {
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
                    let sql = "UPDATE device_actions SET failed_at = COALESCE(failed_at, ?), error = COALESCE(?, error) WHERE id = ? AND tenant_id = ? AND device_id = ?";
                    let binds = (&update.now, error, id, tenant, device_id);
                    self.exec_void(&mut *tx, OP, sql, binds).await?;
                    if is_unenroll && device.state == DeviceState::Unenrolling {
                        device.state = DeviceState::Enrolled;
                    }
                }
            }
        }
        device.facts = update.facts.clone();
        device.manifest_token = update.manifest_token.or(device.manifest_token.take());
        device.last_status_token = update.status_token.or(device.last_status_token.take());
        if let Some(statuses) = update.statuses {
            device.statuses = statuses;
        }
        device.last_error = update.last_error.clone();
        device.last_check_in_at = Some(update.now);
        const PENDING_COMMANDS: &str = "SELECT id, action_type FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = 'android' AND action_type IN ('sync', 'unenroll', 'wipe', 'restart', 'lock') AND cancelled_at IS NULL AND completed_at IS NULL AND failed_at IS NULL AND acknowledged_at IS NULL ORDER BY requested_at, id";
        let command_rows: Vec<(Text, Text)> = self
            .all(&mut *tx, OP, PENDING_COMMANDS, (tenant, device_id))
            .await?;
        const DELIVER_COMMANDS: &str = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?) WHERE tenant_id = ? AND device_id = ? AND platform = 'android' AND action_type IN ('sync', 'unenroll', 'wipe', 'restart', 'lock') AND cancelled_at IS NULL AND completed_at IS NULL AND failed_at IS NULL AND acknowledged_at IS NULL";
        let binds = (&update.now, tenant, device_id);
        self.exec_void(&mut *tx, OP, DELIVER_COMMANDS, binds)
            .await?;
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
        let sql = "UPDATE devices SET id = ?, tenant_id = ?, mode = ?, state = ?, facts = ?, manifest_token = ?, last_status_token = ?, statuses = ?, last_error = ?, current_certificate_id = ?, pending_certificate_id = ?, csr_public_key_sha256 = ?, approved_by = ?, enrolled_at = ?, last_check_in_at = ?, created_at = ? WHERE tenant_id = ? AND id = ?";
        crate::query::<D>(sql)
            .bind_all(&device)
            .bind_all((&device.tenant_id, &device.id))
            .execute(&mut *tx)
            .await
            .db(OP)?;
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
    ) -> Result<DeviceActionCreateOutcome> {
        const OP: &str = "create device action";
        let mut tx = self.begin(OP).await?;
        let table = match action.platform {
            DevicePlatform::Android => "devices",
            DevicePlatform::Apple => "apple_devices",
        };
        let sql = format!(
            "SELECT 1 FROM {table} WHERE tenant_id = ? AND id = ?{}",
            D::lock_clause()
        );
        let exists: Option<(i64,)> = self
            .opt(&mut *tx, OP, sql, (&action.tenant_id, &action.device_id))
            .await?;
        if exists.is_none() {
            rollback_return!(tx, OP, DeviceActionCreateOutcome::DeviceNotFound);
        }
        let sql = "SELECT id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error FROM device_actions WHERE tenant_id = ? AND device_id = ? AND action_type = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL ORDER BY requested_at, id LIMIT 1";
        let binds = (&action.tenant_id, &action.device_id, &action.action_type);
        if let Some(record) = self
            .record_opt::<DeviceActionRecord>(&mut *tx, OP, sql, binds)
            .await?
        {
            rollback_return!(tx, OP, DeviceActionCreateOutcome::AlreadyPending(record));
        }
        let sql = "INSERT INTO device_actions (id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, NULL, NULL, NULL)";
        self.exec_void(&mut *tx, OP, sql, &action).await?;
        if action.platform == DevicePlatform::Android {
            let sql = "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at) VALUES (?, ?, ?, ?)";
            let binds = (
                &action.tenant_id,
                &action.device_id,
                wake_reason_str(WakeReason::CommandQueued),
                &action.requested_at,
            );
            self.exec_void(&mut *tx, OP, sql, binds).await?;
        }
        let record = self
            .load_device_action(
                &mut *tx,
                &action.tenant_id,
                &action.device_id,
                &action.id,
                OP,
            )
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
    ) -> Result<Option<DeviceActionRecord>> {
        self.load_device_action(&self.pool, tenant, device_id, id, "get device action")
            .await
    }

    async fn device_action_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<DeviceActionRecord>> {
        let sql = "SELECT id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error FROM device_actions WHERE tenant_id = ? AND device_id = ? ORDER BY requested_at ASC, id ASC";
        let binds = (tenant, device_id);
        self.records(&self.pool, "list device actions", sql, binds)
            .await
    }

    async fn device_action_cancel(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> Result<DeviceActionCancelOutcome> {
        const OP: &str = "cancel device action";
        let mut tx = self.begin(OP).await?;
        let Some(mut record) = self
            .load_device_action(&mut *tx, tenant, device_id, id, OP)
            .await?
        else {
            rollback_return!(tx, OP, DeviceActionCancelOutcome::NotFound);
        };
        if record.delivered_at.is_some()
            || record.acknowledged_at.is_some()
            || record.completed_at.is_some()
            || record.cancelled_at.is_some()
            || record.failed_at.is_some()
        {
            rollback_return!(tx, OP, DeviceActionCancelOutcome::InvalidState(record));
        }
        let sql = "UPDATE device_actions SET cancelled_at = ? WHERE tenant_id = ? AND device_id = ? AND id = ? AND delivered_at IS NULL AND acknowledged_at IS NULL AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
        if !self
            .exec_bool(&mut *tx, OP, sql, (&now, tenant, device_id, id))
            .await?
        {
            rollback_return!(tx, OP, DeviceActionCancelOutcome::InvalidState(record));
        }
        if record.platform == DevicePlatform::Apple {
            let sql = "UPDATE apple_commands SET state = 'cancelled' WHERE tenant_id = ? AND id = ? AND state = 'queued'";
            self.exec_void(&mut *tx, OP, sql, (tenant, id)).await?;
        }
        record.cancelled_at = Some(now);
        tx.commit().await.db(OP)?;
        Ok(DeviceActionCancelOutcome::Cancelled(record))
    }
    async fn device_action_complete_pending(
        &self,
        tenant: &TenantId,
        device_id: &str,
        platform: DevicePlatform,
        action_type: &str,
        now: Timestamp,
    ) -> Result<Vec<DeviceActionRecord>> {
        const OP: &str = "complete pending device actions";
        let mut tx = self.begin(OP).await?;
        let platform = platform.as_str();
        let sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = ? AND action_type = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL ORDER BY requested_at ASC, id ASC{}",
            D::lock_clause()
        );
        let mut records: Vec<DeviceActionRecord> = self
            .records(
                &mut *tx,
                OP,
                sql,
                (tenant, device_id, platform, action_type),
            )
            .await?;
        let sql = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?), acknowledged_at = COALESCE(acknowledged_at, ?), completed_at = COALESCE(completed_at, ?) WHERE tenant_id = ? AND device_id = ? AND platform = ? AND action_type = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
        let now = &now;
        let binds = (now, now, now, tenant, device_id, platform, action_type);
        self.exec_void(&mut *tx, OP, sql, binds).await?;
        for record in &mut records {
            record.delivered_at.get_or_insert(*now);
            record.acknowledged_at.get_or_insert(*now);
            record.completed_at = Some(*now);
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
    ) -> Result<Option<DeviceActionRecord>> {
        const OP: &str = "mark device action delivered";
        let sql = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?) WHERE tenant_id = ? AND device_id = ? AND id = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
        let binds = (&now, tenant, device_id, id);
        self.exec(&self.pool, OP, sql, binds).await?;
        self.load_device_action(&self.pool, tenant, device_id, id, OP)
            .await
    }

    async fn device_action_fail(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        error: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>> {
        const OP: &str = "fail device action";
        let sql = "UPDATE device_actions SET failed_at = ?, error = ? WHERE tenant_id = ? AND device_id = ? AND id = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
        let binds = (&now, error, tenant, device_id, id);
        self.exec(&self.pool, OP, sql, binds).await?;
        self.load_device_action(&self.pool, tenant, device_id, id, OP)
            .await
    }

    async fn device_delete(
        &self,
        tenant: &TenantId,
        platform: DevicePlatform,
        device_id: &str,
    ) -> Result<DeviceDeleteOutcome> {
        const OP: &str = "delete device";
        let mut tx = self.begin(OP).await?;
        let sql = match platform {
            DevicePlatform::Android => "SELECT state FROM devices WHERE tenant_id = ? AND id = ?",
            DevicePlatform::Apple => {
                "SELECT state FROM apple_devices WHERE tenant_id = ? AND id = ?"
            }
        };
        let row: Option<(Text,)> = self.opt(&mut *tx, OP, sql, (tenant, device_id)).await?;
        let Some((state,)) = row else {
            rollback_return!(tx, OP, DeviceDeleteOutcome::NotFound);
        };
        match platform {
            DevicePlatform::Android => {
                let state = decode_device_state(state.as_str(), OP)?;
                if !matches!(
                    state,
                    DeviceState::Unenrolled
                        | DeviceState::UnenrollUnconfirmed
                        | DeviceState::Revoked
                ) {
                    rollback_return!(tx, OP, DeviceDeleteOutcome::StillManaged);
                }
                self.run_deletes(&mut tx, OP, ANDROID_DEVICE_DELETES, tenant, device_id)
                    .await?;
            }
            DevicePlatform::Apple => {
                let state = decode_apple_device_state(state.as_str(), OP)?;
                if matches!(
                    state,
                    AppleDeviceState::Enrolled | AppleDeviceState::Unenrolling
                ) {
                    rollback_return!(tx, OP, DeviceDeleteOutcome::StillManaged);
                }
                self.run_deletes(&mut tx, OP, APPLE_DEVICE_DELETES, tenant, device_id)
                    .await?;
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
    ) -> Result<Option<DeviceRecord>> {
        let _ = reason;
        self.record_device_unrolled(tenant, id, now, "record user unenroll")
            .await
    }

    async fn device_report_unenrolled(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<Option<DeviceRecord>> {
        let _ = reason;
        self.record_device_unrolled(tenant, id, now, "record device unenrolled report")
            .await
    }

    async fn certificate_lookup(&self, issuer_id: &str, serial: &str) -> Result<CertificateLookup> {
        let sql = "SELECT id, tenant_id, device_id, serial, issuer_id, kind, certificate_chain_pem, csr_public_key_sha256, issued_at, expires_at, activated_at, retired_at, revoked_at FROM issued_certificates WHERE issuer_id = ? AND serial = ?";
        Ok(
            match self
                .record_opt::<IssuedCertificateRecord>(
                    &self.pool,
                    "lookup certificate",
                    sql,
                    (issuer_id, serial),
                )
                .await?
            {
                Some(certificate) => CertificateLookup::Found(certificate),
                None => CertificateLookup::NotFound,
            },
        )
    }
    async fn certificate_get(
        &self,
        tenant: &TenantId,
        id: &CertificateId,
    ) -> Result<Option<IssuedCertificateRecord>> {
        self.load_certificate(&self.pool, tenant, id, "get certificate")
            .await
    }

    async fn certificate_set_pending(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate: NewIssuedCertificate,
        now: Timestamp,
    ) -> Result<CertificatePending> {
        const OP: &str = "set pending certificate";
        let mut tx = self.begin(OP).await?;
        let Some(mut device) = self.load_device(&mut *tx, tenant, device, OP).await? else {
            rollback_return!(tx, OP, CertificatePending::NotFound);
        };
        if device.state != DeviceState::Enrolled {
            rollback_return!(tx, OP, CertificatePending::InvalidState);
        }
        let sql = "UPDATE issued_certificates SET retired_at = ? WHERE tenant_id = ? AND device_id = ? AND kind = 'pending_device' AND retired_at IS NULL AND revoked_at IS NULL";
        self.exec_void(&mut *tx, OP, sql, (&now, tenant, &device.id))
            .await?;
        let mut record = issued_certificate(certificate);
        record.tenant_id = tenant.clone();
        record.device_id = Some(device.id.clone());
        record.kind = CertificateKind::PendingDevice;
        record.activated_at = None;
        self.insert_certificate(&mut *tx, &record, OP).await?;
        let sql = "UPDATE devices SET pending_certificate_id = ? WHERE tenant_id = ? AND id = ?";
        self.exec_void(&mut *tx, OP, sql, (&record.id, tenant, &device.id))
            .await?;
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
    ) -> Result<CertificateActivate> {
        const OP: &str = "activate certificate";
        let mut tx = self.begin(OP).await?;
        let Some(certificate) = self
            .load_certificate(&mut *tx, tenant, certificate_id, OP)
            .await?
        else {
            rollback_return!(tx, OP, CertificateActivate::NotFound);
        };
        let Some(device) = self.load_device(&mut *tx, tenant, device, OP).await? else {
            rollback_return!(tx, OP, CertificateActivate::NotFound);
        };
        let valid = certificate.retired_at.is_none() && certificate.revoked_at.is_none();
        if device.pending_certificate_id.as_ref() == Some(certificate_id)
            && certificate.kind == CertificateKind::PendingDevice
            && valid
        {
            if let Some(old_id) = &device.current_certificate_id {
                let sql = "UPDATE issued_certificates SET retired_at = ? WHERE tenant_id = ? AND id = ? AND retired_at IS NULL";
                self.exec_void(&mut *tx, OP, sql, (&now, tenant, old_id))
                    .await?;
            }
            let sql = "UPDATE issued_certificates SET kind = 'device', activated_at = ? WHERE tenant_id = ? AND id = ?";
            self.exec_void(&mut *tx, OP, sql, (&now, tenant, certificate_id))
                .await?;
            let sql = "UPDATE devices SET current_certificate_id = ?, pending_certificate_id = NULL WHERE tenant_id = ? AND id = ?";
            self.exec_void(&mut *tx, OP, sql, (certificate_id, tenant, &device.id))
                .await?;
            tx.commit().await.db(OP)?;
            let mut updated = certificate;
            updated.kind = CertificateKind::Device;
            updated.activated_at = Some(now);
            updated.retired_at = None;
            return Ok(CertificateActivate::Activated(updated));
        }
        if device.current_certificate_id.as_ref() == Some(certificate_id)
            && certificate.kind == CertificateKind::Device
            && valid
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
    ) -> Result<Vec<WakeRow>> {
        const OP: &str = "list wake rows";
        let limit = i64::from(limit.clamp(1, 200));
        let sql = "SELECT id, tenant_id, device_id, reason, created_at FROM wake_rows WHERE device_id = ? AND id > ? ORDER BY id ASC LIMIT ?";
        self.records(&self.pool, OP, sql, (device, after_id, limit))
            .await
    }
    async fn wake_latest_id(&self) -> Result<i64> {
        let sql = "SELECT MAX(id) FROM wake_rows";
        let latest: Option<i64> = self
            .one(&self.pool, "get latest wake row id", sql, ())
            .await?;
        Ok(latest.unwrap_or(0))
    }

    async fn pki_state_get(&self, key: &str) -> Result<Option<PkiStateRecord>> {
        const OP: &str = "get PKI state";
        let key_col = D::pki_key();
        let sql = format!("SELECT {key_col}, value, updated_at FROM pki_state WHERE {key_col} = ?");
        self.record_opt(&self.pool, OP, sql, key).await
    }
    async fn pki_state_put(&self, key: &str, value: &str, now: Timestamp) -> Result<()> {
        let key_col = D::pki_key();
        let sql = format!(
            "INSERT INTO pki_state ({key_col}, value, updated_at) VALUES (?, ?, ?) {}",
            D::upsert_update(key_col, "value, updated_at")
        );
        let binds = (key, value, &now);
        self.exec_void(&self.pool, "put PKI state", sql, binds)
            .await
    }

    async fn lease_acquire(
        &self,
        name: &str,
        holder: &str,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<bool> {
        const OP: &str = "acquire depot lease";
        let mut tx = self.begin(OP).await?;
        let sql = "INSERT INTO depot_leases (name, holder, expires_at) VALUES (?, ?, ?) {}"
            .replace("{}", &*D::upsert_ignore("name", "name"));
        let acquired = self
            .exec_bool(&mut *tx, OP, sql, (name, holder, &expires_at))
            .await?
            || {
                let sql = "UPDATE depot_leases SET holder = ?, expires_at = ? WHERE name = ? AND (holder = ? OR expires_at <= ?)";
                let binds = (holder, &expires_at, name, holder, &now);
                self.exec_bool(&mut *tx, OP, sql, binds).await?
                    || {
                        let sql = "SELECT holder FROM depot_leases WHERE name = ?";
                        let existing: Option<(Text,)> = self.opt(&mut *tx, OP, sql, name).await?;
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
    async fn lease_release(&self, name: &str, holder: &str) -> Result<bool> {
        let sql = "DELETE FROM depot_leases WHERE name = ? AND holder = ?";
        let binds = (name, holder);
        self.exec_bool(&self.pool, "release depot lease", sql, binds)
            .await
    }

    async fn android_cleanup(
        &self,
        now: Timestamp,
        pending_cert_cutoff: Timestamp,
        unenroll_window_cutoff: Timestamp,
    ) -> Result<CleanupCounts> {
        const OP: &str = "Android cleanup";
        let mut tx = self.begin(OP).await?;
        let sql =
            "DELETE FROM enrollment_sessions WHERE consumed_at IS NOT NULL OR expires_at <= ?";
        let enrollment_sessions = self.exec(&mut *tx, OP, sql, &now).await?;
        let sql2 = "DELETE FROM enrollment_tokens WHERE consumed_at IS NOT NULL OR expires_at <= ?";
        let enrollment_tokens = self.exec(&mut *tx, OP, sql2, &now).await?;
        let sql3 = "UPDATE devices SET pending_certificate_id = NULL WHERE pending_certificate_id IN (SELECT id FROM issued_certificates WHERE kind = 'pending_device' AND retired_at IS NULL AND revoked_at IS NULL AND issued_at < ?)";
        self.exec(&mut *tx, OP, sql3, &pending_cert_cutoff).await?;
        let sql4 = "UPDATE issued_certificates SET retired_at = ? WHERE kind = 'pending_device' AND retired_at IS NULL AND revoked_at IS NULL AND issued_at < ?";
        let binds = (&now, &pending_cert_cutoff);
        let pending_certificates = self.exec(&mut *tx, OP, sql4, binds).await?;
        let sql5 = "DELETE FROM android_manifests WHERE created_at < ? AND NOT EXISTS (SELECT 1 FROM deployment_android da WHERE da.tenant_id = android_manifests.tenant_id AND da.manifest_token = android_manifests.token) AND NOT EXISTS (SELECT 1 FROM devices d WHERE d.tenant_id = android_manifests.tenant_id AND d.manifest_token = android_manifests.token)";
        let manifests = self.exec(&mut *tx, OP, sql5, &pending_cert_cutoff).await?;
        let sql6 = "UPDATE devices SET state = 'unenroll_unconfirmed' WHERE state = 'unenrolling' AND EXISTS (SELECT 1 FROM device_actions a WHERE a.tenant_id = devices.tenant_id AND a.device_id = devices.id AND a.platform = 'android' AND a.action_type IN ('unenroll', 'wipe') AND a.cancelled_at IS NULL AND a.failed_at IS NULL AND a.completed_at IS NULL AND COALESCE(a.acknowledged_at, a.delivered_at, a.requested_at) < ?)";
        self.exec(&mut *tx, OP, sql6, &unenroll_window_cutoff)
            .await?;
        tx.commit().await.db(OP)?;
        Ok(CleanupCounts {
            enrollment_sessions,
            enrollment_tokens,
            pending_certificates,
            manifests,
        })
    }
    async fn session_get(&self, id: &SessionId) -> Result<Option<SessionRecord>> {
        let sql = "SELECT id, email, kind, principal, client_id, scopes, idp, created_at, expires_at, revoked_at FROM sessions WHERE id = ?";
        self.record_opt(&self.pool, "get session", sql, id.as_str())
            .await
    }

    async fn access_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>> {
        self.token_session(TokenTable::Access, id, secret_sha256)
            .await
    }

    async fn refresh_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>> {
        self.token_session(TokenTable::Refresh, id, secret_sha256)
            .await
    }

    async fn session_revoke_by_id(&self, id: &SessionId, now: Timestamp) -> Result<bool> {
        let sql = "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL";
        let binds = (&now, id.as_str());
        self.exec_bool(&self.pool, "revoke session", sql, binds)
            .await
    }

    async fn oauth_request_create(&self, request: NewOAuthRequest) -> Result<()> {
        let sql = "INSERT INTO oauth_requests (id, client_id, client_source, client_snapshot, redirect_uri, scopes, pkce_challenge, state, device_code_hash, user_code, poll_interval, status, expires_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)";
        self.exec_void(&self.pool, "create oauth request", sql, &request)
            .await
    }
    async fn oauth_request_get(&self, id: &str) -> Result<Option<OAuthRequestRecord>> {
        self.oauth_request_by(OAuthColumn::Id, id).await
    }

    async fn oauth_request_find_by_user_code(
        &self,
        user_code: &str,
    ) -> Result<Option<OAuthRequestRecord>> {
        self.oauth_request_by(OAuthColumn::UserCode, user_code)
            .await
    }

    async fn oauth_request_find_by_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>> {
        self.oauth_request_by(OAuthColumn::CodeHash, hash.as_slice())
            .await
    }

    async fn oauth_request_find_by_device_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>> {
        self.oauth_request_by(OAuthColumn::DeviceCodeHash, hash.as_slice())
            .await
    }

    async fn oauth_request_approve(
        &self,
        id: &str,
        session_id: &SessionId,
        email: &Email,
        code_hash: Option<&[u8; 32]>,
        code_expires_at: Option<Timestamp>,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>> {
        let status = if code_hash.is_some() {
            OAuthRequestStatus::CodeIssued
        } else {
            OAuthRequestStatus::Approved
        };
        let sql = "UPDATE oauth_requests SET status = ?, session_id = ?, approved_by = ?, approved_at = ?, code_hash = ?, code_expires_at = ? WHERE id = ? AND status = 'pending' AND expires_at > ?";
        let binds = (
            &status,
            session_id,
            email,
            &now,
            code_hash,
            &code_expires_at,
            id,
            &now,
        );
        if !self
            .exec_bool(&self.pool, "approve oauth request", sql, binds)
            .await?
        {
            return Ok(None);
        }
        self.oauth_request_by(OAuthColumn::Id, id).await
    }
    async fn oauth_request_deny(
        &self,
        id: &str,
        session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>> {
        let sql = "UPDATE oauth_requests SET status = 'denied', session_id = ?, approved_at = ? WHERE id = ? AND status = 'pending' AND expires_at > ?";
        let binds = (session_id, &now, id, &now);
        if !self
            .exec_bool(&self.pool, "deny oauth request", sql, binds)
            .await?
        {
            return Ok(None);
        }
        self.oauth_request_by(OAuthColumn::Id, id).await
    }
    async fn oauth_request_consume(
        &self,
        id: &str,
        issued_session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>> {
        let sql = "UPDATE oauth_requests SET status = 'consumed', consumed_at = ?, issued_session_id = ? WHERE id = ? AND status IN ('approved', 'code_issued') AND consumed_at IS NULL";
        let binds = (&now, issued_session_id, id);
        if !self
            .exec_bool(&self.pool, "consume oauth request", sql, binds)
            .await?
        {
            return Ok(None);
        }
        self.oauth_request_by(OAuthColumn::Id, id).await
    }
    async fn oauth_request_touch_poll(&self, id: &str, at: Timestamp) -> Result<()> {
        let sql = "UPDATE oauth_requests SET last_polled_at = ? WHERE id = ?";
        let binds = (&at, id);
        self.exec_void(&self.pool, "update oauth poll time", sql, binds)
            .await
    }

    async fn oauth_client_create(&self, client: NewOAuthClient) -> Result<()> {
        let sql = "INSERT INTO oauth_clients (client_id, metadata, redirect_uris, registered_ip, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)";
        self.exec_void(&self.pool, "create oauth client", sql, &client)
            .await
    }
    async fn oauth_client_get(&self, client_id: &str) -> Result<Option<OAuthClientRecord>> {
        let sql =
            "SELECT client_id, metadata, redirect_uris FROM oauth_clients WHERE client_id = ?";
        self.record_opt(&self.pool, "get oauth client", sql, client_id)
            .await
    }
    async fn oauth_client_count(&self) -> Result<u64> {
        let sql = "SELECT COUNT(*) FROM oauth_clients";
        let count: i64 = self.one(&self.pool, "count oauth clients", sql, ()).await?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    async fn passkey_create(&self, passkey: NewPasskey) -> Result<()> {
        let sql = "INSERT INTO passkeys (credential_id, email, public_key, sign_count, transports, aaguid, name, created_at, last_used_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL)";
        self.exec_void(&self.pool, "create passkey", sql, &passkey)
            .await
    }
    async fn passkey_list_for(&self, email: &Email) -> Result<Vec<PasskeyRecord>> {
        let sql = "SELECT credential_id, email, public_key, sign_count, transports FROM passkeys WHERE email = ? ORDER BY created_at";
        self.records(&self.pool, "list passkeys", sql, email.as_str())
            .await
    }

    async fn passkey_get(&self, credential_id: &str) -> Result<Option<PasskeyRecord>> {
        let sql = "SELECT credential_id, email, public_key, sign_count, transports FROM passkeys WHERE credential_id = ?";
        self.record_opt(&self.pool, "get passkey", sql, credential_id)
            .await
    }

    async fn passkey_update_use(
        &self,
        credential_id: &str,
        sign_count: u64,
        now: Timestamp,
    ) -> Result<bool> {
        let sql = "UPDATE passkeys SET sign_count = ?, last_used_at = ? WHERE credential_id = ?";
        let binds = (&sign_count, &now, credential_id);
        self.exec_bool(&self.pool, "update passkey use", sql, binds)
            .await
    }
    async fn apple_device_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleDeviceRecord>> {
        self.load_apple_device(&self.pool, tenant, id, "get Apple device")
            .await
    }

    async fn apple_device_get_by_udid(
        &self,
        tenant: &TenantId,
        udid: &str,
    ) -> Result<Option<AppleDeviceRecord>> {
        self.load_apple_device_by_udid(&self.pool, tenant, udid, "get Apple device by udid")
            .await
    }

    async fn apple_device_get_by_certificate(
        &self,
        certificate_id: &str,
    ) -> Result<Option<AppleDeviceRecord>> {
        let sql = "SELECT id, tenant_id, udid, enrollment_id, serial_number, device_name, model, model_identifier, product_name, os_version, build_version, state, certificate_id, topic, push_token, push_magic, unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at, unenrolled_at, created_at, supervised FROM apple_devices WHERE certificate_id = ? LIMIT 1";
        self.record_opt(
            &self.pool,
            "get Apple device by certificate",
            sql,
            certificate_id,
        )
        .await
    }

    async fn apple_device_list(
        &self,
        tenant: &TenantId,
        filter: AppleDeviceFilter,
    ) -> Result<AppleDevicePage> {
        const OP: &str = "list Apple devices";
        let limit = filter.limit.clamp(1, 100) as usize;
        let state = filter.state.map(AppleDeviceState::as_str);
        let mut sql = "SELECT id, tenant_id, udid, enrollment_id, serial_number, device_name, model, model_identifier, product_name, os_version, build_version, state, certificate_id, topic, push_token, push_magic, unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at, unenrolled_at, created_at, supervised FROM apple_devices WHERE tenant_id = ?".to_owned();
        sql.push_str(if state.is_some() {
            " AND state = ?"
        } else {
            ""
        });
        if filter.search.is_some() {
            sql.push_str(" AND (INSTR(LOWER(id), LOWER(?)) > 0 OR INSTR(LOWER(udid), LOWER(?)) > 0 OR INSTR(LOWER(COALESCE(serial_number, '')), LOWER(?)) > 0 OR INSTR(LOWER(COALESCE(device_name, '')), LOWER(?)) > 0 OR INSTR(LOWER(COALESCE(model, '')), LOWER(?)) > 0)");
        }
        sql.push_str(if filter.cursor.is_some() {
            " AND id > ?"
        } else {
            ""
        });
        sql.push_str(" ORDER BY id ASC LIMIT ?");
        let mut query = crate::query::<D>(sql).bind_all(tenant);
        if let Some(state) = state {
            query = query.bind(state);
        }
        if let Some(search) = &filter.search {
            query = query.bind_each(std::iter::repeat_n(search.as_str(), 5));
        }
        if let Some(cursor) = &filter.cursor {
            query = query.bind(cursor);
        }
        let rows = query
            .bind(i64::from(limit as u32) + 1)
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        let has_more = rows.len() > limit;
        let items = rows
            .iter()
            .take(limit)
            .map(|row| AppleDeviceRecord::from_record(row, OP))
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = has_more
            .then(|| items.last().map(|d| d.id.clone()))
            .flatten();
        Ok(AppleDevicePage { items, next_cursor })
    }
    async fn apple_device_count(&self, tenant: &TenantId) -> Result<u32> {
        const OP: &str = "count Apple devices";
        let sql = "SELECT COUNT(*) FROM apple_devices WHERE tenant_id = ? AND state IN ('enrolling', 'enrolled')";
        let count: i64 = self.one(&self.pool, OP, sql, tenant).await?;
        decode_u32(count, OP)
    }

    async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> Result<AppleDeviceRecord> {
        const OP: &str = "authenticate Apple device";
        let mut tx = self.begin(OP).await?;
        let existing = self
            .load_apple_device_by_udid(&mut *tx, &input.tenant_id, &input.udid, OP)
            .await?;
        let fields = (
            input.enrollment_id.as_deref(),
            input.serial_number.as_deref(),
            input.device_name.as_deref(),
            input.model.as_deref(),
            input.model_identifier.as_deref(),
            input.product_name.as_deref(),
            input.os_version.as_deref(),
            input.build_version.as_deref(),
        );
        let device_id = if let Some(existing) = existing {
            let sql = "UPDATE apple_devices SET enrollment_id = ?, serial_number = ?, device_name = ?, model = ?, model_identifier = ?, product_name = ?, os_version = ?, build_version = ?, state = 'enrolling', certificate_id = ?, topic = NULL, push_token = NULL, push_magic = NULL, unlock_token = NULL, bootstrap_token = NULL, facts = '{}', manifest_token = NULL, supervised = NULL, last_check_in_at = ?, enrolled_at = NULL, unenrolled_at = NULL WHERE tenant_id = ? AND id = ?";
            let binds = (
                fields,
                &input.certificate_id,
                &input.now,
                &input.tenant_id,
                &existing.id,
            );
            self.exec(&mut *tx, OP, sql, binds).await?;
            existing.id
        } else {
            let sql = "INSERT INTO apple_devices (id, tenant_id, udid, enrollment_id, serial_number, device_name, model, model_identifier, product_name, os_version, build_version, state, certificate_id, topic, push_token, push_magic, unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at, unenrolled_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'enrolling', ?, NULL, NULL, NULL, NULL, NULL, '{}', NULL, ?, NULL, NULL, ?)";
            self.exec(&mut *tx, OP, sql, &input).await?;
            input.new_device_id.clone()
        };
        let sql =
            "UPDATE apple_issued_certificates SET device_id = ? WHERE tenant_id = ? AND id = ?";
        let binds = (&device_id, &input.tenant_id, &input.certificate_id);
        self.exec_void(&mut *tx, OP, sql, binds).await?;
        let record = self
            .load_apple_device(&mut *tx, &input.tenant_id, &device_id, OP)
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
    ) -> Result<Option<AppleDeviceRecord>> {
        let _ = input.awaiting_configuration;
        let sql = "UPDATE apple_devices SET topic = ?, push_token = ?, push_magic = ?, unlock_token = COALESCE(?, unlock_token), enrolled_at = CASE WHEN state = 'enrolling' AND enrolled_at IS NULL THEN ? ELSE enrolled_at END, state = CASE WHEN state = 'enrolling' THEN 'enrolled' ELSE state END, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (&input, tenant, device_id);
        self.apply_apple_device_update("update Apple device token", sql, binds, tenant, device_id)
            .await
    }
    async fn apple_device_checkout(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>> {
        let sql = "UPDATE apple_devices SET state = 'unenrolled', unenrolled_at = ?, topic = NULL, push_token = NULL, push_magic = NULL, unlock_token = NULL, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (&now, &now, tenant, device_id);
        self.apply_apple_device_update("checkout Apple device", sql, binds, tenant, device_id)
            .await
    }

    async fn apple_device_set_bootstrap_token(
        &self,
        tenant: &TenantId,
        device_id: &str,
        token: Option<Vec<u8>>,
        now: Timestamp,
    ) -> Result<bool> {
        let sql = "UPDATE apple_devices SET bootstrap_token = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (token.as_deref(), &now, tenant, device_id);
        self.exec_bool(&self.pool, "set Apple bootstrap token", sql, binds)
            .await
    }

    async fn apple_device_set_facts(
        &self,
        tenant: &TenantId,
        device_id: &str,
        facts: &str,
        manifest_token: Option<&Sha256>,
        now: Timestamp,
    ) -> Result<bool> {
        let sql = "UPDATE apple_devices SET facts = ?, manifest_token = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (facts, manifest_token, &now, tenant, device_id);
        self.exec_bool(&self.pool, "set Apple device facts", sql, binds)
            .await
    }
    async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> Result<bool> {
        let sql = "UPDATE apple_devices SET supervised = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (i64::from(supervised), &now, tenant, device_id);
        self.exec_bool(&self.pool, "set Apple device supervised", sql, binds)
            .await
    }

    async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> Result<bool> {
        let sql = "UPDATE apple_devices SET manifest_token = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (manifest_token.as_hex(), &now, tenant, device_id);
        self.exec_bool(&self.pool, "set Apple device manifest", sql, binds)
            .await
    }

    async fn apple_device_touch(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<bool> {
        let sql = "UPDATE apple_devices SET last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (&now, tenant, device_id);
        self.exec_bool(&self.pool, "touch Apple device", sql, binds)
            .await
    }

    async fn apple_device_clear_push(&self, tenant: &TenantId, device_id: &str) -> Result<bool> {
        let sql = "UPDATE apple_devices SET topic = NULL, push_token = NULL, push_magic = NULL WHERE tenant_id = ? AND id = ?";
        let binds = (tenant, device_id);
        self.exec_bool(&self.pool, "clear Apple device push", sql, binds)
            .await
    }

    async fn apple_device_set_state(
        &self,
        tenant: &TenantId,
        device_id: &str,
        state: AppleDeviceState,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>> {
        let sql = "UPDATE apple_devices SET state = ?, unenrolled_at = CASE WHEN ? = 'unenrolled' THEN ? ELSE unenrolled_at END WHERE tenant_id = ? AND id = ?";
        let binds = (state.as_str(), state.as_str(), &now, tenant, device_id);
        self.apply_apple_device_update("set Apple device state", sql, binds, tenant, device_id)
            .await
    }

    async fn apple_user_channel_upsert(
        &self,
        channel: NewAppleUserChannel,
    ) -> Result<AppleUserChannelRecord> {
        const OP: &str = "upsert Apple user channel";
        let mut tx = self.begin(OP).await?;
        let sql = format!(
            "INSERT INTO apple_user_channels (tenant_id, device_id, user_id, enrollment_id, user_short_name, user_long_name, topic, push_token, push_magic, configured, updated_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) {}",
            D::upsert_update(
                "tenant_id, device_id, user_id",
                "enrollment_id, user_short_name, user_long_name, topic, push_token, push_magic, configured, updated_at"
            )
        );
        self.exec_void(&mut *tx, OP, sql, &channel).await?;
        let record = self
            .load_apple_user_channel(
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
    ) -> Result<Vec<AppleUserChannelRecord>> {
        let sql = "SELECT tenant_id, device_id, user_id, enrollment_id, user_short_name, user_long_name, topic, push_token, push_magic, configured, updated_at, created_at FROM apple_user_channels WHERE tenant_id = ? AND device_id = ? ORDER BY user_id ASC";
        let binds = (tenant, device_id);
        self.records(&self.pool, "list Apple user channels", sql, binds)
            .await
    }

    async fn apple_user_channel_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<Option<AppleUserChannelRecord>> {
        self.load_apple_user_channel(
            &self.pool,
            tenant,
            device_id,
            user_id,
            "get Apple user channel",
        )
        .await
    }
    async fn apple_user_channel_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<bool> {
        let sql = "UPDATE apple_user_channels SET topic = NULL, push_token = NULL, push_magic = NULL WHERE tenant_id = ? AND device_id = ? AND user_id = ?";
        let binds = (tenant, device_id, user_id);
        self.exec_bool(&self.pool, "clear Apple user channel push", sql, binds)
            .await
    }

    async fn apple_enrollment_create(
        &self,
        enrollment: NewAppleEnrollment,
    ) -> Result<AppleEnrollmentRecord> {
        let record = AppleEnrollmentRecord {
            id: enrollment.id,
            tenant_id: enrollment.tenant_id,
            token_sha256: enrollment.token_sha256.to_vec(),
            expires_at: enrollment.expires_at,
            max_devices: enrollment.max_devices,
            created_at: enrollment.created_at,
        };
        let sql = "INSERT INTO apple_enrollments (id, tenant_id, token_sha256, expires_at, max_devices, created_at) VALUES (?, ?, ?, ?, ?, ?)";
        self.exec_void(&self.pool, "create Apple enrollment", sql, &record)
            .await?;
        Ok(record)
    }
    async fn apple_enrollment_get_by_token(
        &self,
        token_sha256: &[u8; 32],
    ) -> Result<Option<AppleEnrollmentRecord>> {
        let sql = "SELECT id, tenant_id, token_sha256, expires_at, max_devices, created_at FROM apple_enrollments WHERE token_sha256 = ?";
        self.record_opt(
            &self.pool,
            "get Apple enrollment by token",
            sql,
            token_sha256,
        )
        .await
    }

    async fn apple_enrollment_delete(&self, tenant: &TenantId, id: &str) -> Result<bool> {
        let sql = "DELETE FROM apple_enrollments WHERE tenant_id = ? AND id = ?";
        let binds = (tenant, id);
        self.exec_bool(&self.pool, "delete Apple enrollment", sql, binds)
            .await
    }

    async fn apple_scep_challenge_create(&self, challenge: NewAppleScepChallenge) -> Result<()> {
        let sql = "INSERT INTO apple_scep_challenges (challenge_sha256, tenant_id, enrollment_id, expires_at, consumed_at, created_at) VALUES (?, ?, ?, ?, NULL, ?)";
        self.exec_void(&self.pool, "create Apple SCEP challenge", sql, &challenge)
            .await
    }
    async fn apple_scep_challenge_consume(
        &self,
        challenge_sha256: &[u8; 32],
        now: Timestamp,
    ) -> Result<Option<AppleScepChallengeRecord>> {
        const OP: &str = "consume Apple SCEP challenge";
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE apple_scep_challenges SET consumed_at = ? WHERE challenge_sha256 = ? AND consumed_at IS NULL AND expires_at > ?";
        let binds = (&now, challenge_sha256, &now);
        if !self.exec_bool(&mut *tx, OP, sql, binds).await? {
            rollback_return!(tx, OP, None);
        }
        let sql = "SELECT challenge_sha256, tenant_id, enrollment_id, expires_at, consumed_at, created_at FROM apple_scep_challenges WHERE challenge_sha256 = ?";
        let record = self
            .record_opt::<AppleScepChallengeRecord>(&mut *tx, OP, sql, challenge_sha256)
            .await?
            .ok_or_else(|| data_error(OP, "consumed SCEP challenge disappeared".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(Some(record))
    }
    async fn apple_ca_history(&self, tenant: &TenantId) -> Result<Vec<AppleCaRecord>> {
        let sql = "SELECT tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at, not_after, retired_at, is_current FROM apple_ca WHERE tenant_id = ? ORDER BY generation DESC, issuer_id ASC";
        self.records(&self.pool, "list Apple CA history", sql, tenant)
            .await
    }

    async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord> {
        const OP: &str = "add Apple CA";
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE apple_ca SET is_current = 0, retired_at = COALESCE(retired_at, ?) WHERE tenant_id = ? AND is_current = 1";
        self.exec_void(&mut *tx, OP, sql, (&ca.created_at, &ca.tenant_id))
            .await?;
        let sql = "INSERT INTO apple_ca (tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at, not_after, retired_at, is_current) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, 1)";
        self.exec_void(&mut *tx, OP, sql, &ca).await?;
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
    ) -> Result<AppleIssuedCertificateRecord> {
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
        let sql = "INSERT INTO apple_issued_certificates (id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem, issued_at, expires_at, revoked_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL)";
        self.exec_void(&self.pool, "create Apple certificate", sql, &record)
            .await?;
        Ok(record)
    }
    async fn apple_certificate_find_by_serial(
        &self,
        serial: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>> {
        let sql = "SELECT id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem, issued_at, expires_at, revoked_at FROM apple_issued_certificates WHERE serial = ?";
        self.record_opt(&self.pool, "find Apple certificate by serial", sql, serial)
            .await
    }

    async fn apple_certificate_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>> {
        let op = "get Apple certificate";
        let sql = "SELECT id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem, issued_at, expires_at, revoked_at FROM apple_issued_certificates WHERE tenant_id = ? AND id = ?";
        self.record_opt(&self.pool, op, sql, (tenant, id)).await
    }

    async fn apple_certificate_bind_device(
        &self,
        tenant: &TenantId,
        certificate_id: &str,
        device_id: &str,
    ) -> Result<bool> {
        let sql =
            "UPDATE apple_issued_certificates SET device_id = ? WHERE tenant_id = ? AND id = ?";
        let binds = (device_id, tenant, certificate_id);
        self.exec_bool(&self.pool, "bind Apple certificate to device", sql, binds)
            .await
    }

    async fn apple_certificate_revoke_for_device(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<u32> {
        const OP: &str = "revoke Apple certificates for device";
        let sql = "UPDATE apple_issued_certificates SET revoked_at = ? WHERE tenant_id = ? AND device_id = ? AND revoked_at IS NULL";
        let binds = (&now, tenant, device_id);
        let updated = self.exec(&self.pool, OP, sql, binds).await?;
        decode_u32(updated as i64, OP)
    }

    async fn apple_command_queue(&self, command: NewAppleCommand) -> Result<AppleCommandRecord> {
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
        let sql = "INSERT INTO apple_commands (id, tenant_id, device_id, user_id, command_type, payload, state, created_at, delivered_at, acknowledged_at, result) VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL)";
        self.exec_void(&self.pool, "queue Apple command", sql, &record)
            .await?;
        Ok(record)
    }
    async fn apple_command_next(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleCommandRecord>> {
        const OP: &str = "take next Apple command";
        let mut tx = self.begin(OP).await?;
        let sql = "SELECT id FROM apple_commands WHERE tenant_id = ? AND device_id = ? AND user_id IS NULL AND state = 'queued' ORDER BY created_at ASC, id ASC LIMIT 1{}".replace("{}", &*D::lock_clause());
        let row: Option<(Text,)> = self.opt(&mut *tx, OP, sql, (tenant, device_id)).await?;
        let Some((command_id,)) = row else {
            rollback_return!(tx, OP, None);
        };
        let sql = "UPDATE apple_commands SET state = 'delivered', delivered_at = ? WHERE tenant_id = ? AND id = ? AND state = 'queued'";
        if !self
            .exec_bool(&mut *tx, OP, sql, (&now, tenant, &command_id))
            .await?
        {
            rollback_return!(tx, OP, None);
        }
        let sql = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?) WHERE tenant_id = ? AND id = ? AND platform = 'apple'";
        self.exec_void(&mut *tx, OP, sql, (&now, tenant, &command_id))
            .await?;
        let sql = "SELECT id, tenant_id, device_id, user_id, command_type, payload, state, created_at, delivered_at, acknowledged_at, result FROM apple_commands WHERE tenant_id = ? AND id = ?";
        let record: Option<AppleCommandRecord> = self
            .record_opt(&mut *tx, OP, sql, (tenant, &command_id))
            .await?;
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
    ) -> Result<bool> {
        const OP: &str = "complete Apple command";
        let mut tx = self.begin(OP).await?;
        if status.eq_ignore_ascii_case("notnow") {
            let sql = "UPDATE apple_commands SET state = 'queued' WHERE tenant_id = ? AND id = ? AND acknowledged_at IS NULL";
            if !self
                .exec_bool(&mut *tx, OP, sql, (tenant, command_id))
                .await?
            {
                rollback_return!(tx, OP, false);
            }
            tx.commit().await.db(OP)?;
            return Ok(true);
        }
        let sql = "UPDATE apple_commands SET state = ?, acknowledged_at = ?, result = ? WHERE tenant_id = ? AND id = ? AND acknowledged_at IS NULL";
        let binds = (status, &now, result, tenant, command_id);
        if !self.exec_bool(&mut *tx, OP, sql, binds).await? {
            rollback_return!(tx, OP, false);
        }
        if status.eq_ignore_ascii_case("acknowledged") {
            let sql = "UPDATE device_actions SET acknowledged_at = COALESCE(acknowledged_at, ?), completed_at = COALESCE(completed_at, ?) WHERE tenant_id = ? AND id = ? AND platform = 'apple' AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
            self.exec_void(&mut *tx, OP, sql, (&now, &now, tenant, command_id))
                .await?;
        } else {
            let error = result.unwrap_or(status);
            let sql = "UPDATE device_actions SET acknowledged_at = COALESCE(acknowledged_at, ?), failed_at = COALESCE(failed_at, ?), error = COALESCE(?, error) WHERE tenant_id = ? AND id = ? AND platform = 'apple' AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
            self.exec_void(&mut *tx, OP, sql, (&now, &now, error, tenant, command_id))
                .await?;
        }
        tx.commit().await.db(OP)?;
        Ok(true)
    }
    async fn apple_command_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<AppleCommandRecord>> {
        let sql = "SELECT id, tenant_id, device_id, user_id, command_type, payload, state, created_at, delivered_at, acknowledged_at, result FROM apple_commands WHERE tenant_id = ? AND device_id = ? ORDER BY created_at ASC, id ASC";
        let binds = (tenant, device_id);
        self.records(&self.pool, "list Apple commands", sql, binds)
            .await
    }

    async fn apple_apns_request_create(
        &self,
        request: NewAppleApnsRequest,
    ) -> Result<AppleApnsRequestRecord> {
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
        let sql = "INSERT INTO apple_apns_requests (id, tenant_id, apple_id, encrypted_key, csr_der, link_id, poll_token, verification_url, state, created_by, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
        self.exec_void(&self.pool, OP, sql, &record).await?;
        Ok(record)
    }
    async fn apple_apns_request_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleApnsRequestRecord>> {
        let op = "get Apple APNs request";
        let sql = "SELECT id, tenant_id, apple_id, encrypted_key, csr_der, link_id, poll_token, verification_url, state, plist, certificate_pem, topic, fingerprint, not_before, not_after, created_by, imported_by, created_at, updated_at, completed_at FROM apple_apns_requests WHERE tenant_id = ? AND id = ?";
        self.record_opt(&self.pool, op, sql, (tenant, id)).await
    }

    async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<AppleApnsRequestRecord>> {
        let sql = "SELECT id, tenant_id, apple_id, encrypted_key, csr_der, link_id, poll_token, verification_url, state, plist, certificate_pem, topic, fingerprint, not_before, not_after, created_by, imported_by, created_at, updated_at, completed_at FROM apple_apns_requests WHERE tenant_id = ? ORDER BY created_at DESC, id DESC";
        self.records(&self.pool, "list Apple APNs requests", sql, tenant)
            .await
    }

    async fn apple_apns_request_set_state(
        &self,
        tenant: &TenantId,
        id: &str,
        state: &str,
        plist: Option<&[u8]>,
        now: Timestamp,
    ) -> Result<bool> {
        let sql = "UPDATE apple_apns_requests SET state = ?, plist = ?, updated_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (state, plist, &now, tenant, id);
        self.exec_bool(&self.pool, "set Apple APNs request state", sql, binds)
            .await
    }

    async fn apple_apns_request_complete(
        &self,
        tenant: &TenantId,
        id: &str,
        import: AppleApnsImport,
    ) -> Result<bool> {
        let sql = "UPDATE apple_apns_requests SET state = 'imported', certificate_pem = ?, topic = ?, fingerprint = ?, not_before = ?, not_after = ?, imported_by = ?, completed_at = ?, updated_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (&import, tenant, id);
        self.exec_bool(&self.pool, "complete Apple APNs request", sql, binds)
            .await
    }
    async fn apple_ca_current(&self, tenant: &TenantId) -> Result<Option<AppleCaRecord>> {
        let sql = "SELECT tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at, not_after, retired_at, is_current FROM apple_ca WHERE tenant_id = ? AND is_current = 1 ORDER BY generation DESC LIMIT 1";
        self.record_opt(&self.pool, "get current Apple CA", sql, tenant)
            .await
    }
}
