//! Shared SQL depot implementation for tenants, auth, deployments and devices.

use std::collections::{BTreeSet, HashMap, HashSet};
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
type EnrollmentTokenRow = (Vec<u8>, Text, Option<Text>, Text, Option<Text>, Text);

const DEVICE_COLUMNS: &str = "id, tenant_id, mode, state, facts, manifest_token, last_status_token, statuses, last_error, current_certificate_id, pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at, last_check_in_at, created_at";
const DEVICE_ACTION_COLUMNS: &str = "id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error";
const CERTIFICATE_COLUMNS: &str = "id, tenant_id, device_id, serial, issuer_id, kind, certificate_chain_pem, csr_public_key_sha256, issued_at, expires_at, activated_at, retired_at, revoked_at";
const SESSION_COLUMNS: &str = "id, tenant_id, mode, csr_public_key_sha256, pkce_challenge, state, token_sha256, email, code_sha256, approver, expires_at, approved_at, consumed_at, device_id, certificate_id, created_at";
const OAUTH_REQUEST_COLUMNS: &str = "id, client_id, client_source, client_snapshot, redirect_uri, scopes, pkce_challenge, state, session_id, approved_by, status, code_hash, code_expires_at, device_code_hash, user_code, poll_interval, last_polled_at, issued_session_id, expires_at, created_at, approved_at, consumed_at";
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

const ANDROID_UNENROLL_COMPLETE_SQL: &str = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?), acknowledged_at = COALESCE(acknowledged_at, ?), completed_at = COALESCE(completed_at, ?) WHERE tenant_id = ? AND device_id = ? AND platform = 'android' AND action_type IN ('unenroll', 'wipe') AND cancelled_at IS NULL AND failed_at IS NULL AND completed_at IS NULL";
const SESSION_FOR_TOKEN_SELECT: &str = "SELECT s.id, s.email, s.kind, s.principal, s.client_id, s.scopes, s.idp, s.created_at, s.expires_at, s.revoked_at, t.secret_sha256";

fn bool_int(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

fn parse_version(value: i64, op: &'static str) -> Result<DeploymentVersion, Error> {
    let value = u32::try_from(value)
        .map_err(|_| data_error(op, format!("invalid deployment version {value}")))?;
    DeploymentVersion::new(value).db(op)
}

fn opt_version(value: Option<i64>, op: &'static str) -> Result<Option<DeploymentVersion>, Error> {
    value.map(|value| parse_version(value, op)).transpose()
}

fn decode_status(value: &str, op: &'static str) -> Result<DeploymentStatus, Error> {
    match value {
        "pending" => Ok(DeploymentStatus::Pending),
        "approved" => Ok(DeploymentStatus::Approved),
        other => Err(data_error(
            op,
            format!("invalid deployment status '{other}'"),
        )),
    }
}

fn decode_actor(value: &str, op: &'static str) -> Result<Actor, Error> {
    serde_json::from_str(value).db(op)
}

fn decode_email(value: &str, op: &'static str) -> Result<Email, Error> {
    Email::parse(value).db(op)
}

fn decode_secret_name(value: &str, op: &'static str) -> Result<SecretName, Error> {
    SecretName::parse(value).db(op)
}

fn decode_sha256(value: &str, op: &'static str) -> Result<Sha256, Error> {
    Sha256::from_hex(value).db(op)
}

fn decode_size(value: i64, op: &'static str) -> Result<u64, Error> {
    u64::try_from(value).map_err(|_| data_error(op, format!("invalid file size {value}")))
}

fn decode_u32(value: i64, op: &'static str) -> Result<u32, Error> {
    u32::try_from(value).map_err(|_| data_error(op, format!("invalid unsigned integer {value}")))
}

fn opt_u32(value: Option<i64>, op: &'static str) -> Result<Option<u32>, Error> {
    value.map(|value| decode_u32(value, op)).transpose()
}

fn decode_mode(value: &str, op: &'static str) -> Result<ManagementMode, Error> {
    match value {
        "work_profile" => Ok(ManagementMode::WorkProfile),
        "device_owner" => Ok(ManagementMode::DeviceOwner),
        other => Err(data_error(op, format!("invalid management mode '{other}'"))),
    }
}

fn decode_policy_id(value: &str, op: &'static str) -> Result<PolicyId, Error> {
    PolicyId::parse(value).map_err(|error| data_error(op, error))
}

fn decode_device_state(value: &str, op: &'static str) -> Result<DeviceState, Error> {
    DeviceState::parse(value)
        .ok_or_else(|| data_error(op, format!("invalid device state '{value}'")))
}

fn decode_certificate_kind(value: &str, op: &'static str) -> Result<CertificateKind, Error> {
    CertificateKind::parse(value)
        .ok_or_else(|| data_error(op, format!("invalid certificate kind '{value}'")))
}

fn decode_device_platform(value: &str, op: &'static str) -> Result<DevicePlatform, Error> {
    DevicePlatform::parse(value)
        .ok_or_else(|| data_error(op, format!("invalid device platform '{value}'")))
}

fn decode_apple_device_state(value: &str, op: &'static str) -> Result<AppleDeviceState, Error> {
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

fn decode_wake_reason(value: &str, op: &'static str) -> Result<WakeReason, Error> {
    match value {
        "desired_state_changed" => Ok(WakeReason::DesiredStateChanged),
        "command_queued" => Ok(WakeReason::CommandQueued),
        "certificate_revoked" => Ok(WakeReason::CertificateRevoked),
        "unenrolled" => Ok(WakeReason::Unenrolled),
        other => Err(data_error(op, format!("invalid wake reason '{other}'"))),
    }
}

fn decode_optional_mode(
    value: Option<Text>,
    op: &'static str,
) -> Result<Option<ManagementMode>, Error> {
    value.map(|value| decode_mode(&value, op)).transpose()
}

fn encode_warnings(warnings: &[Issue], op: &'static str) -> Result<String, Error> {
    serde_json::to_string(warnings).db(op)
}

fn decode_warnings(raw: Option<Text>, op: &'static str) -> Result<Vec<Issue>, Error> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    if raw.as_str().is_empty() {
        return Ok(Vec::new());
    }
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

fn tenant_from_row(row: TenantRow, op: &'static str) -> Result<Tenant, Error> {
    let (id, name, created_at, active_version, deleted_at) = row;
    let deleted_at = opt_ts(deleted_at, op)?;
    Ok(Tenant {
        id: TenantId::parse(&id).db(op)?,
        name: name.into_string(),
        created_at: decode_ts(&created_at, op)?,
        active_deployment: opt_version(active_version, op)?,
        deleted_at,
        restore_by: deleted_at.map(|deleted_at| deleted_at.add_days(30)),
    })
}

fn deployment_from_row(
    row: DeploymentRow,
    active_version: Option<DeploymentVersion>,
    op: &'static str,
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
    let version = parse_version(version, op)?;
    Ok(Deployment {
        version,
        status: decode_status(&status, op)?,
        active: active_version == Some(version),
        base: opt_version(base, op)?,
        message: message.map(Text::into_string),
        created_at: decode_ts(&created_at, op)?,
        created_by: decode_actor(&created_by, op)?,
        approved_at: opt_ts(approved_at, op)?,
        approved_by: approved_by
            .map(|value| decode_actor(&value, op))
            .transpose()?,
        warnings: decode_warnings(warnings, op)?,
    })
}

/// Records decoded from a backend row, with the operation attached for errors.
trait FromRecord: Sized {
    fn from_record<R: SqlRow>(row: &R, operation: &'static str) -> Result<Self, Error>;
}

macro_rules! from_record {
    ($ty:ty, |$r:ident, $op:ident| $body:block) => {
        impl FromRecord for $ty {
            fn from_record<R: SqlRow>(row: &R, op: &'static str) -> Result<Self, Error> {
                let $r = SqlRecord::new(row, op);
                let $op = op;
                let _ = $op;
                $body
            }
        }
    };
}

from_record! { DeviceRecord, |r, op| {
    Ok(Self {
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
    })

} }

from_record! { DeviceActionRecord, |r, op| {
    Ok(Self {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        device_id: r.string(2)?,
        platform: decode_device_platform(r.text(3)?, op)?,
        action_type: r.string(4)?,
        parameters: r.string(5)?,
        encrypted_secret: r.opt_string(6)?,
        requested_at: r.ts(7)?,
        requested_by: decode_actor(r.text(8)?, op)?,
        delivered_at: r.opt_ts(9)?,
        acknowledged_at: r.opt_ts(10)?,
        completed_at: r.opt_ts(11)?,
        cancelled_at: r.opt_ts(12)?,
        failed_at: r.opt_ts(13)?,
        error: r.opt_string(14)?,
    })

} }

from_record! { IssuedCertificateRecord, |r, op| {
    Ok(Self {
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
    })

} }

from_record! { EnrollmentSessionRecord, |r, op| {
    Ok(Self {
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
    })

} }

from_record! { AppleDeviceRecord, |r, op| {
    Ok(Self {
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
    })

} }

from_record! { AppleUserChannelRecord, |r, op| {
    Ok(Self {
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
    })

} }

from_record! { AppleEnrollmentRecord, |r, op| {
    Ok(Self {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        token_sha256: r.bytes(2)?,
        expires_at: r.ts(3)?,
        max_devices: opt_u32(r.opt_int(4)?, op)?,
        created_at: r.ts(5)?,
    })

} }

from_record! { AppleScepChallengeRecord, |r, op| {
    Ok(Self {
        challenge_sha256: r.bytes(0)?,
        tenant_id: r.tenant_id(1)?,
        enrollment_id: r.string(2)?,
        expires_at: r.ts(3)?,
        consumed_at: r.opt_ts(4)?,
        created_at: r.ts(5)?,
    })

} }

from_record! { AppleCaRecord, |r, op| {
    Ok(Self {
        tenant_id: r.tenant_id(0)?,
        issuer_id: r.string(1)?,
        generation: decode_u32(r.int(2)?, op)?,
        cert_pem: r.string(3)?,
        key_storage_key: r.string(4)?,
        created_at: r.ts(5)?,
        not_after: r.ts(6)?,
        retired_at: r.opt_ts(7)?,
        is_current: r.int(8)? != 0,
    })

} }

from_record! { AppleIssuedCertificateRecord, |r, op| {
    Ok(Self {
        id: r.string(0)?,
        tenant_id: r.tenant_id(1)?,
        device_id: r.opt_string(2)?,
        serial: r.string(3)?,
        issuer_id: r.string(4)?,
        certificate_chain_pem: r.string(5)?,
        issued_at: r.ts(6)?,
        expires_at: r.ts(7)?,
        revoked_at: r.opt_ts(8)?,
    })

} }

from_record! { AppleCommandRecord, |r, op| {
    Ok(Self {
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
    })

} }

from_record! { AppleApnsRequestRecord, |r, op| {
    Ok(Self {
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
        created_by: decode_actor(r.text(15)?, op)?,
        imported_by: r
            .opt_text(16)?
            .map(|value| decode_actor(value, op))
            .transpose()?,
        created_at: r.ts(17)?,
        updated_at: r.ts(18)?,
        completed_at: r.opt_ts(19)?,
    })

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
        email: decode_email(r.text(1)?, op)?,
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

from_record! { PasskeyRecord, |r, op| {
    Ok(Self {
        credential_id: r.string(0)?,
        email: decode_email(r.text(1)?, op)?,
        public_key: r.bytes(2)?,
        sign_count: u64::try_from(r.int(3)?).unwrap_or(0),
        transports: r.opt_string(4)?,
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
    pub async fn connect(url: &str) -> Result<Self, Error> {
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
    ) -> Result<sqlx::Transaction<'static, D::Db>, Error> {
        self.pool.begin_with(D::BEGIN_SQL).await.db(operation)
    }

    async fn migrate(&self) -> Result<(), Error> {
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
    ) -> Result<u64, Error> {
        Ok(crate::query::<D>(sql)
            .bind_all(binds)
            .execute(executor)
            .await
            .db(operation)?
            .rows_affected())
    }

    async fn opt<'e, T: crate::FromSqlRow>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<Option<T>, Error> {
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
    ) -> Result<Vec<T>, Error> {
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
    ) -> Result<T, Error> {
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
    ) -> Result<Option<<D::Db as Database>::Row>, Error> {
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
    ) -> Result<Option<T>, Error> {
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
    ) -> Result<Vec<T>, Error> {
        let rows = crate::query::<D>(sql)
            .bind_all(binds)
            .fetch_all(executor)
            .await
            .db(operation)?;
        rows.iter()
            .map(|row| T::from_record(row, operation))
            .collect()
    }

    async fn record_one<'e, T: FromRecord>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        sql: impl SqlText<'static>,
        binds: impl Bind,
    ) -> Result<T, Error> {
        let row = crate::query::<D>(sql)
            .bind_all(binds)
            .fetch_one(executor)
            .await
            .db(operation)?;
        T::from_record(&row, operation)
    }

    async fn active_version_raw<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        operation: &'static str,
        tenant: &TenantId,
    ) -> Result<Option<i64>, Error> {
        let sql = "SELECT active_version FROM tenants WHERE id = ?";
        let row: Option<(Option<i64>,)> =
            self.opt(executor, operation, sql, tenant.as_str()).await?;
        Ok(row.and_then(|(version,)| version))
    }

    async fn run_deletes<'e>(
        &self,
        tx: &mut sqlx::Transaction<'e, D::Db>,
        operation: &'static str,
        statements: &[&'static str],
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<(), Error> {
        for sql in statements {
            let binds = (tenant.as_str(), device_id);
            self.exec(&mut **tx, operation, *sql, binds).await?;
        }
        Ok(())
    }

    async fn load_device_action<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        operation: &'static str,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        let sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions WHERE tenant_id = ? AND device_id = ? AND id = ?"
        );
        let binds = (tenant.as_str(), device_id, id);
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_device<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        id: &DeviceId,
        operation: &'static str,
    ) -> Result<Option<DeviceRecord>, Error> {
        let sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ? AND id = ?");
        let binds = (tenant.as_str(), id.as_str());
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_certificate<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        id: &CertificateId,
        operation: &'static str,
    ) -> Result<Option<IssuedCertificateRecord>, Error> {
        let sql = format!(
            "SELECT {CERTIFICATE_COLUMNS} FROM issued_certificates WHERE tenant_id = ? AND id = ?"
        );
        let binds = (tenant.as_str(), id.as_str());
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_session_with<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        id: &EnrollmentSessionId,
        lock: &str,
        operation: &'static str,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        let sql = format!("SELECT {SESSION_COLUMNS} FROM enrollment_sessions WHERE id = ?{lock}");
        self.record_opt(executor, operation, sql, id.as_str()).await
    }

    async fn load_session<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        id: &EnrollmentSessionId,
        operation: &'static str,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        self.load_session_with(executor, id, "", operation).await
    }

    async fn lock_session<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        id: &EnrollmentSessionId,
        operation: &'static str,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        self.load_session_with(executor, id, D::lock_clause(), operation)
            .await
    }

    async fn insert_refresh_token<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        id: &str,
        session_id: &str,
        secret_sha256: &[u8; 32],
        created_at: Timestamp,
        expires_at: Timestamp,
        operation: &'static str,
    ) -> Result<(), Error> {
        let sql = "INSERT INTO refresh_tokens (id, session_id, secret_sha256, created_at, expires_at, used_at) VALUES (?, ?, ?, ?, ?, NULL)";
        let binds = (
            id,
            session_id,
            secret_sha256.to_vec(),
            encode_ts(created_at),
            encode_ts(expires_at),
        );
        self.exec(executor, operation, sql, binds).await?;
        Ok(())
    }

    async fn insert_api_token<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        id: &str,
        email: &str,
        session_id: &str,
        secret_sha256: &[u8; 32],
        created_at: Timestamp,
        expires_at: Timestamp,
        operation: &'static str,
    ) -> Result<(), Error> {
        let sql = "INSERT INTO api_tokens (id, email, session_id, secret_sha256, created_at, expires_at, last_used_at) VALUES (?, ?, ?, ?, ?, ?, NULL)";
        let binds = (
            id,
            email,
            session_id,
            secret_sha256.to_vec(),
            encode_ts(created_at),
            encode_ts(expires_at),
        );
        self.exec(executor, operation, sql, binds).await?;
        Ok(())
    }

    async fn insert_device<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        device: &DeviceRecord,
        operation: &'static str,
    ) -> Result<(), Error> {
        let facts = serde_json::to_string(&device.facts).db(operation)?;
        let statuses = serde_json::to_string(&device.statuses).db(operation)?;
        let sql = "INSERT INTO devices (id, tenant_id, mode, state, facts, manifest_token, last_status_token, statuses, last_error, current_certificate_id, pending_certificate_id, csr_public_key_sha256, approved_by, enrolled_at, last_check_in_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
        let binds = (
            device.id.as_str(),
            device.tenant_id.as_str(),
            device.mode.as_str(),
            device.state.as_str(),
            facts.as_str(),
            device.manifest_token.as_ref().map(Sha256::as_hex),
            device.last_status_token.as_ref().map(Sha256::as_hex),
            statuses.as_str(),
            device.last_error.as_deref(),
            device
                .current_certificate_id
                .as_ref()
                .map(CertificateId::as_str),
            device
                .pending_certificate_id
                .as_ref()
                .map(CertificateId::as_str),
            device.csr_public_key_sha256.as_deref(),
            device.approved_by.as_ref().map(Email::as_str),
            encode_ts(device.enrolled_at),
            device.last_check_in_at.map(encode_ts),
            encode_ts(device.created_at),
        );
        self.exec(executor, operation, sql, binds).await?;
        Ok(())
    }

    async fn write_device_mutable<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        device: &DeviceRecord,
        operation: &'static str,
    ) -> Result<(), Error> {
        let facts = serde_json::to_string(&device.facts).db(operation)?;
        let statuses = serde_json::to_string(&device.statuses).db(operation)?;
        let sql = "UPDATE devices SET state = ?, facts = ?, manifest_token = ?, last_status_token = ?, statuses = ?, last_error = ?, current_certificate_id = ?, pending_certificate_id = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (
            device.state.as_str(),
            facts.as_str(),
            device.manifest_token.as_ref().map(Sha256::as_hex),
            device.last_status_token.as_ref().map(Sha256::as_hex),
            statuses.as_str(),
            device.last_error.as_deref(),
            device
                .current_certificate_id
                .as_ref()
                .map(CertificateId::as_str),
            device
                .pending_certificate_id
                .as_ref()
                .map(CertificateId::as_str),
            device.last_check_in_at.map(encode_ts),
            device.tenant_id.as_str(),
            device.id.as_str(),
        );
        self.exec(executor, operation, sql, binds).await?;
        Ok(())
    }

    async fn insert_certificate<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        certificate: &IssuedCertificateRecord,
        operation: &'static str,
    ) -> Result<(), Error> {
        let sql = "INSERT INTO issued_certificates (id, tenant_id, device_id, serial, issuer_id, kind, certificate_chain_pem, csr_public_key_sha256, issued_at, expires_at, activated_at, retired_at, revoked_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
        let binds = (
            certificate.id.as_str(),
            certificate.tenant_id.as_str(),
            certificate.device_id.as_ref().map(DeviceId::as_str),
            certificate.serial.as_str(),
            certificate.issuer_id.as_str(),
            certificate.kind.as_str(),
            certificate.certificate_chain_pem.as_str(),
            certificate.csr_public_key_sha256.as_deref(),
            encode_ts(certificate.issued_at),
            encode_ts(certificate.expires_at),
            certificate.activated_at.map(encode_ts),
            certificate.retired_at.map(encode_ts),
            certificate.revoked_at.map(encode_ts),
        );
        self.exec(executor, operation, sql, binds).await?;
        Ok(())
    }

    async fn insert_wake_row<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        device: &DeviceId,
        reason: WakeReason,
        now: Timestamp,
        operation: &'static str,
    ) -> Result<(), Error> {
        let sql =
            "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at) VALUES (?, ?, ?, ?)";
        let binds = (
            tenant.as_str(),
            device.as_str(),
            wake_reason_str(reason),
            encode_ts(now),
        );
        self.exec(executor, operation, sql, binds).await?;
        Ok(())
    }

    async fn load_apple_device<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        id: &str,
        operation: &'static str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE tenant_id = ? AND id = ?"
        );
        let binds = (tenant.as_str(), id);
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_apple_device_by_udid<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        udid: &str,
        operation: &'static str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE tenant_id = ? AND udid = ?"
        );
        let binds = (tenant.as_str(), udid);
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn load_apple_user_channel<'e>(
        &self,
        executor: impl sqlx::Executor<'e, Database = D::Db>,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
        operation: &'static str,
    ) -> Result<Option<AppleUserChannelRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_USER_CHANNEL_COLUMNS} FROM apple_user_channels WHERE tenant_id = ? AND device_id = ? AND user_id = ?"
        );
        let binds = (tenant.as_str(), device_id, user_id);
        self.record_opt(executor, operation, sql, binds).await
    }

    async fn token_session(
        &self,
        table: TokenTable,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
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
    ) -> Result<Option<OAuthRequestRecord>, Error> {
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
        version_value: i64,
        previous_active: Option<i64>,
        now_text: &str,
        operation: &'static str,
    ) -> Result<(), Error> {
        let sql = "DELETE FROM tenant_accounts WHERE tenant_id = ?";
        self.exec(&mut **tx, operation, sql, tenant.as_str())
            .await?;
        let sql2 = "INSERT INTO tenant_accounts (tenant_id, email) SELECT tenant_id, email FROM deployment_accounts WHERE tenant_id = ? AND version = ?";
        let binds = (tenant.as_str(), version_value);
        self.exec(&mut **tx, operation, sql2, binds).await?;
        if previous_active != Some(version_value) {
            let sql3 = "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at) SELECT ?, id, ?, ? FROM devices WHERE tenant_id = ?";
            let binds2 = (
                tenant.as_str(),
                wake_reason_str(WakeReason::DesiredStateChanged),
                now_text,
                tenant.as_str(),
            );
            self.exec(&mut **tx, operation, sql3, binds2).await?;
        }
        Ok(())
    }

    async fn record_device_unrolled<'e>(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        now: Timestamp,
        operation: &'static str,
    ) -> Result<Option<DeviceRecord>, Error> {
        let mut tx = self.begin(operation).await?;
        let Some(mut device) = self.load_device(&mut *tx, tenant, id, operation).await? else {
            tx.rollback().await.db(operation)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        let sql = "UPDATE devices SET state = ? WHERE tenant_id = ? AND id = ?";
        let binds = (
            DeviceState::Unenrolled.as_str(),
            tenant.as_str(),
            id.as_str(),
        );
        self.exec(&mut *tx, operation, sql, binds).await?;
        let binds2 = (
            now_text.as_str(),
            now_text.as_str(),
            now_text.as_str(),
            tenant.as_str(),
            id.as_str(),
        );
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

    async fn health(&self) -> Result<(), Error> {
        self.one::<i64>(&self.pool, "check MySQL depot", "SELECT 1", ())
            .await?;
        Ok(())
    }

    async fn tenant_create(&self, tenant: NewTenant, owner: &Email) -> Result<TenantCreate, Error> {
        const OP: &str = "create tenant";
        let mut tx = self.begin(OP).await?;
        // Lock the owner's account rows (and the index gap when there are none) so concurrent creates for one email cannot both pass the limit check. A losing racer gets a deadlock error instead.
        let lock_sql = format!(
            "SELECT COUNT(*) FROM tenant_accounts ta JOIN tenants t ON t.id = ta.tenant_id WHERE ta.email = ? AND t.deleted_at IS NULL{}",
            D::lock_clause()
        );
        let active_count: i64 = self.one(&mut *tx, OP, lock_sql, owner.as_str()).await?;
        if active_count >= 5 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantCreate::EmailLimitReached { max: 5 });
        }
        self.exec(&mut *tx, OP, "INSERT INTO tenants (id, name, latest_version, active_version, created_at, deleted_at, purge_started_at) VALUES (?, ?, 0, NULL, ?, NULL, NULL)", (tenant.id.as_str(), tenant.name.as_str(), encode_ts(tenant.created_at))).await?;
        self.exec(
            &mut *tx,
            OP,
            "INSERT INTO tenant_accounts (tenant_id, email) VALUES (?, ?)",
            (tenant.id.as_str(), owner.as_str()),
        )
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

    async fn tenant_list_for(
        &self,
        email: &Email,
        include_deleted: bool,
    ) -> Result<Vec<Tenant>, Error> {
        const OP: &str = "list tenants";
        let sql = if include_deleted {
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at FROM tenants t JOIN tenant_accounts ta ON ta.tenant_id = t.id WHERE ta.email = ? ORDER BY t.created_at, t.id"
        } else {
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at FROM tenants t JOIN tenant_accounts ta ON ta.tenant_id = t.id WHERE ta.email = ? AND t.deleted_at IS NULL ORDER BY t.created_at, t.id"
        };
        let rows: Vec<TenantRow> = self.all(&self.pool, OP, sql, email.as_str()).await?;
        rows.into_iter()
            .map(|row| tenant_from_row(row, OP))
            .collect()
    }

    async fn tenant_get_for(&self, email: &Email, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let sql = "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at FROM tenants t JOIN tenant_accounts ta ON ta.tenant_id = t.id WHERE ta.email = ? AND t.id = ? AND t.deleted_at IS NULL";
        let binds = (email.as_str(), id.as_str());
        let row: Option<TenantRow> = self.opt(&self.pool, OP, sql, binds).await?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    async fn tenant_list_active(&self) -> Result<Vec<Tenant>, Error> {
        const OP: &str = "list active tenants";
        let sql = "SELECT id, name, created_at, active_version, deleted_at FROM tenants WHERE deleted_at IS NULL ORDER BY created_at, id";
        let rows: Vec<TenantRow> = self.all(&self.pool, OP, sql, ()).await?;
        rows.into_iter()
            .map(|row| tenant_from_row(row, OP))
            .collect()
    }

    async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let sql = "SELECT id, name, created_at, active_version, deleted_at FROM tenants WHERE id = ? AND deleted_at IS NULL";
        let row: Option<TenantRow> = self.opt(&self.pool, OP, sql, id.as_str()).await?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    async fn tenant_delete(&self, id: &TenantId, email: &Email) -> Result<TenantDelete, Error> {
        const OP: &str = "delete tenant";
        let now = Timestamp::now();
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE tenants SET deleted_at = ? WHERE id = ? AND deleted_at IS NULL AND EXISTS ( SELECT 1 FROM tenant_accounts WHERE tenant_id = ? AND email = ? )";
        let binds = (encode_ts(now), id.as_str(), id.as_str(), email.as_str());
        let updated = self.exec(&mut *tx, OP, sql, binds).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantDelete::NotFound);
        }
        let sql2 =
            "SELECT id, name, created_at, active_version, deleted_at FROM tenants WHERE id = ?";
        let row: TenantRow = self.one(&mut *tx, OP, sql2, id.as_str()).await?;
        let tenant = tenant_from_row(row, OP)?;
        tx.commit().await.db(OP)?;
        Ok(TenantDelete::Deleted(tenant))
    }

    async fn tenant_restore(&self, id: &TenantId, email: &Email) -> Result<TenantRestore, Error> {
        const OP: &str = "restore tenant";
        let now = Timestamp::now();
        let mut tx = self.begin(OP).await?;
        let sql = "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at, t.purge_started_at FROM tenants t WHERE t.id = ? AND EXISTS ( SELECT 1 FROM tenant_accounts ta WHERE ta.tenant_id = t.id AND ta.email = ? )";
        let binds = (id.as_str(), email.as_str());
        let row: Option<(Text, Text, Text, Option<i64>, Option<Text>, Option<Text>)> =
            self.opt(&mut *tx, OP, sql, binds).await?;
        let Some((row_id, name, created_at, active_version, deleted_at, purge_started_at)) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::NotFound);
        };
        let Some(deleted_at_raw) = deleted_at else {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::NotDeleted);
        };
        if purge_started_at.is_some() || now > decode_ts(&deleted_at_raw, OP)?.add_days(30) {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::Expired);
        }
        let sql2 = "UPDATE tenants SET deleted_at = NULL WHERE id = ? AND deleted_at IS NOT NULL AND purge_started_at IS NULL";
        let updated = self.exec(&mut *tx, OP, sql2, row_id.as_str()).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::Expired);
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

    async fn tenant_claim_purge(&self, now: Timestamp, limit: u32) -> Result<Vec<TenantId>, Error> {
        const OP: &str = "claim tenant purge";
        let due_before = encode_ts(now.add_days(-30));
        let stale_before = encode_ts(now.add_seconds(-3600));
        let now_text = encode_ts(now);
        let mut tx = self.begin(OP).await?;
        let claim_sql = format!(
            "SELECT id FROM tenants WHERE deleted_at IS NOT NULL AND deleted_at <= ? AND (purge_started_at IS NULL OR purge_started_at < ?) ORDER BY deleted_at, id LIMIT ?{}",
            D::lock_clause()
        );
        let binds = (&due_before, &stale_before, i64::from(limit));
        let rows: Vec<(Text,)> = self.all(&mut *tx, OP, claim_sql, binds).await?;
        if !rows.is_empty() {
            let sql = format!(
                "UPDATE tenants SET purge_started_at = ? WHERE id IN ({})",
                placeholders(rows.len())
            );
            let mut query = crate::query::<D>(sql).bind_all(now_text.as_str());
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
        let mut tx = self.begin(OP).await?;
        for sql in PURGE_STATEMENTS {
            self.exec(&mut *tx, OP, *sql, id.as_str()).await?;
        }
        let sql2 = "DELETE FROM tenants WHERE id = ?";
        let removed = self.exec(&mut *tx, OP, sql2, id.as_str()).await?;
        tx.commit().await.db(OP)?;
        Ok(removed > 0)
    }

    async fn login_create(&self, login: NewLogin) -> Result<LoginId, Error> {
        let sql = "INSERT INTO logins (id, email, code_hmac, attempts, created_at, expires_at, used_at) VALUES (?, ?, ?, 0, ?, ?, NULL)";
        self.exec(
            &self.pool,
            "create login",
            sql,
            (
                login.id.as_str(),
                login.email.as_str(),
                login.code_hmac.to_vec(),
                encode_ts(login.created_at),
                encode_ts(login.expires_at),
            ),
        )
        .await?;
        Ok(login.id)
    }

    async fn login_verify(&self, id: &LoginId, code_hmac: &[u8; 32]) -> Result<LoginVerify, Error> {
        const OP: &str = "verify login";
        let now = Timestamp::now();
        let now_text = encode_ts(now);
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE logins SET used_at = ? WHERE id = ? AND used_at IS NULL AND expires_at > ? AND attempts < 5 AND code_hmac = ?";
        let binds = (
            now_text.as_str(),
            id.as_str(),
            now_text.as_str(),
            code_hmac.to_vec(),
        );
        let updated = self.exec(&mut *tx, OP, sql, binds).await?;
        if updated == 1 {
            let sql2 = "SELECT email FROM logins WHERE id = ?";
            let email: Text = self.one(&mut *tx, OP, sql2, id.as_str()).await?;
            tx.commit().await.db(OP)?;
            return Ok(LoginVerify::Verified {
                email: decode_email(&email, OP)?,
            });
        }
        let sql3 = "SELECT attempts, expires_at, used_at FROM logins WHERE id = ?";
        let row: Option<(i64, Text, Option<Text>)> =
            self.opt(&mut *tx, OP, sql3, id.as_str()).await?;
        let Some((attempts, expires_at, used_at)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        };
        if used_at.is_some() || decode_ts(&expires_at, OP)? <= now || attempts >= 5 {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        }
        let sql4 = "UPDATE logins SET attempts = attempts + 1 WHERE id = ? AND used_at IS NULL AND expires_at > ? AND attempts < 5";
        let binds2 = (id.as_str(), now_text.as_str());
        let updated = self.exec(&mut *tx, OP, sql4, binds2).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        }
        let sql5 = "SELECT attempts FROM logins WHERE id = ?";
        let new_attempts: i64 = self.one(&mut *tx, OP, sql5, id.as_str()).await?;
        tx.commit().await.db(OP)?;
        let attempts_left = 5i64.saturating_sub(new_attempts).clamp(0, 255) as u8;
        Ok(LoginVerify::WrongCode { attempts_left })
    }

    async fn session_create(&self, session: NewSession) -> Result<(), Error> {
        const OP: &str = "create session";
        let mut tx = self.begin(OP).await?;
        let sql = "INSERT INTO sessions (id, email, created_at, expires_at, revoked_at, kind, principal, client_id, scopes, idp) VALUES (?, ?, ?, ?, NULL, ?, ?, ?, ?, ?)";
        self.exec(
            &mut *tx,
            OP,
            sql,
            (
                session.session_id.as_str(),
                session.email.as_str(),
                encode_ts(session.created_at),
                encode_ts(session.session_expires_at),
                session.kind.as_str(),
                session.principal.as_str(),
                session.client_id.as_str(),
                session.scopes.as_str(),
                session.idp.as_deref(),
            ),
        )
        .await?;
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
    ) -> Result<SessionRefresh, Error> {
        const OP: &str = "refresh session";
        let now_text = encode_ts(proof.now);
        let mut tx = self.begin(OP).await?;
        let sql = "SELECT rt.session_id, rt.secret_sha256, rt.expires_at, rt.used_at, s.email, s.expires_at, s.revoked_at FROM refresh_tokens rt JOIN sessions s ON s.id = rt.session_id WHERE rt.id = ?";
        let row: Option<(Text, Vec<u8>, Text, Option<Text>, Text, Text, Option<Text>)> = self
            .opt(&mut *tx, OP, sql, proof.refresh_id.as_str())
            .await?;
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
        if !constant_time_eq(&stored_secret, &proof.secret_sha256)
            || decode_ts(&refresh_expires_at, OP)? <= proof.now
            || session_revoked_at.is_some()
            || decode_ts(&session_expires_at, OP)? <= proof.now
        {
            tx.rollback().await.db(OP)?;
            return Ok(SessionRefresh::Invalid);
        }
        if used_at.is_some() {
            self.exec(
                &mut *tx,
                OP,
                "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
                (now_text.as_str(), session_id.as_str()),
            )
            .await?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }
        let sql = "UPDATE refresh_tokens SET used_at = ? WHERE id = ? AND used_at IS NULL AND secret_sha256 = ?";
        let updated = self
            .exec(
                &mut *tx,
                OP,
                sql,
                (
                    now_text.as_str(),
                    proof.refresh_id.as_str(),
                    proof.secret_sha256.to_vec(),
                ),
            )
            .await?;
        if updated == 0 {
            self.exec(
                &mut *tx,
                OP,
                "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
                (now_text.as_str(), session_id.as_str()),
            )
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
            email: decode_email(&email, OP)?,
            session_id: SessionId::parse(&session_id).db(OP)?,
        })
    }

    async fn session_revoke(&self, proof: RefreshProof) -> Result<bool, Error> {
        const OP: &str = "revoke session";
        let mut tx = self.begin(OP).await?;
        let row: Option<(Text, Vec<u8>)> = self
            .opt(
                &mut *tx,
                OP,
                "SELECT session_id, secret_sha256 FROM refresh_tokens WHERE id = ?",
                proof.refresh_id.as_str(),
            )
            .await?;
        let Some((session_id, stored_secret)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        if !constant_time_eq(&stored_secret, &proof.secret_sha256) {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        self.exec(
            &mut *tx,
            OP,
            "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
            (encode_ts(proof.now), session_id.as_str()),
        )
        .await?;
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
        )> = self
            .opt(
                &self.pool,
                OP,
                "SELECT t.email, t.session_id, t.secret_sha256, t.expires_at, s.revoked_at, s.expires_at, COALESCE(s.scopes, '') FROM api_tokens t LEFT JOIN sessions s ON s.id = t.session_id WHERE t.id = ?",
                id.as_str(),
            )
            .await?;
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
        if !constant_time_eq(&stored_secret, secret_sha256)
            || decode_ts(&token_expires_at, OP)? <= now
            || session_revoked_at.is_some()
        {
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
        let sql = "UPDATE api_tokens SET last_used_at = ? WHERE id = ? AND (last_used_at IS NULL OR last_used_at < ?)";
        let binds = (encode_ts(now), id.as_str(), threshold.as_str());
        let _ = self.exec(&self.pool, OP, sql, binds).await;
        Ok(Some(caller))
    }

    async fn token_get(&self, id: &TokenId) -> Result<Option<TokenInfo>, Error> {
        const OP: &str = "get token";
        let sql = "SELECT id, expires_at, last_used_at FROM api_tokens WHERE id = ?";
        let row: Option<(Text, Text, Option<Text>)> =
            self.opt(&self.pool, OP, sql, id.as_str()).await?;
        row.map(|(id, expires_at, last_used_at)| {
            Ok(TokenInfo {
                id: TokenId::parse(&id).db(OP)?,
                expires_at: decode_ts(&expires_at, OP)?,
                last_used_at: opt_ts(last_used_at, OP)?,
            })
        })
        .transpose()
    }

    async fn secret_list(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<Vec<SecretInfo>, Error> {
        const OP: &str = "list secrets";
        let sql = "SELECT name, version, created_at, deleted_at FROM secret_versions WHERE tenant_id = ? ORDER BY name, version";
        let rows: Vec<(Text, i64, Text, Option<Text>)> =
            self.all(&self.pool, OP, sql, tenant.as_str()).await?;
        struct Group {
            name: String,
            live_latest: Option<u32>,
            any_latest: u32,
            created_at: Timestamp,
            updated_at: Timestamp,
            deleted_at: Option<Timestamp>,
        }
        let flush = |out: &mut Vec<SecretInfo>, group: Group| -> Result<(), Error> {
            if include_deleted || group.live_latest.is_some() {
                out.push(SecretInfo {
                    name: decode_secret_name(&group.name, OP)?,
                    latest_version: group.live_latest.unwrap_or(group.any_latest),
                    created_at: group.created_at,
                    updated_at: group.updated_at,
                    deleted_at: group
                        .live_latest
                        .is_none()
                        .then_some(group.deleted_at)
                        .flatten(),
                });
            }
            Ok(())
        };
        let mut out = Vec::new();
        let mut group: Option<Group> = None;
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
            self.row_opt(&mut *tx, OP, lock_sql, tenant.as_str())
                .await?;
        }
        let sql2 = "SELECT MAX(version) FROM secret_versions WHERE tenant_id = ? AND name = ?";
        let binds = (tenant.as_str(), name.as_str());
        let max: Option<i64> = self.one(&mut *tx, OP, sql2, binds).await?;
        let version = max.map_or(1, |value| value.saturating_add(1));
        let version_u32 = u32::try_from(version)
            .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
        let sql = "INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, deleted_at) VALUES (?, ?, ?, ?, ?, NULL)";
        let binds2 = (
            tenant.as_str(),
            name.as_str(),
            version,
            envelope_bytes,
            encode_ts(now),
        );
        self.exec(&mut *tx, OP, sql, binds2).await?;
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
        let sql2 = "UPDATE secret_versions SET deleted_at = ? WHERE tenant_id = ? AND name = ? AND deleted_at IS NULL";
        let binds = (now.as_str(), tenant.as_str(), name.as_str());
        let updated = self.exec(&mut *tx, OP, sql2, binds).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        let sql = "DELETE FROM secret_versions WHERE tenant_id = ? AND name = ? AND deleted_at IS NOT NULL AND NOT EXISTS ( SELECT 1 FROM deployment_secret_refs r WHERE r.tenant_id = secret_versions.tenant_id AND r.name = secret_versions.name AND r.version = secret_versions.version )";
        let binds2 = (tenant.as_str(), name.as_str());
        self.exec(&mut *tx, OP, sql, binds2).await?;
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
        let sql =
            "SELECT envelope FROM secret_versions WHERE tenant_id = ? AND name = ? AND version = ?";
        let binds = (tenant.as_str(), name.as_str(), i64::from(version));
        let envelope: Option<(Vec<u8>,)> = self.opt(&self.pool, OP, sql, binds).await?;
        envelope
            .map(|(bytes,)| serde_json::from_slice(&bytes).db(OP))
            .transpose()
    }

    async fn deployment_create(
        &self,
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> Result<DeploymentCreate, Error> {
        const OP: &str = "create deployment";
        let created_at = Timestamp::now();
        let created_by_json = serde_json::to_string(created_by).db(OP)?;
        let warnings_json = encode_warnings(&deployment.warnings, OP)?;
        let secret_refs: Vec<SecretRef> = deployment
            .secrets
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let file_hashes: Vec<Sha256> = deployment
            .files
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let account_emails: Vec<String> = deployment
            .accounts
            .into_iter()
            .map(|email| email.as_str().to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut tx = self.begin(OP).await?;
        let updated = self
            .exec(
                &mut *tx,
                OP,
                "UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?",
                tenant.as_str(),
            )
            .await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentCreate::TenantNotFound);
        }
        let (latest_version, active_version): (i64, Option<i64>) = self
            .one(
                &mut *tx,
                OP,
                "SELECT latest_version, active_version FROM tenants WHERE id = ?",
                tenant.as_str(),
            )
            .await?;
        let version = parse_version(latest_version, OP)?;
        let base = opt_version(active_version, OP)?;
        self.exec(&mut *tx, OP, "INSERT INTO deployments (tenant_id, version, base_version, status, config_sha256, message, created_at, created_by, approved_at, approved_by, warnings) VALUES (?, ?, ?, 'pending', ?, ?, ?, ?, NULL, NULL, ?)", (tenant.as_str(), latest_version, active_version, deployment.config.as_hex(), deployment.message.as_deref(), encode_ts(created_at), created_by_json.as_str(), warnings_json.as_str())).await?;
        if !account_emails.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_accounts (tenant_id, version, email) VALUES {}",
                row_placeholders(account_emails.len(), 3)
            );
            let mut query = crate::query::<D>(sql);
            for email in &account_emails {
                query = query.bind_all((tenant.as_str(), latest_version, email.as_str()));
            }
            query.execute(&mut *tx).await.db(OP)?;
        }
        if !secret_refs.is_empty() {
            let sql = format!(
                "SELECT name, MAX(version) FROM secret_versions WHERE tenant_id = ? AND deleted_at IS NULL AND name IN ({}) GROUP BY name",
                placeholders(secret_refs.len())
            );
            let latest_versions: HashMap<String, Option<i64>> =
                crate::query_as::<D, (Text, Option<i64>)>(sql)
                    .bind_all(tenant.as_str())
                    .bind_each(secret_refs.iter().map(|reference| reference.name.as_str()))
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
            let mut query = crate::query::<D>(sql);
            for reference in &secret_refs {
                query = query.bind_all((
                    tenant.as_str(),
                    latest_version,
                    reference.name.as_str(),
                    i64::from(reference.version),
                ));
            }
            query.execute(&mut *tx).await.db(OP)?;
        }
        if !file_hashes.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_files (tenant_id, version, sha256) SELECT tenant_id, ?, sha256 FROM files WHERE tenant_id = ? AND sha256 IN ({})",
                placeholders(file_hashes.len())
            );
            let inserted = crate::query::<D>(sql)
                .bind_all((latest_version, tenant.as_str()))
                .bind_each(file_hashes.iter().map(Sha256::as_hex))
                .execute(&mut *tx)
                .await
                .db(OP)?
                .rows_affected();
            if inserted < file_hashes.len() as u64 {
                let copied: Vec<(Text,)> = self
                    .all(
                        &mut *tx,
                        OP,
                        "SELECT sha256 FROM deployment_files WHERE tenant_id = ? AND version = ?",
                        (tenant.as_str(), latest_version),
                    )
                    .await?;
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
            message: deployment.message,
            created_at,
            created_by: created_by.clone(),
            approved_at: None,
            approved_by: None,
            warnings: deployment.warnings,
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
        let active = opt_version(self.active_version_raw(&self.pool, OP, tenant).await?, OP)?;
        const LIST_SQL: &str = "SELECT version, status, base_version, message, created_at, created_by, approved_at, approved_by, warnings FROM deployments WHERE tenant_id = ?";
        let rows: Vec<DeploymentRow> = match page.cursor {
            Some(cursor) => {
                let sql = format!("{LIST_SQL} AND version < ? ORDER BY version DESC LIMIT ?");
                let binds = (tenant.as_str(), i64::from(cursor.get()), fetch_limit);
                self.all(&self.pool, OP, sql, binds).await?
            }
            None => {
                let sql = format!("{LIST_SQL} ORDER BY version DESC LIMIT ?");
                let binds2 = (tenant.as_str(), fetch_limit);
                self.all(&self.pool, OP, sql, binds2).await?
            }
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
        let active = opt_version(self.active_version_raw(&self.pool, OP, tenant).await?, OP)?;
        let version_value = i64::from(version.get());
        let sql = "SELECT version, status, base_version, message, created_at, created_by, approved_at, approved_by, warnings FROM deployments WHERE tenant_id = ? AND version = ?";
        let binds = (tenant.as_str(), version_value);
        let row: Option<DeploymentRow> = self.opt(&self.pool, OP, sql, binds).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let deployment = deployment_from_row(row, active, OP)?;
        let sql2 = "SELECT name, version FROM deployment_secret_refs WHERE tenant_id = ? AND deployment = ? ORDER BY name";
        let binds2 = (tenant.as_str(), version_value);
        let secret_rows: Vec<(Text, i64)> = self.all(&self.pool, OP, sql2, binds2).await?;
        let secrets = secret_rows
            .into_iter()
            .map(|(name, version)| {
                let name = decode_secret_name(&name, OP)?;
                let version = u32::try_from(version)
                    .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
                SecretRef::new(name, version).map_err(|error| data_error(OP, error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let sql3 = "SELECT df.sha256, f.size FROM deployment_files df JOIN files f ON f.tenant_id = df.tenant_id AND f.sha256 = df.sha256 WHERE df.tenant_id = ? AND df.version = ? ORDER BY df.sha256";
        let binds3 = (tenant.as_str(), version_value);
        let file_rows: Vec<(Text, i64)> = self.all(&self.pool, OP, sql3, binds3).await?;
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
        let sql = "SELECT config_sha256 FROM deployments WHERE tenant_id = ? AND version = ?";
        let binds = (tenant.as_str(), i64::from(version.get()));
        let config: Option<Text> = self.opt(&self.pool, OP, sql, binds).await?;
        config.map(|config| decode_sha256(&config, OP)).transpose()
    }

    async fn deployment_secrets(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Vec<(SecretRef, Envelope)>, Error> {
        const OP: &str = "list deployment secrets";
        let sql = "SELECT r.name, r.version, sv.envelope FROM deployment_secret_refs r JOIN secret_versions sv ON sv.tenant_id = r.tenant_id AND sv.name = r.name AND sv.version = r.version WHERE r.tenant_id = ? AND r.deployment = ? ORDER BY r.name";
        let binds = (tenant.as_str(), i64::from(version.get()));
        let rows: Vec<(Text, i64, Vec<u8>)> = self.all(&self.pool, OP, sql, binds).await?;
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
        let sql2 = "SELECT status, base_version, message, created_at, created_by, warnings FROM deployments WHERE tenant_id = ? AND version = ?";
        let binds = (tenant.as_str(), version_value);
        let row: Option<(Text, Option<i64>, Option<Text>, Text, Text, Option<Text>)> =
            self.opt(&mut *tx, OP, sql2, binds).await?;
        let Some((status, base_version, message, created_at, created_by, warnings_raw)) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotFound);
        };
        if status.as_str() != "pending" {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotPending);
        }
        let previous_active = self.active_version_raw(&mut *tx, OP, tenant).await?;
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
        let sql3 = "UPDATE deployments SET status = 'approved', approved_at = ?, approved_by = ?, warnings = ? WHERE tenant_id = ? AND version = ? AND status = 'pending'";
        let binds2 = (
            now_text.as_str(),
            approved_by_json.as_str(),
            warnings_json.as_str(),
            tenant.as_str(),
            version_value,
        );
        let updated = self.exec(&mut *tx, OP, sql3, binds2).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotPending);
        }
        let tenant_update = if force {
            let sql = "UPDATE tenants SET active_version = ? WHERE id = ?";
            let binds3 = (version_value, tenant.as_str());
            self.exec(&mut *tx, OP, sql, binds3).await?
        } else {
            let promote_sql = format!(
                "UPDATE tenants SET active_version = ? WHERE id = ? AND active_version {} ?",
                D::null_safe_eq()
            );
            crate::query::<D>(promote_sql)
                .bind_all((version_value, tenant.as_str(), base_version))
                .execute(&mut *tx)
                .await
                .db(OP)?
                .rows_affected()
        };
        if tenant_update == 0 {
            tx.rollback().await.db(OP)?;
            let sql4 = "SELECT base_version FROM deployments WHERE tenant_id = ? AND version = ?";
            let binds4 = (tenant.as_str(), version_value);
            let base: Option<i64> = self
                .opt(&self.pool, OP, sql4, binds4)
                .await?
                .and_then(|(value,)| value);
            let active = self.active_version_raw(&self.pool, OP, tenant).await?;
            return Ok(DeploymentApprove::Warnings(vec![stale_base_warning(
                opt_version(base, OP)?,
                opt_version(active, OP)?,
            )]));
        }
        self.activate_deployment_accounts(
            &mut tx,
            tenant,
            version_value,
            previous_active,
            &now_text,
            OP,
        )
        .await?;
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
        )> = self
            .opt(
                &mut *tx,
                OP,
                "SELECT status, base_version, message, created_at, created_by, approved_at, approved_by, warnings FROM deployments WHERE tenant_id = ? AND version = ?",
                (tenant.as_str(), version_value),
            )
            .await?;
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
        let previous_active = self.active_version_raw(&mut *tx, OP, tenant).await?;
        let sql = "UPDATE tenants SET active_version = ? WHERE id = ?";
        let binds = (version_value, tenant.as_str());
        self.exec(&mut *tx, OP, sql, binds).await?;
        self.activate_deployment_accounts(
            &mut tx,
            tenant,
            version_value,
            previous_active,
            &now_text,
            OP,
        )
        .await?;
        tx.commit().await.db(OP)?;
        Ok(DeploymentPromote::Promoted(Deployment {
            version,
            status: DeploymentStatus::Approved,
            active: true,
            base: opt_version(base_version, OP)?,
            message: message.map(Text::into_string),
            created_at: decode_ts(&created_at, OP)?,
            created_by: decode_actor(&created_by, OP)?,
            approved_at: opt_ts(approved_at, OP)?,
            approved_by: approved_by
                .map(|value| decode_actor(&value, OP))
                .transpose()?,
            warnings: decode_warnings(warnings_raw, OP)?,
        }))
    }
    async fn missing_files(
        &self,
        tenant: &TenantId,
        hashes: &[Sha256],
    ) -> Result<Vec<Sha256>, Error> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT sha256 FROM files WHERE tenant_id = ? AND sha256 IN ({})",
            placeholders(hashes.len())
        );
        let present: Vec<Text> = crate::query_as::<D, Text>(sql)
            .bind_all(tenant.as_str())
            .bind_each(hashes.iter().map(Sha256::as_hex))
            .fetch_all(&self.pool)
            .await
            .db("find missing files")?;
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
            "INSERT INTO files (tenant_id, sha256, size, created_at) VALUES (?, ?, ?, ?) {}",
            D::upsert_ignore("tenant_id, sha256", "sha256")
        );
        let binds = (
            tenant.as_str(),
            file.sha256.as_hex(),
            size,
            encode_ts(Timestamp::now()),
        );
        self.exec(&self.pool, OP, sql, binds).await?;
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
        let sql = "SELECT policy_id, revision FROM android_policies WHERE tenant_id = ? AND source_key = ?";
        let binds = (tenant.as_str(), source_key);
        let row: Option<(Text, Text)> = self.opt(&self.pool, OP, sql, binds).await?;
        row.map(|(policy_id, revision)| {
            Ok((decode_policy_id(&policy_id, OP)?, revision.into_string()))
        })
        .transpose()
    }

    async fn policy_mapping_put(
        &self,
        tenant: &TenantId,
        source_key: &str,
        policy_id: &PolicyId,
        revision: &str,
    ) -> Result<(), Error> {
        let sql = format!(
            "INSERT INTO android_policies (tenant_id, source_key, policy_id, revision) VALUES (?, ?, ?, ?) {}",
            D::upsert_update("tenant_id, source_key", &["policy_id", "revision"])
        );
        let binds = (tenant.as_str(), source_key, policy_id.as_str(), revision);
        self.exec(&self.pool, "put Android policy mapping", sql, binds)
            .await?;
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
            "INSERT INTO android_declarations (tenant_id, declaration_id, token, content, created_at) VALUES (?, ?, ?, ?, ?) {}",
            D::upsert_ignore("tenant_id, declaration_id, token", "declaration_id")
        );
        let binds = (
            tenant.as_str(),
            declaration.id().as_str(),
            declaration.token().as_hex(),
            content.as_str(),
            encode_ts(Timestamp::now()),
        );
        self.exec(&self.pool, OP, sql, binds).await?;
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
            "SELECT declaration_id, token, content FROM android_declarations WHERE tenant_id = ? AND (declaration_id, token) IN ({})",
            row_placeholders(refs.len(), 2)
        );
        let mut query = crate::query_as::<D, (Text, Text, Text)>(sql).bind_all(tenant.as_str());
        for reference in refs {
            query = query.bind_all((reference.id.as_str(), reference.token.as_hex()));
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
            "INSERT INTO android_manifests (tenant_id, token, manifest, created_at) VALUES (?, ?, ?, ?) {}",
            D::upsert_ignore("tenant_id, token", "token")
        );
        let binds = (
            tenant.as_str(),
            manifest.token.as_hex(),
            content.as_str(),
            encode_ts(Timestamp::now()),
        );
        self.exec(&self.pool, OP, sql, binds).await?;
        Ok(())
    }

    async fn manifest_get(
        &self,
        tenant: &TenantId,
        token: &Sha256,
    ) -> Result<Option<Manifest>, Error> {
        const OP: &str = "get Android manifest";
        let sql = "SELECT manifest FROM android_manifests WHERE tenant_id = ? AND token = ?";
        let binds = (tenant.as_str(), token.as_hex());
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
    ) -> Result<(), Error> {
        let sql = format!(
            "INSERT INTO deployment_android (tenant_id, version, manifest_token) VALUES (?, ?, ?) {}",
            D::upsert_update("tenant_id, version", &["manifest_token"])
        );
        let binds = (
            tenant.as_str(),
            i64::from(version.get()),
            manifest_token.as_hex(),
        );
        self.exec(&self.pool, "set deployment Android manifest", sql, binds)
            .await?;
        Ok(())
    }

    async fn deployment_manifest_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        const OP: &str = "get deployment Android manifest";
        let sql =
            "SELECT manifest_token FROM deployment_android WHERE tenant_id = ? AND version = ?";
        let binds = (tenant.as_str(), i64::from(version.get()));
        let token: Option<Text> = self.opt(&self.pool, OP, sql, binds).await?;
        token.map(|value| decode_sha256(&value, OP)).transpose()
    }

    async fn tenant_domain_set(
        &self,
        tenant: &TenantId,
        domain: Option<&str>,
    ) -> Result<(), Error> {
        const OP: &str = "set tenant domain";
        let mut tx = self.begin(OP).await?;
        let sql = "DELETE FROM tenant_domains WHERE tenant_id = ?";
        self.exec(&mut *tx, OP, sql, tenant.as_str()).await?;
        if let Some(domain) = domain {
            let sql2 = "INSERT INTO tenant_domains (tenant_id, domain) VALUES (?, ?)";
            let binds = (tenant.as_str(), domain);
            self.exec(&mut *tx, OP, sql2, binds).await?;
        }
        tx.commit().await.db(OP)?;
        Ok(())
    }

    async fn tenant_find_by_domain(&self, domain: &str) -> Result<Option<Tenant>, Error> {
        const OP: &str = "find tenant by domain";
        let sql = "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at FROM tenants t JOIN tenant_domains td ON td.tenant_id = t.id WHERE td.domain = ? AND t.deleted_at IS NULL";
        let row: Option<TenantRow> = self.opt(&self.pool, OP, sql, domain).await?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    async fn enrollment_token_create(&self, token: NewEnrollmentToken) -> Result<(), Error> {
        let sql = "INSERT INTO enrollment_tokens (token_sha256, tenant_id, mode, expires_at, consumed_at, created_at) VALUES (?, ?, ?, ?, NULL, ?)";
        self.exec(
            &self.pool,
            "create enrollment token",
            sql,
            (
                token.token_sha256.to_vec(),
                token.tenant_id.as_str(),
                token.mode.map(ManagementMode::as_str),
                encode_ts(token.expires_at),
                encode_ts(token.created_at),
            ),
        )
        .await?;
        Ok(())
    }

    async fn enrollment_token_get(
        &self,
        token_sha256: &[u8; 32],
    ) -> Result<Option<EnrollmentTokenRecord>, Error> {
        let op = "get enrollment token";
        let sql = "SELECT token_sha256, tenant_id, mode, expires_at, consumed_at, created_at FROM enrollment_tokens WHERE token_sha256 = ?";
        let row: Option<EnrollmentTokenRow> =
            self.opt(&self.pool, op, sql, token_sha256.to_vec()).await?;
        row.map(
            |(token_sha256, tenant_id, mode, expires_at, consumed_at, created_at)| {
                Ok(EnrollmentTokenRecord {
                    token_sha256,
                    tenant_id: TenantId::parse(&tenant_id).db(op)?,
                    mode: decode_optional_mode(mode, op)?,
                    expires_at: decode_ts(&expires_at, op)?,
                    consumed_at: opt_ts(consumed_at, op)?,
                    created_at: decode_ts(&created_at, op)?,
                })
            },
        )
        .transpose()
    }

    async fn enrollment_session_create(&self, session: NewEnrollmentSession) -> Result<(), Error> {
        let sql = "INSERT INTO enrollment_sessions (id, tenant_id, mode, csr_public_key_sha256, pkce_challenge, state, token_sha256, email, code_sha256, approver, expires_at, approved_at, consumed_at, device_id, certificate_id, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, ?, NULL, NULL, NULL, NULL, ?)";
        self.exec(
            &self.pool,
            "create enrollment session",
            sql,
            (
                session.id.as_str(),
                session.tenant_id.as_str(),
                session.mode.as_str(),
                session.csr_public_key_sha256.as_str(),
                session.pkce_challenge.as_str(),
                session.state.as_str(),
                session.token_sha256.map(|value| value.to_vec()),
                session.email.as_ref().map(Email::as_str),
                encode_ts(session.expires_at),
                encode_ts(session.created_at),
            ),
        )
        .await?;
        Ok(())
    }

    async fn enrollment_session_get(
        &self,
        id: &EnrollmentSessionId,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        self.load_session(&self.pool, id, "get enrollment session")
            .await
    }

    async fn enrollment_session_find_by_token_key(
        &self,
        token_sha256: &[u8; 32],
        csr_key: &str,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        let sql = format!(
            "SELECT {SESSION_COLUMNS} FROM enrollment_sessions WHERE token_sha256 = ? AND csr_public_key_sha256 = ? ORDER BY created_at DESC, id DESC LIMIT 1"
        );
        let binds = (token_sha256.to_vec(), csr_key);
        self.record_opt(
            &self.pool,
            "find enrollment session by token key",
            sql,
            binds,
        )
        .await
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
        let sql = "UPDATE enrollment_sessions SET code_sha256 = ?, approver = ?, approved_at = ? WHERE id = ? AND consumed_at IS NULL AND approved_at IS NULL AND expires_at > ?";
        let binds = (
            code_sha256.to_vec(),
            approver.as_str(),
            now_text.as_str(),
            id.as_str(),
            now_text.as_str(),
        );
        let updated = self.exec(&mut *tx, OP, sql, binds).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        }
        let session = self.load_session(&mut *tx, id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(session)
    }

    async fn enrollment_complete(
        &self,
        completion: EnrollmentCompletion,
    ) -> Result<EnrollmentCompleteOutcome, Error> {
        const OP: &str = "complete enrollment";
        let mut tx = self.begin(OP).await?;
        let Some(session) = self
            .lock_session(&mut *tx, &completion.session_id, OP)
            .await?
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
                let device = self
                    .load_device(&mut *tx, &session.tenant_id, &device_id, OP)
                    .await?;
                let certificate = self
                    .load_certificate(&mut *tx, &session.tenant_id, &certificate_id, OP)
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
        self.insert_device(&mut *tx, &device, OP).await?;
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
        self.insert_certificate(&mut *tx, &certificate, OP).await?;
        let now_text = encode_ts(completion.now);
        let sql = "UPDATE enrollment_sessions SET consumed_at = ?, device_id = ?, certificate_id = ? WHERE id = ?";
        let binds = (
            now_text.as_str(),
            completion.device_id.as_str(),
            completion.certificate.id.as_str(),
            completion.session_id.as_str(),
        );
        self.exec(&mut *tx, OP, sql, binds).await?;
        if let Some(token_sha256) = completion.token_sha256 {
            let sql2 = "UPDATE enrollment_tokens SET consumed_at = ? WHERE token_sha256 = ? AND consumed_at IS NULL";
            let binds2 = (now_text.as_str(), token_sha256.to_vec());
            self.exec(&mut *tx, OP, sql2, binds2).await?;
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
        self.load_device(&self.pool, tenant, id, "get Android device")
            .await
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
        let mut query = crate::query::<D>(sql).bind_all(tenant.as_str());
        if let Some(mode) = filter.mode {
            query = query.bind(mode.as_str());
        }
        if let Some(state) = filter.state {
            query = query.bind(state.as_str());
        }
        if let Some(search) = &filter.search {
            query = query.bind_all((search.as_str(), search.as_str()));
        }
        if let Some(cursor) = &filter.cursor {
            query = query.bind(cursor.as_str());
        }
        let rows = query.bind(limit + 1).fetch_all(&self.pool).await.db(OP)?;
        let mut items = Vec::new();
        let mut has_more = false;
        for (index, row) in rows.iter().enumerate() {
            if index == limit as usize {
                has_more = true;
                break;
            }
            items.push(DeviceRecord::from_record(row, OP)?);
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
        let Some(mut device) = self
            .load_device(&mut *tx, &update.tenant_id, &update.device_id, OP)
            .await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(update.now);
        type ActionStateRow = (Text, Text, Option<Text>, Option<Text>, Option<Text>);
        let action_states: HashMap<String, ActionStateRow> = if update.command_acks.is_empty() {
            HashMap::new()
        } else {
            let sql = format!(
                "SELECT id, action_type, completed_at, cancelled_at, failed_at FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = 'android' AND id IN ({})",
                placeholders(update.command_acks.len())
            );
            let mut query = crate::query_as::<D, ActionStateRow>(sql)
                .bind_all((update.tenant_id.as_str(), update.device_id.as_str()));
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
            let Some((_, action_type, completed, cancelled, failed)) =
                action_states.get(ack.id.as_str())
            else {
                continue;
            };
            if completed.is_some() || cancelled.is_some() || failed.is_some() {
                continue;
            }
            let is_unenroll = matches!(action_type.as_str(), "unenroll" | "wipe");
            match ack.outcome {
                CommandOutcome::Received => {
                    let sql2 = "UPDATE device_actions SET acknowledged_at = COALESCE(acknowledged_at, ?) WHERE id = ? AND tenant_id = ? AND device_id = ?";
                    let binds = (
                        now_text.as_str(),
                        ack.id.as_str(),
                        update.tenant_id.as_str(),
                        update.device_id.as_str(),
                    );
                    self.exec(&mut *tx, OP, sql2, binds).await?;
                    if is_unenroll && device.state == DeviceState::Enrolled {
                        device.state = DeviceState::Unenrolling;
                    }
                }
                CommandOutcome::Completed => {
                    let sql3 = "UPDATE device_actions SET acknowledged_at = COALESCE(acknowledged_at, ?), completed_at = COALESCE(completed_at, ?) WHERE id = ? AND tenant_id = ? AND device_id = ?";
                    let binds2 = (
                        now_text.as_str(),
                        now_text.as_str(),
                        ack.id.as_str(),
                        update.tenant_id.as_str(),
                        update.device_id.as_str(),
                    );
                    self.exec(&mut *tx, OP, sql3, binds2).await?;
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
                    let sql4 = "UPDATE device_actions SET failed_at = COALESCE(failed_at, ?), error = COALESCE(?, error) WHERE id = ? AND tenant_id = ? AND device_id = ?";
                    let binds3 = (
                        now_text.as_str(),
                        error,
                        ack.id.as_str(),
                        update.tenant_id.as_str(),
                        update.device_id.as_str(),
                    );
                    self.exec(&mut *tx, OP, sql4, binds3).await?;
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
        let binds4 = (update.tenant_id.as_str(), update.device_id.as_str());
        let command_rows: Vec<(Text, Text)> =
            self.all(&mut *tx, OP, PENDING_COMMANDS, binds4).await?;
        const DELIVER_COMMANDS: &str = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?) WHERE tenant_id = ? AND device_id = ? AND platform = 'android' AND action_type IN ('sync', 'unenroll', 'wipe', 'restart', 'lock') AND cancelled_at IS NULL AND completed_at IS NULL AND failed_at IS NULL AND acknowledged_at IS NULL";
        let binds5 = (
            now_text.as_str(),
            update.tenant_id.as_str(),
            update.device_id.as_str(),
        );
        self.exec(&mut *tx, OP, DELIVER_COMMANDS, binds5).await?;
        let mut commands = Vec::with_capacity(command_rows.len());
        for (action_id, action_type) in command_rows {
            let id = CommandId::new(action_id.into_string());
            let Some(command) = (match action_type.as_str() {
                "sync" => Some(Command::Sync { id }),
                "unenroll" => Some(Command::Unenroll { id }),
                "wipe" => Some(Command::Wipe { id }),
                "restart" => Some(Command::Restart { id }),
                "lock" => Some(Command::Lock { id }),
                _ => None,
            }) else {
                continue;
            };
            commands.push(command);
        }
        let stored_status_token = device.last_status_token.clone();
        self.write_device_mutable(&mut *tx, &device, OP).await?;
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
        let mut tx = self.begin(OP).await?;
        // Lock the device row so two requests cannot both find no pending action of this type and queue duplicates.
        let lock = D::lock_clause();
        let exists_sql = match action.platform {
            DevicePlatform::Android => {
                format!("SELECT 1 FROM devices WHERE tenant_id = ? AND id = ?{lock}")
            }
            DevicePlatform::Apple => {
                format!("SELECT 1 FROM apple_devices WHERE tenant_id = ? AND id = ?{lock}")
            }
        };
        let exists: Option<(i64,)> = self
            .opt(
                &mut *tx,
                OP,
                exists_sql,
                (action.tenant_id.as_str(), action.device_id.as_str()),
            )
            .await?;
        if exists.is_none() {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCreateOutcome::DeviceNotFound);
        }
        let pending_sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions WHERE tenant_id = ? AND device_id = ? AND action_type = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL ORDER BY requested_at, id LIMIT 1"
        );
        let pending_binds = (
            action.tenant_id.as_str(),
            action.device_id.as_str(),
            action.action_type.as_str(),
        );
        if let Some(record) = self
            .record_opt::<DeviceActionRecord>(&mut *tx, OP, pending_sql, pending_binds)
            .await?
        {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCreateOutcome::AlreadyPending(record));
        }
        let requested_by = serde_json::to_string(&action.requested_by).db(OP)?;
        let sql = "INSERT INTO device_actions (id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret, requested_at, requested_by, delivered_at, acknowledged_at, completed_at, cancelled_at, failed_at, error) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, NULL, NULL, NULL)";
        self.exec(
            &mut *tx,
            OP,
            sql,
            (
                action.id.as_str(),
                action.tenant_id.as_str(),
                action.device_id.as_str(),
                action.platform.as_str(),
                action.action_type.as_str(),
                action.parameters.as_str(),
                action.encrypted_secret.as_deref(),
                encode_ts(action.requested_at),
                requested_by.as_str(),
            ),
        )
        .await?;
        if action.platform == DevicePlatform::Android {
            self.insert_wake_row(
                &mut *tx,
                &action.tenant_id,
                &DeviceId::new(action.device_id.clone()),
                WakeReason::CommandQueued,
                action.requested_at,
                OP,
            )
            .await?;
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
    ) -> Result<Option<DeviceActionRecord>, Error> {
        self.load_device_action(&self.pool, tenant, device_id, id, "get device action")
            .await
    }

    async fn device_action_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        let sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions WHERE tenant_id = ? AND device_id = ? ORDER BY requested_at ASC, id ASC"
        );
        let binds = (tenant.as_str(), device_id);
        self.records(&self.pool, "list device actions", sql, binds)
            .await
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
        let Some(record) = self
            .load_device_action(&mut *tx, tenant, device_id, id, OP)
            .await?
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
        let sql = "UPDATE device_actions SET cancelled_at = ? WHERE tenant_id = ? AND device_id = ? AND id = ? AND delivered_at IS NULL AND acknowledged_at IS NULL AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
        let binds = (now_text.as_str(), tenant.as_str(), device_id, id);
        let updated = self.exec(&mut *tx, OP, sql, binds).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCancelOutcome::InvalidState(record));
        }
        if record.platform == DevicePlatform::Apple {
            let sql2 = "UPDATE apple_commands SET state = 'cancelled' WHERE tenant_id = ? AND id = ? AND state = 'queued'";
            let binds2 = (tenant.as_str(), id);
            self.exec(&mut *tx, OP, sql2, binds2).await?;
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
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = ? AND action_type = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL ORDER BY requested_at ASC, id ASC{}",
            D::lock_clause()
        );
        let binds = (tenant.as_str(), device_id, platform.as_str(), action_type);
        let mut records: Vec<DeviceActionRecord> = self.records(&mut *tx, OP, sql, binds).await?;
        let now_text = encode_ts(now);
        let sql2 = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?), acknowledged_at = COALESCE(acknowledged_at, ?), completed_at = COALESCE(completed_at, ?) WHERE tenant_id = ? AND device_id = ? AND platform = ? AND action_type = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
        let binds2 = (
            now_text.as_str(),
            now_text.as_str(),
            now_text.as_str(),
            tenant.as_str(),
            device_id,
            platform.as_str(),
            action_type,
        );
        self.exec(&mut *tx, OP, sql2, binds2).await?;
        for record in &mut records {
            record.delivered_at.get_or_insert(now);
            record.acknowledged_at.get_or_insert(now);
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
        let sql = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?) WHERE tenant_id = ? AND device_id = ? AND id = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
        let binds = (encode_ts(now), tenant.as_str(), device_id, id);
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
    ) -> Result<Option<DeviceActionRecord>, Error> {
        const OP: &str = "fail device action";
        let sql = "UPDATE device_actions SET failed_at = ?, error = ? WHERE tenant_id = ? AND device_id = ? AND id = ? AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
        let binds = (encode_ts(now), error, tenant.as_str(), device_id, id);
        self.exec(&self.pool, OP, sql, binds).await?;
        self.load_device_action(&self.pool, tenant, device_id, id, OP)
            .await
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
                let sql = "SELECT state FROM devices WHERE tenant_id = ? AND id = ?";
                let binds = (tenant.as_str(), device_id);
                let row: Option<(Text,)> = self.opt(&mut *tx, OP, sql, binds).await?;
                let Some((state,)) = row else {
                    tx.rollback().await.db(OP)?;
                    return Ok(DeviceDeleteOutcome::NotFound);
                };
                if !matches!(
                    decode_device_state(state.as_str(), OP)?,
                    DeviceState::Unenrolled
                        | DeviceState::UnenrollUnconfirmed
                        | DeviceState::Revoked
                ) {
                    tx.rollback().await.db(OP)?;
                    return Ok(DeviceDeleteOutcome::StillManaged);
                }
                self.run_deletes(&mut tx, OP, &[
                    "DELETE FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = 'android'",
                    "DELETE FROM issued_certificates WHERE tenant_id = ? AND device_id = ?",
                    "DELETE FROM wake_rows WHERE tenant_id = ? AND device_id = ?",
                    "DELETE FROM devices WHERE tenant_id = ? AND id = ?",
                ], tenant, device_id).await?;
            }
            DevicePlatform::Apple => {
                let sql2 = "SELECT state FROM apple_devices WHERE tenant_id = ? AND id = ?";
                let binds2 = (tenant.as_str(), device_id);
                let row: Option<(Text,)> = self.opt(&mut *tx, OP, sql2, binds2).await?;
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
                self.run_deletes(&mut tx, OP, &[
                    "DELETE FROM device_actions WHERE tenant_id = ? AND device_id = ? AND platform = 'apple'",
                    "DELETE FROM apple_user_channels WHERE tenant_id = ? AND device_id = ?",
                    "DELETE FROM apple_commands WHERE tenant_id = ? AND device_id = ?",
                    "DELETE FROM apple_issued_certificates WHERE tenant_id = ? AND device_id = ?",
                    "DELETE FROM apple_devices WHERE tenant_id = ? AND id = ?",
                ], tenant, device_id).await?;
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
    ) -> Result<Option<DeviceRecord>, Error> {
        let _ = reason;
        self.record_device_unrolled(tenant, id, now, "record device unenrolled report")
            .await
    }

    async fn certificate_lookup(
        &self,
        issuer_id: &str,
        serial: &str,
    ) -> Result<CertificateLookup, Error> {
        let sql = format!(
            "SELECT {CERTIFICATE_COLUMNS} FROM issued_certificates WHERE issuer_id = ? AND serial = ?"
        );
        let binds = (issuer_id, serial);
        Ok(
            match self
                .record_opt::<IssuedCertificateRecord>(&self.pool, "lookup certificate", sql, binds)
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
    ) -> Result<Option<IssuedCertificateRecord>, Error> {
        self.load_certificate(&self.pool, tenant, id, "get certificate")
            .await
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
        let Some(mut device) = self.load_device(&mut *tx, tenant, device, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificatePending::NotFound);
        };
        if device.state != DeviceState::Enrolled {
            tx.rollback().await.db(OP)?;
            return Ok(CertificatePending::InvalidState);
        }
        let now_text = encode_ts(now);
        let sql = "UPDATE issued_certificates SET retired_at = ? WHERE tenant_id = ? AND device_id = ? AND kind = 'pending_device' AND retired_at IS NULL AND revoked_at IS NULL";
        let binds = (now_text.as_str(), tenant.as_str(), device.id.as_str());
        self.exec(&mut *tx, OP, sql, binds).await?;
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
        self.insert_certificate(&mut *tx, &record, OP).await?;
        let sql2 = "UPDATE devices SET pending_certificate_id = ? WHERE tenant_id = ? AND id = ?";
        let binds2 = (record.id.as_str(), tenant.as_str(), device.id.as_str());
        self.exec(&mut *tx, OP, sql2, binds2).await?;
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
        let Some(certificate) = self
            .load_certificate(&mut *tx, tenant, certificate_id, OP)
            .await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificateActivate::NotFound);
        };
        let Some(device) = self.load_device(&mut *tx, tenant, device, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificateActivate::NotFound);
        };
        let valid = certificate.retired_at.is_none() && certificate.revoked_at.is_none();
        if device.pending_certificate_id.as_ref() == Some(certificate_id)
            && certificate.kind == CertificateKind::PendingDevice
            && valid
        {
            let now_text = encode_ts(now);
            if let Some(old_id) = &device.current_certificate_id {
                let sql = "UPDATE issued_certificates SET retired_at = ? WHERE tenant_id = ? AND id = ? AND retired_at IS NULL";
                let binds = (now_text.as_str(), tenant.as_str(), old_id.as_str());
                self.exec(&mut *tx, OP, sql, binds).await?;
            }
            let sql2 = "UPDATE issued_certificates SET kind = 'device', activated_at = ? WHERE tenant_id = ? AND id = ?";
            let binds2 = (now_text.as_str(), tenant.as_str(), certificate_id.as_str());
            self.exec(&mut *tx, OP, sql2, binds2).await?;
            let sql3 = "UPDATE devices SET current_certificate_id = ?, pending_certificate_id = NULL WHERE tenant_id = ? AND id = ?";
            let binds3 = (certificate_id.as_str(), tenant.as_str(), device.id.as_str());
            self.exec(&mut *tx, OP, sql3, binds3).await?;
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
    ) -> Result<Vec<WakeRow>, Error> {
        const OP: &str = "list wake rows";
        let limit = i64::from(limit.clamp(1, 200));
        let sql = "SELECT id, tenant_id, device_id, reason, created_at FROM wake_rows WHERE device_id = ? AND id > ? ORDER BY id ASC LIMIT ?";
        let binds = (device.as_str(), after_id, limit);
        let rows: Vec<(i64, Text, Text, Text, Text)> = self.all(&self.pool, OP, sql, binds).await?;
        rows.into_iter()
            .map(|(id, tenant_id, device_id, reason, created_at)| {
                Ok(WakeRow {
                    id,
                    tenant_id: TenantId::parse(&tenant_id).db(OP)?,
                    device_id: DeviceId::new(device_id.into_string()),
                    reason: decode_wake_reason(&reason, OP)?,
                    created_at: decode_ts(&created_at, OP)?,
                })
            })
            .collect()
    }

    async fn wake_latest_id(&self) -> Result<i64, Error> {
        let sql = "SELECT MAX(id) FROM wake_rows";
        let latest: Option<i64> = self
            .one(&self.pool, "get latest wake row id", sql, ())
            .await?;
        Ok(latest.unwrap_or(0))
    }

    async fn pki_state_get(&self, key: &str) -> Result<Option<PkiStateRecord>, Error> {
        const OP: &str = "get PKI state";
        let key_col = D::pki_key();
        let sql = format!("SELECT {key_col}, value, updated_at FROM pki_state WHERE {key_col} = ?");
        let row: Option<(Text, Text, Text)> = self.opt(&self.pool, OP, sql, key).await?;
        row.map(|(key, value, updated_at)| {
            Ok(PkiStateRecord {
                key: key.into_string(),
                value: value.into_string(),
                updated_at: decode_ts(&updated_at, OP)?,
            })
        })
        .transpose()
    }

    async fn pki_state_put(&self, key: &str, value: &str, now: Timestamp) -> Result<(), Error> {
        let key_col = D::pki_key();
        let sql = format!(
            "INSERT INTO pki_state ({key_col}, value, updated_at) VALUES (?, ?, ?) {}",
            D::upsert_update(key_col, &["value", "updated_at"])
        );
        let binds = (key, value, encode_ts(now));
        self.exec(&self.pool, "put PKI state", sql, binds).await?;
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
        let binds = (name, holder, expires_text.as_str());
        let inserted = self.exec(&mut *tx, OP, sql, binds).await?;
        let acquired = if inserted > 0 {
            true
        } else {
            let sql2 = "UPDATE depot_leases SET holder = ?, expires_at = ? WHERE name = ? AND (holder = ? OR expires_at <= ?)";
            let binds2 = (
                holder,
                expires_text.as_str(),
                name,
                holder,
                now_text.as_str(),
            );
            let updated = self.exec(&mut *tx, OP, sql2, binds2).await?;
            if updated > 0 {
                true
            } else {
                let sql3 = "SELECT holder FROM depot_leases WHERE name = ?";
                let existing: Option<(Text,)> = self.opt(&mut *tx, OP, sql3, name).await?;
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
        let sql = "DELETE FROM depot_leases WHERE name = ? AND holder = ?";
        let binds = (name, holder);
        let removed = self
            .exec(&self.pool, "release depot lease", sql, binds)
            .await?;
        Ok(removed > 0)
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
        let sql =
            "DELETE FROM enrollment_sessions WHERE consumed_at IS NOT NULL OR expires_at <= ?";
        let enrollment_sessions = self.exec(&mut *tx, OP, sql, now_text.as_str()).await?;
        let sql2 = "DELETE FROM enrollment_tokens WHERE consumed_at IS NOT NULL OR expires_at <= ?";
        let enrollment_tokens = self.exec(&mut *tx, OP, sql2, now_text.as_str()).await?;
        let sql3 = "UPDATE devices SET pending_certificate_id = NULL WHERE pending_certificate_id IN (SELECT id FROM issued_certificates WHERE kind = 'pending_device' AND retired_at IS NULL AND revoked_at IS NULL AND issued_at < ?)";
        self.exec(&mut *tx, OP, sql3, cert_cutoff.as_str()).await?;
        let sql4 = "UPDATE issued_certificates SET retired_at = ? WHERE kind = 'pending_device' AND retired_at IS NULL AND revoked_at IS NULL AND issued_at < ?";
        let binds = (now_text.as_str(), cert_cutoff.as_str());
        let pending_certificates = self.exec(&mut *tx, OP, sql4, binds).await?;
        let sql5 = "DELETE FROM android_manifests WHERE created_at < ? AND NOT EXISTS (SELECT 1 FROM deployment_android da WHERE da.tenant_id = android_manifests.tenant_id AND da.manifest_token = android_manifests.token) AND NOT EXISTS (SELECT 1 FROM devices d WHERE d.tenant_id = android_manifests.tenant_id AND d.manifest_token = android_manifests.token)";
        let manifests = self.exec(&mut *tx, OP, sql5, cert_cutoff.as_str()).await?;
        let sql6 = "UPDATE devices SET state = 'unenroll_unconfirmed' WHERE state = 'unenrolling' AND EXISTS (SELECT 1 FROM device_actions a WHERE a.tenant_id = devices.tenant_id AND a.device_id = devices.id AND a.platform = 'android' AND a.action_type IN ('unenroll', 'wipe') AND a.cancelled_at IS NULL AND a.failed_at IS NULL AND a.completed_at IS NULL AND COALESCE(a.acknowledged_at, a.delivered_at, a.requested_at) < ?)";
        self.exec(&mut *tx, OP, sql6, window_cutoff.as_str())
            .await?;
        tx.commit().await.db(OP)?;
        Ok(CleanupCounts {
            enrollment_sessions,
            enrollment_tokens,
            pending_certificates,
            manifests,
        })
    }
    async fn session_get(&self, id: &SessionId) -> Result<Option<SessionRecord>, Error> {
        let sql = "SELECT id, email, kind, principal, client_id, scopes, idp, created_at, expires_at, revoked_at FROM sessions WHERE id = ?";
        self.record_opt(&self.pool, "get session", sql, id.as_str())
            .await
    }

    async fn access_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        self.token_session(TokenTable::Access, id, secret_sha256)
            .await
    }

    async fn refresh_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        self.token_session(TokenTable::Refresh, id, secret_sha256)
            .await
    }

    async fn session_revoke_by_id(&self, id: &SessionId, now: Timestamp) -> Result<bool, Error> {
        let sql = "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL";
        let binds = (encode_ts(now), id.as_str());
        let updated = self.exec(&self.pool, "revoke session", sql, binds).await?;
        Ok(updated > 0)
    }

    async fn oauth_request_create(&self, request: NewOAuthRequest) -> Result<(), Error> {
        let sql = "INSERT INTO oauth_requests (id, client_id, client_source, client_snapshot, redirect_uri, scopes, pkce_challenge, state, device_code_hash, user_code, poll_interval, status, expires_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)";
        let binds = (
            &request.id,
            &request.client_id,
            request.client_source.as_str(),
            &request.client_snapshot,
            &request.redirect_uri,
            &request.scopes,
            &request.pkce_challenge,
            &request.state,
            request.device_code_hash.map(|hash| hash.to_vec()),
            &request.user_code,
            request.poll_interval,
            encode_ts(request.expires_at),
            encode_ts(request.created_at),
        );
        self.exec(&self.pool, "create oauth request", sql, binds)
            .await?;
        Ok(())
    }

    async fn oauth_request_get(&self, id: &str) -> Result<Option<OAuthRequestRecord>, Error> {
        self.oauth_request_by(OAuthColumn::Id, id).await
    }

    async fn oauth_request_find_by_user_code(
        &self,
        user_code: &str,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        self.oauth_request_by(OAuthColumn::UserCode, user_code)
            .await
    }

    async fn oauth_request_find_by_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        self.oauth_request_by(OAuthColumn::CodeHash, hash.as_slice())
            .await
    }

    async fn oauth_request_find_by_device_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>, Error> {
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
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        let status = if code_hash.is_some() {
            OAuthRequestStatus::CodeIssued
        } else {
            OAuthRequestStatus::Approved
        };
        let sql = "UPDATE oauth_requests SET status = ?, session_id = ?, approved_by = ?, approved_at = ?, code_hash = ?, code_expires_at = ? WHERE id = ? AND status = 'pending' AND expires_at > ?";
        let binds = (
            status.as_str(),
            session_id.as_str(),
            email.as_str(),
            encode_ts(now),
            code_hash.map(|hash| hash.to_vec()),
            code_expires_at.map(encode_ts),
            id,
            encode_ts(now),
        );
        let updated = self
            .exec(&self.pool, "approve oauth request", sql, binds)
            .await?;
        if updated == 0 {
            return Ok(None);
        }
        self.oauth_request_by(OAuthColumn::Id, id).await
    }

    async fn oauth_request_deny(
        &self,
        id: &str,
        session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        let sql = "UPDATE oauth_requests SET status = 'denied', session_id = ?, approved_at = ? WHERE id = ? AND status = 'pending' AND expires_at > ?";
        let binds = (session_id.as_str(), encode_ts(now), id, encode_ts(now));
        let updated = self
            .exec(&self.pool, "deny oauth request", sql, binds)
            .await?;
        if updated == 0 {
            return Ok(None);
        }
        self.oauth_request_by(OAuthColumn::Id, id).await
    }

    async fn oauth_request_consume(
        &self,
        id: &str,
        issued_session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        let sql = "UPDATE oauth_requests SET status = 'consumed', consumed_at = ?, issued_session_id = ? WHERE id = ? AND status IN ('approved', 'code_issued') AND consumed_at IS NULL";
        let binds = (encode_ts(now), issued_session_id.as_str(), id);
        let updated = self
            .exec(&self.pool, "consume oauth request", sql, binds)
            .await?;
        if updated == 0 {
            return Ok(None);
        }
        self.oauth_request_by(OAuthColumn::Id, id).await
    }

    async fn oauth_request_touch_poll(&self, id: &str, at: Timestamp) -> Result<(), Error> {
        let sql = "UPDATE oauth_requests SET last_polled_at = ? WHERE id = ?";
        let binds = (encode_ts(at), id);
        self.exec(&self.pool, "update oauth poll time", sql, binds)
            .await?;
        Ok(())
    }

    async fn oauth_client_create(&self, client: NewOAuthClient) -> Result<(), Error> {
        let sql = "INSERT INTO oauth_clients (client_id, metadata, redirect_uris, registered_ip, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)";
        let binds = (
            &client.client_id,
            &client.metadata,
            &client.redirect_uris,
            &client.registered_ip,
            encode_ts(client.created_at),
            encode_ts(client.created_at),
        );
        self.exec(&self.pool, "create oauth client", sql, binds)
            .await?;
        Ok(())
    }

    async fn oauth_client_get(&self, client_id: &str) -> Result<Option<OAuthClientRecord>, Error> {
        let sql =
            "SELECT client_id, metadata, redirect_uris FROM oauth_clients WHERE client_id = ?";
        let row: Option<(String, String, String)> = self
            .opt(&self.pool, "get oauth client", sql, client_id)
            .await?;
        Ok(
            row.map(|(client_id, metadata, redirect_uris)| OAuthClientRecord {
                client_id,
                metadata,
                redirect_uris,
            }),
        )
    }

    async fn oauth_client_count(&self) -> Result<u64, Error> {
        let sql = "SELECT COUNT(*) FROM oauth_clients";
        let count: i64 = self.one(&self.pool, "count oauth clients", sql, ()).await?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    async fn passkey_create(&self, passkey: NewPasskey) -> Result<(), Error> {
        let sql = "INSERT INTO passkeys (credential_id, email, public_key, sign_count, transports, aaguid, name, created_at, last_used_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL)";
        let binds = (
            &passkey.credential_id,
            passkey.email.as_str(),
            &passkey.public_key,
            i64::try_from(passkey.sign_count).unwrap_or(0),
            &passkey.transports,
            &passkey.aaguid,
            &passkey.name,
            encode_ts(passkey.created_at),
        );
        self.exec(&self.pool, "create passkey", sql, binds).await?;
        Ok(())
    }

    async fn passkey_list_for(&self, email: &Email) -> Result<Vec<PasskeyRecord>, Error> {
        let sql = "SELECT credential_id, email, public_key, sign_count, transports FROM passkeys WHERE email = ? ORDER BY created_at";
        self.records(&self.pool, "list passkeys", sql, email.as_str())
            .await
    }

    async fn passkey_get(&self, credential_id: &str) -> Result<Option<PasskeyRecord>, Error> {
        let sql = "SELECT credential_id, email, public_key, sign_count, transports FROM passkeys WHERE credential_id = ?";
        self.record_opt(&self.pool, "get passkey", sql, credential_id)
            .await
    }

    async fn passkey_update_use(
        &self,
        credential_id: &str,
        sign_count: u64,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let sql = "UPDATE passkeys SET sign_count = ?, last_used_at = ? WHERE credential_id = ?";
        let binds = (
            i64::try_from(sign_count).unwrap_or(0),
            encode_ts(now),
            credential_id,
        );
        let updated = self
            .exec(&self.pool, "update passkey use", sql, binds)
            .await?;
        Ok(updated > 0)
    }
    // -----------------------------------------------------------------------
    // Apple device management
    // -----------------------------------------------------------------------

    async fn apple_device_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        self.load_apple_device(&self.pool, tenant, id, "get Apple device")
            .await
    }

    async fn apple_device_get_by_udid(
        &self,
        tenant: &TenantId,
        udid: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        self.load_apple_device_by_udid(&self.pool, tenant, udid, "get Apple device by udid")
            .await
    }

    async fn apple_device_get_by_certificate(
        &self,
        certificate_id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE certificate_id = ? LIMIT 1"
        );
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
    ) -> Result<AppleDevicePage, Error> {
        const OP: &str = "list Apple devices";
        let limit = i64::from(filter.limit.clamp(1, 100));
        let mut sql =
            format!("SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE tenant_id = ?");
        if filter.state.is_some() {
            sql.push_str(" AND state = ?");
        }
        if filter.search.is_some() {
            sql.push_str(" AND (INSTR(LOWER(id), LOWER(?)) > 0 OR INSTR(LOWER(udid), LOWER(?)) > 0 OR INSTR(LOWER(COALESCE(serial_number, '')), LOWER(?)) > 0 OR INSTR(LOWER(COALESCE(device_name, '')), LOWER(?)) > 0 OR INSTR(LOWER(COALESCE(model, '')), LOWER(?)) > 0)");
        }
        if filter.cursor.is_some() {
            sql.push_str(" AND id > ?");
        }
        sql.push_str(" ORDER BY id ASC LIMIT ?");
        let mut query = crate::query::<D>(sql).bind_all(tenant.as_str());
        if let Some(state) = filter.state {
            query = query.bind(state.as_str());
        }
        if let Some(search) = &filter.search {
            query = query.bind_all((
                search.as_str(),
                search.as_str(),
                search.as_str(),
                search.as_str(),
                search.as_str(),
            ));
        }
        if let Some(cursor) = &filter.cursor {
            query = query.bind(cursor.as_str());
        }
        let rows = query.bind(limit + 1).fetch_all(&self.pool).await.db(OP)?;
        let mut items = Vec::new();
        let mut has_more = false;
        for (index, row) in rows.iter().enumerate() {
            if index == limit as usize {
                has_more = true;
                break;
            }
            items.push(AppleDeviceRecord::from_record(row, OP)?);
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
        let sql = "SELECT COUNT(*) FROM apple_devices WHERE tenant_id = ? AND state IN ('enrolling', 'enrolled')";
        let count: i64 = self.one(&self.pool, OP, sql, tenant.as_str()).await?;
        decode_u32(count, OP)
    }

    async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> Result<AppleDeviceRecord, Error> {
        const OP: &str = "authenticate Apple device";
        let now_text = encode_ts(input.now);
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
                input.certificate_id.as_str(),
                now_text.as_str(),
                input.tenant_id.as_str(),
                existing.id.as_str(),
            );
            self.exec(&mut *tx, OP, sql, binds).await?;
            existing.id
        } else {
            let sql2 = "INSERT INTO apple_devices (id, tenant_id, udid, enrollment_id, serial_number, device_name, model, model_identifier, product_name, os_version, build_version, state, certificate_id, topic, push_token, push_magic, unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at, enrolled_at, unenrolled_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'enrolling', ?, NULL, NULL, NULL, NULL, NULL, '{}', NULL, ?, NULL, NULL, ?)";
            let binds2 = (
                input.new_device_id.as_str(),
                input.tenant_id.as_str(),
                input.udid.as_str(),
                fields,
                input.certificate_id.as_str(),
                now_text.as_str(),
                now_text.as_str(),
            );
            self.exec(&mut *tx, OP, sql2, binds2).await?;
            input.new_device_id.clone()
        };
        let sql3 =
            "UPDATE apple_issued_certificates SET device_id = ? WHERE tenant_id = ? AND id = ?";
        let binds3 = (
            device_id.as_str(),
            input.tenant_id.as_str(),
            input.certificate_id.as_str(),
        );
        self.exec(&mut *tx, OP, sql3, binds3).await?;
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
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "update Apple device token";
        let _ = input.awaiting_configuration;
        let now_text = encode_ts(input.now);
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE apple_devices SET topic = ?, push_token = ?, push_magic = ?, unlock_token = COALESCE(?, unlock_token), enrolled_at = CASE WHEN state = 'enrolling' AND enrolled_at IS NULL THEN ? ELSE enrolled_at END, state = CASE WHEN state = 'enrolling' THEN 'enrolled' ELSE state END, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (
            input.topic.as_str(),
            input.token.as_slice(),
            input.push_magic.as_str(),
            input.unlock_token.as_deref(),
            now_text.as_str(),
            now_text.as_str(),
            tenant.as_str(),
            device_id,
        );
        self.exec(&mut *tx, OP, sql, binds).await?;
        let record = self
            .load_apple_device(&mut *tx, tenant, device_id, OP)
            .await?;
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
        let sql = "UPDATE apple_devices SET state = 'unenrolled', unenrolled_at = ?, topic = NULL, push_token = NULL, push_magic = NULL, unlock_token = NULL, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (
            now_text.as_str(),
            now_text.as_str(),
            tenant.as_str(),
            device_id,
        );
        self.exec(&mut *tx, OP, sql, binds).await?;
        let record = self
            .load_apple_device(&mut *tx, tenant, device_id, OP)
            .await?;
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
        let sql = "UPDATE apple_devices SET bootstrap_token = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (token.as_deref(), encode_ts(now), tenant.as_str(), device_id);
        let updated = self
            .exec(&self.pool, "set Apple bootstrap token", sql, binds)
            .await?;
        Ok(updated > 0)
    }

    async fn apple_device_set_facts(
        &self,
        tenant: &TenantId,
        device_id: &str,
        facts: &str,
        manifest_token: Option<&Sha256>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let sql = "UPDATE apple_devices SET facts = ?, manifest_token = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (
            facts,
            manifest_token.map(Sha256::as_hex),
            encode_ts(now),
            tenant.as_str(),
            device_id,
        );
        let updated = self
            .exec(&self.pool, "set Apple device facts", sql, binds)
            .await?;
        Ok(updated > 0)
    }

    async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let sql = "UPDATE apple_devices SET supervised = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (
            bool_int(supervised),
            encode_ts(now),
            tenant.as_str(),
            device_id,
        );
        let updated = self
            .exec(&self.pool, "set Apple device supervised", sql, binds)
            .await?;
        Ok(updated > 0)
    }

    async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let sql = "UPDATE apple_devices SET manifest_token = ?, last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (
            manifest_token.as_hex(),
            encode_ts(now),
            tenant.as_str(),
            device_id,
        );
        let updated = self
            .exec(&self.pool, "set Apple device manifest", sql, binds)
            .await?;
        Ok(updated > 0)
    }

    async fn apple_device_touch(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let sql = "UPDATE apple_devices SET last_check_in_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (encode_ts(now), tenant.as_str(), device_id);
        let updated = self
            .exec(&self.pool, "touch Apple device", sql, binds)
            .await?;
        Ok(updated > 0)
    }

    async fn apple_device_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<bool, Error> {
        let sql = "UPDATE apple_devices SET topic = NULL, push_token = NULL, push_magic = NULL WHERE tenant_id = ? AND id = ?";
        let binds = (tenant.as_str(), device_id);
        let updated = self
            .exec(&self.pool, "clear Apple device push", sql, binds)
            .await?;
        Ok(updated > 0)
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
        let sql = "UPDATE apple_devices SET state = ?, unenrolled_at = CASE WHEN ? = 'unenrolled' THEN ? ELSE unenrolled_at END WHERE tenant_id = ? AND id = ?";
        let binds = (
            state.as_str(),
            state.as_str(),
            encode_ts(now),
            tenant.as_str(),
            device_id,
        );
        self.exec(&mut *tx, OP, sql, binds).await?;
        let record = self
            .load_apple_device(&mut *tx, tenant, device_id, OP)
            .await?;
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
            "INSERT INTO apple_user_channels (tenant_id, device_id, user_id, enrollment_id, user_short_name, user_long_name, topic, push_token, push_magic, configured, updated_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) {}",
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
                    "updated_at"
                ]
            )
        );
        let binds = (
            channel.tenant_id.as_str(),
            channel.device_id.as_str(),
            channel.user_id.as_str(),
            channel.enrollment_id.as_deref(),
            channel.user_short_name.as_deref(),
            channel.user_long_name.as_deref(),
            channel.topic.as_deref(),
            channel.push_token.as_deref(),
            channel.push_magic.as_deref(),
            bool_int(channel.configured),
            encode_ts(channel.now),
            encode_ts(channel.now),
        );
        self.exec(&mut *tx, OP, sql, binds).await?;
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
    ) -> Result<Vec<AppleUserChannelRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_USER_CHANNEL_COLUMNS} FROM apple_user_channels WHERE tenant_id = ? AND device_id = ? ORDER BY user_id ASC"
        );
        let binds = (tenant.as_str(), device_id);
        self.records(&self.pool, "list Apple user channels", sql, binds)
            .await
    }

    async fn apple_user_channel_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<Option<AppleUserChannelRecord>, Error> {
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
    ) -> Result<bool, Error> {
        let sql = "UPDATE apple_user_channels SET topic = NULL, push_token = NULL, push_magic = NULL WHERE tenant_id = ? AND device_id = ? AND user_id = ?";
        let binds = (tenant.as_str(), device_id, user_id);
        let updated = self
            .exec(&self.pool, "clear Apple user channel push", sql, binds)
            .await?;
        Ok(updated > 0)
    }

    async fn apple_enrollment_create(
        &self,
        enrollment: NewAppleEnrollment,
    ) -> Result<AppleEnrollmentRecord, Error> {
        let record = AppleEnrollmentRecord {
            id: enrollment.id.clone(),
            tenant_id: enrollment.tenant_id.clone(),
            token_sha256: enrollment.token_sha256.to_vec(),
            expires_at: enrollment.expires_at,
            max_devices: enrollment.max_devices,
            created_at: enrollment.created_at,
        };
        let sql = "INSERT INTO apple_enrollments (id, tenant_id, token_sha256, expires_at, max_devices, created_at) VALUES (?, ?, ?, ?, ?, ?)";
        let binds = (
            record.id.as_str(),
            record.tenant_id.as_str(),
            record.token_sha256.as_slice(),
            encode_ts(record.expires_at),
            record.max_devices.map(i64::from),
            encode_ts(record.created_at),
        );
        self.exec(&self.pool, "create Apple enrollment", sql, binds)
            .await?;
        Ok(record)
    }

    async fn apple_enrollment_get_by_token(
        &self,
        token_sha256: &[u8; 32],
    ) -> Result<Option<AppleEnrollmentRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_ENROLLMENT_COLUMNS} FROM apple_enrollments WHERE token_sha256 = ?"
        );
        self.record_opt(
            &self.pool,
            "get Apple enrollment by token",
            sql,
            token_sha256.as_slice(),
        )
        .await
    }

    async fn apple_enrollment_delete(&self, tenant: &TenantId, id: &str) -> Result<bool, Error> {
        let sql = "DELETE FROM apple_enrollments WHERE tenant_id = ? AND id = ?";
        let binds = (tenant.as_str(), id);
        let removed = self
            .exec(&self.pool, "delete Apple enrollment", sql, binds)
            .await?;
        Ok(removed > 0)
    }

    async fn apple_scep_challenge_create(
        &self,
        challenge: NewAppleScepChallenge,
    ) -> Result<(), Error> {
        let sql = "INSERT INTO apple_scep_challenges (challenge_sha256, tenant_id, enrollment_id, expires_at, consumed_at, created_at) VALUES (?, ?, ?, ?, NULL, ?)";
        let binds = (
            challenge.challenge_sha256.as_slice(),
            challenge.tenant_id.as_str(),
            challenge.enrollment_id.as_str(),
            encode_ts(challenge.expires_at),
            encode_ts(challenge.created_at),
        );
        self.exec(&self.pool, "create Apple SCEP challenge", sql, binds)
            .await?;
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
        let sql = "UPDATE apple_scep_challenges SET consumed_at = ? WHERE challenge_sha256 = ? AND consumed_at IS NULL AND expires_at > ?";
        let binds = (
            now_text.as_str(),
            challenge_sha256.as_slice(),
            now_text.as_str(),
        );
        let updated = self.exec(&mut *tx, OP, sql, binds).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        }
        let sql = format!(
            "SELECT {APPLE_SCEP_COLUMNS} FROM apple_scep_challenges WHERE challenge_sha256 = ?"
        );
        let record = self
            .record_one(&mut *tx, OP, sql, challenge_sha256.as_slice())
            .await?;
        tx.commit().await.db(OP)?;
        Ok(Some(record))
    }

    async fn apple_ca_current(&self, tenant: &TenantId) -> Result<Option<AppleCaRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_CA_COLUMNS} FROM apple_ca WHERE tenant_id = ? AND is_current = 1 ORDER BY generation DESC LIMIT 1"
        );
        self.record_opt(&self.pool, "get current Apple CA", sql, tenant.as_str())
            .await
    }

    async fn apple_ca_history(&self, tenant: &TenantId) -> Result<Vec<AppleCaRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_CA_COLUMNS} FROM apple_ca WHERE tenant_id = ? ORDER BY generation DESC, issuer_id ASC"
        );
        self.records(&self.pool, "list Apple CA history", sql, tenant.as_str())
            .await
    }

    async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord, Error> {
        const OP: &str = "add Apple CA";
        let mut tx = self.begin(OP).await?;
        let sql = "UPDATE apple_ca SET is_current = 0, retired_at = COALESCE(retired_at, ?) WHERE tenant_id = ? AND is_current = 1";
        let binds = (encode_ts(ca.created_at), ca.tenant_id.as_str());
        self.exec(&mut *tx, OP, sql, binds).await?;
        let sql2 = "INSERT INTO apple_ca (tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at, not_after, retired_at, is_current) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, 1)";
        let binds2 = (
            ca.tenant_id.as_str(),
            ca.issuer_id.as_str(),
            i64::from(ca.generation),
            ca.cert_pem.as_str(),
            ca.key_storage_key.as_str(),
            encode_ts(ca.created_at),
            encode_ts(ca.not_after),
        );
        self.exec(&mut *tx, OP, sql2, binds2).await?;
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
        let binds = (
            record.id.as_str(),
            record.tenant_id.as_str(),
            record.device_id.as_deref(),
            record.serial.as_str(),
            record.issuer_id.as_str(),
            record.certificate_chain_pem.as_str(),
            encode_ts(record.issued_at),
            encode_ts(record.expires_at),
        );
        self.exec(&self.pool, "create Apple certificate", sql, binds)
            .await?;
        Ok(record)
    }

    async fn apple_certificate_find_by_serial(
        &self,
        serial: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_CERTIFICATE_COLUMNS} FROM apple_issued_certificates WHERE serial = ?"
        );
        self.record_opt(&self.pool, "find Apple certificate by serial", sql, serial)
            .await
    }

    async fn apple_certificate_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        let op = "get Apple certificate";
        let sql = format!(
            "SELECT {APPLE_CERTIFICATE_COLUMNS} FROM apple_issued_certificates WHERE tenant_id = ? AND id = ?"
        );
        self.record_opt(&self.pool, op, sql, (tenant.as_str(), id))
            .await
    }

    async fn apple_certificate_bind_device(
        &self,
        tenant: &TenantId,
        certificate_id: &str,
        device_id: &str,
    ) -> Result<bool, Error> {
        let sql =
            "UPDATE apple_issued_certificates SET device_id = ? WHERE tenant_id = ? AND id = ?";
        let binds = (device_id, tenant.as_str(), certificate_id);
        let updated = self
            .exec(&self.pool, "bind Apple certificate to device", sql, binds)
            .await?;
        Ok(updated > 0)
    }

    async fn apple_certificate_revoke_for_device(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<u32, Error> {
        const OP: &str = "revoke Apple certificates for device";
        let sql = "UPDATE apple_issued_certificates SET revoked_at = ? WHERE tenant_id = ? AND device_id = ? AND revoked_at IS NULL";
        let binds = (encode_ts(now), tenant.as_str(), device_id);
        let updated = self.exec(&self.pool, OP, sql, binds).await?;
        decode_u32(updated as i64, OP)
    }

    async fn apple_command_queue(
        &self,
        command: NewAppleCommand,
    ) -> Result<AppleCommandRecord, Error> {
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
        let binds = (
            record.id.as_str(),
            record.tenant_id.as_str(),
            record.device_id.as_str(),
            record.user_id.as_deref(),
            record.command_type.as_str(),
            record.payload.as_str(),
            record.state.as_str(),
            encode_ts(record.created_at),
        );
        self.exec(&self.pool, "queue Apple command", sql, binds)
            .await?;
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
            "SELECT id FROM apple_commands WHERE tenant_id = ? AND device_id = ? AND user_id IS NULL AND state = 'queued' ORDER BY created_at ASC, id ASC LIMIT 1{}",
            D::lock_clause()
        );
        let binds = (tenant.as_str(), device_id);
        let row: Option<(Text,)> = self.opt(&mut *tx, OP, sql, binds).await?;
        let Some((command_id,)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        let sql2 = "UPDATE apple_commands SET state = 'delivered', delivered_at = ? WHERE tenant_id = ? AND id = ? AND state = 'queued'";
        let binds2 = (now_text.as_str(), tenant.as_str(), command_id.as_str());
        let updated = self.exec(&mut *tx, OP, sql2, binds2).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        }
        let sql3 = "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?) WHERE tenant_id = ? AND id = ? AND platform = 'apple'";
        let binds3 = (now_text.as_str(), tenant.as_str(), command_id.as_str());
        self.exec(&mut *tx, OP, sql3, binds3).await?;
        let sql = format!(
            "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands WHERE tenant_id = ? AND id = ?"
        );
        let record: Option<AppleCommandRecord> = self
            .record_opt(&mut *tx, OP, sql, (tenant.as_str(), command_id.as_str()))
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
    ) -> Result<bool, Error> {
        const OP: &str = "complete Apple command";
        let now_text = encode_ts(now);
        let mut tx = self.begin(OP).await?;
        if status.eq_ignore_ascii_case("notnow") {
            let sql = "UPDATE apple_commands SET state = 'queued' WHERE tenant_id = ? AND id = ? AND acknowledged_at IS NULL";
            let binds = (tenant.as_str(), command_id);
            let updated = self.exec(&mut *tx, OP, sql, binds).await?;
            if updated == 0 {
                tx.rollback().await.db(OP)?;
                return Ok(false);
            }
            tx.commit().await.db(OP)?;
            return Ok(true);
        }
        let sql2 = "UPDATE apple_commands SET state = ?, acknowledged_at = ?, result = ? WHERE tenant_id = ? AND id = ? AND acknowledged_at IS NULL";
        let binds2 = (
            status,
            now_text.as_str(),
            result,
            tenant.as_str(),
            command_id,
        );
        let updated = self.exec(&mut *tx, OP, sql2, binds2).await?;
        if updated == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        if status.eq_ignore_ascii_case("acknowledged") {
            let sql3 = "UPDATE device_actions SET acknowledged_at = COALESCE(acknowledged_at, ?), completed_at = COALESCE(completed_at, ?) WHERE tenant_id = ? AND id = ? AND platform = 'apple' AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
            let binds3 = (
                now_text.as_str(),
                now_text.as_str(),
                tenant.as_str(),
                command_id,
            );
            self.exec(&mut *tx, OP, sql3, binds3).await?;
        } else {
            let error = result.unwrap_or(status);
            let sql4 = "UPDATE device_actions SET acknowledged_at = COALESCE(acknowledged_at, ?), failed_at = COALESCE(failed_at, ?), error = COALESCE(?, error) WHERE tenant_id = ? AND id = ? AND platform = 'apple' AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL";
            let binds4 = (
                now_text.as_str(),
                now_text.as_str(),
                error,
                tenant.as_str(),
                command_id,
            );
            self.exec(&mut *tx, OP, sql4, binds4).await?;
        }
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    async fn apple_command_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<AppleCommandRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands WHERE tenant_id = ? AND device_id = ? ORDER BY created_at ASC, id ASC"
        );
        let binds = (tenant.as_str(), device_id);
        self.records(&self.pool, "list Apple commands", sql, binds)
            .await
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
        let sql = "INSERT INTO apple_apns_requests (id, tenant_id, apple_id, encrypted_key, csr_der, link_id, poll_token, verification_url, state, created_by, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
        let binds = (
            record.id.as_str(),
            record.tenant_id.as_str(),
            record.apple_id.as_str(),
            record.encrypted_key.as_str(),
            record.csr_der.as_deref(),
            record.link_id.as_deref(),
            record.poll_token.as_deref(),
            record.verification_url.as_deref(),
            record.state.as_str(),
            created_by,
            encode_ts(record.created_at),
            encode_ts(record.updated_at),
        );
        self.exec(&self.pool, OP, sql, binds).await?;
        Ok(record)
    }

    async fn apple_apns_request_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleApnsRequestRecord>, Error> {
        let op = "get Apple APNs request";
        let sql = format!(
            "SELECT {APPLE_APNS_COLUMNS} FROM apple_apns_requests WHERE tenant_id = ? AND id = ?"
        );
        self.record_opt(&self.pool, op, sql, (tenant.as_str(), id))
            .await
    }

    async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<AppleApnsRequestRecord>, Error> {
        let sql = format!(
            "SELECT {APPLE_APNS_COLUMNS} FROM apple_apns_requests WHERE tenant_id = ? ORDER BY created_at DESC, id DESC"
        );
        self.records(&self.pool, "list Apple APNs requests", sql, tenant.as_str())
            .await
    }

    async fn apple_apns_request_set_state(
        &self,
        tenant: &TenantId,
        id: &str,
        state: &str,
        plist: Option<&[u8]>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let sql = "UPDATE apple_apns_requests SET state = ?, plist = ?, updated_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (state, plist, encode_ts(now), tenant.as_str(), id);
        let updated = self
            .exec(&self.pool, "set Apple APNs request state", sql, binds)
            .await?;
        Ok(updated > 0)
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
        let sql = "UPDATE apple_apns_requests SET state = 'imported', certificate_pem = ?, topic = ?, fingerprint = ?, not_before = ?, not_after = ?, imported_by = ?, completed_at = ?, updated_at = ? WHERE tenant_id = ? AND id = ?";
        let binds = (
            import.certificate_pem.as_str(),
            import.topic.as_str(),
            import.fingerprint.as_str(),
            encode_ts(import.not_before),
            encode_ts(import.not_after),
            imported_by,
            now_text.as_str(),
            now_text.as_str(),
            tenant.as_str(),
            id,
        );
        let updated = self.exec(&self.pool, OP, sql, binds).await?;
        Ok(updated > 0)
    }
}
