//! Shared SQL depot implementation macro.
//!
//! Generated from the MySQL backend; both SQL backends expand the same method bodies.

#[macro_export]
macro_rules! depot_sql_impl {
    ($depot:ty, $pool:ty, $tx:ty, $kind:literal, $check_op:literal $(,)?) => {
type TenantRow = (String, String, String, Option<i64>, Option<String>);

type DeploymentRow = (
    i64,
    String,
    Option<i64>,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn row_text<'r>(
    row: &'r mttx_sql::Row,
    index: usize,
    operation: &'static str,
) -> Result<&'r str, Error> {
    row.get(index).db(operation)
}

fn row_opt_text<'r>(
    row: &'r mttx_sql::Row,
    index: usize,
    operation: &'static str,
) -> Result<Option<&'r str>, Error> {
    row.get(index).db(operation)
}

fn device_from_row(row: &mttx_sql::Row, operation: &'static str) -> Result<DeviceRecord, Error> {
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
    let device_public_key_spki = row_opt_text(row, 11, operation)?;
    let request_sequence = row.get::<i64>(12).db(operation)?;
    let approved_by = row_opt_text(row, 13, operation)?;
    let enrolled_at = row_text(row, 14, operation)?;
    let last_check_in_at = row_opt_text(row, 15, operation)?;
    let created_at = row_text(row, 16, operation)?;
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
        device_public_key_spki: device_public_key_spki.map(str::to_owned),
        request_sequence: u64::try_from(request_sequence).unwrap_or(0),
        approved_by: approved_by
            .map(|email| decode_email(email, operation))
            .transpose()?,
        enrolled_at: decode_ts(enrolled_at, operation)?,
        last_check_in_at: opt_ts(last_check_in_at, operation)?,
        created_at: decode_ts(created_at, operation)?,
    })
}

fn device_action_from_row(
    row: &mttx_sql::Row,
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

async fn load_device_action<E>(
    executor: E,
    tenant: &TenantId,
    device_id: &str,
    id: &str,
    operation: &'static str,
) -> Result<Option<DeviceActionRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
         WHERE tenant_id = ? AND device_id = ? AND id = ?"
    );
    let row = mttx_sql::query(sql.as_str())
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
    row: &mttx_sql::Row,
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
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<EnrollmentSessionRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let mode = row_text(row, 2, operation)?;
    let device_public_key_spki = row_text(row, 3, operation)?;
    let pkce_challenge = row_text(row, 4, operation)?;
    let state = row_text(row, 5, operation)?;
    let token_sha256: Option<Vec<u8>> = row.get(6).db(operation)?;
    let email = row_opt_text(row, 7, operation)?;
    let code_sha256: Option<Vec<u8>> = row.get(8).db(operation)?;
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
        device_public_key_spki: device_public_key_spki.to_owned(),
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

async fn load_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &DeviceId,
    operation: &'static str,
) -> Result<Option<DeviceRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ? AND id = ?");
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| device_from_row(row, operation))
        .transpose()
}

async fn load_certificate<E>(
    executor: E,
    tenant: &TenantId,
    id: &CertificateId,
    operation: &'static str,
) -> Result<Option<IssuedCertificateRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {CERTIFICATE_COLUMNS} FROM issued_certificates WHERE tenant_id = ? AND id = ?"
    );
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| certificate_from_row(row, operation))
        .transpose()
}

async fn load_session<E>(
    executor: E,
    id: &EnrollmentSessionId,
    operation: &'static str,
) -> Result<Option<EnrollmentSessionRecord>, Error>
where
    E: mttx_sql::Executor,
{
    load_session_sql(executor, id, "", operation).await
}

/// Load an enrollment session and hold its row lock until the transaction
/// ends, so concurrent completions of one session run one after another.
async fn lock_session<E>(
    executor: E,
    id: &EnrollmentSessionId,
    operation: &'static str,
) -> Result<Option<EnrollmentSessionRecord>, Error>
where
    E: mttx_sql::Executor,
{
    load_session_sql(executor, id, row_lock_clause(), operation).await
}

async fn load_session_sql<E>(
    executor: E,
    id: &EnrollmentSessionId,
    lock: &str,
    operation: &'static str,
) -> Result<Option<EnrollmentSessionRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!("SELECT {SESSION_COLUMNS} FROM enrollment_sessions WHERE id = ?{lock}");
    let row = mttx_sql::query(sql.as_str())
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| enrollment_session_from_row(row, operation))
        .transpose()
}

async fn load_token<E>(
    executor: E,
    token_sha256: &[u8; 32],
    operation: &'static str,
) -> Result<Option<EnrollmentTokenRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let row: Option<(Vec<u8>, String, Option<String>, String, Option<String>, String)> = mttx_sql::query_as(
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

async fn insert_device<E>(
    executor: E,
    device: &DeviceRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let facts = serde_json::to_string(&device.facts).db(operation)?;
    let statuses = serde_json::to_string(&device.statuses).db(operation)?;
    mttx_sql::query(
        "INSERT INTO devices
            (id, tenant_id, mode, state, facts, manifest_token,
             last_status_token, statuses, last_error, current_certificate_id,
             pending_certificate_id, device_public_key_spki, request_sequence, approved_by,
             enrolled_at, last_check_in_at, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
    .bind(device.device_public_key_spki.as_deref())
    .bind(device.request_sequence as i64)
    .bind(device.approved_by.as_ref().map(|email| email.as_str()))
    .bind(encode_ts(device.enrolled_at))
    .bind(device.last_check_in_at.map(encode_ts))
    .bind(encode_ts(device.created_at))
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

async fn write_device_mutable<E>(
    executor: E,
    device: &DeviceRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let facts = serde_json::to_string(&device.facts).db(operation)?;
    let statuses = serde_json::to_string(&device.statuses).db(operation)?;
    mttx_sql::query(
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

async fn insert_certificate<E>(
    executor: E,
    certificate: &IssuedCertificateRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(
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

async fn insert_wake_row<E>(
    executor: E,
    tenant: &TenantId,
    device: &DeviceId,
    reason: WakeReason,
    now: Timestamp,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(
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

async fn activate_deployment_rows(
    tx: &mut $tx,
    tenant: &TenantId,
    version: i64,
    previous_active: Option<i64>,
    now_text: &str,
    operation: &'static str,
) -> Result<(), Error> {
    mttx_sql::query("DELETE FROM tenant_accounts WHERE tenant_id = ?")
        .bind(tenant.as_str())
        .execute(&mut **tx)
        .await
        .db(operation)?;
    mttx_sql::query(
        "INSERT INTO tenant_accounts (tenant_id, email)
         SELECT tenant_id, email FROM deployment_accounts
         WHERE tenant_id = ? AND version = ?",
    )
    .bind(tenant.as_str())
    .bind(version)
    .execute(&mut **tx)
    .await
    .db(operation)?;
    if previous_active != Some(version) {
        mttx_sql::query(
            "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at)
             SELECT ?, id, ?, ? FROM devices WHERE tenant_id = ?",
        )
        .bind(tenant.as_str())
        .bind(wake_reason_str(WakeReason::DesiredStateChanged))
        .bind(now_text)
        .bind(tenant.as_str())
        .execute(&mut **tx)
        .await
        .db(operation)?;
    }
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
        name,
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
        message,
        created_at,
        created_by,
        approved_at,
        approved_by,
        warnings: decode_warnings(warnings, operation)?,
    })
}

fn apple_device_from_row(
    row: &mttx_sql::Row,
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
    let push_token: Option<Vec<u8>> = row.get(14).db(operation)?;
    let push_magic = row_opt_text(row, 15, operation)?;
    let unlock_token: Option<Vec<u8>> = row.get(16).db(operation)?;
    let bootstrap_token: Option<Vec<u8>> = row.get(17).db(operation)?;
    let facts = row_text(row, 18, operation)?;
    let manifest_token = row_opt_text(row, 19, operation)?;
    let last_check_in_at = row_opt_text(row, 20, operation)?;
    let enrolled_at = row_opt_text(row, 21, operation)?;
    let unenrolled_at = row_opt_text(row, 22, operation)?;
    let created_at = row_text(row, 23, operation)?;
    let supervised: Option<i64> = row.get(24).db(operation)?;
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
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<AppleUserChannelRecord, Error> {
    let tenant_id = row_text(row, 0, operation)?;
    let device_id = row_text(row, 1, operation)?;
    let user_id = row_text(row, 2, operation)?;
    let enrollment_id = row_opt_text(row, 3, operation)?;
    let user_short_name = row_opt_text(row, 4, operation)?;
    let user_long_name = row_opt_text(row, 5, operation)?;
    let topic = row_opt_text(row, 6, operation)?;
    let push_token: Option<Vec<u8>> = row.get(7).db(operation)?;
    let push_magic = row_opt_text(row, 8, operation)?;
    let configured: i64 = row.get(9).db(operation)?;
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
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<AppleEnrollmentRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let token_sha256: Vec<u8> = row.get(2).db(operation)?;
    let expires_at = row_text(row, 3, operation)?;
    let max_devices: Option<i64> = row.get(4).db(operation)?;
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
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<AppleScepChallengeRecord, Error> {
    let challenge_sha256: Vec<u8> = row.get(0).db(operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let enrollment_id = row_text(row, 2, operation)?;
    let expires_at = row_text(row, 3, operation)?;
    let consumed_at = row_opt_text(row, 4, operation)?;
    let created_at = row_text(row, 5, operation)?;
    let udid = row_text(row, 6, operation)?;
    let serial_number = row_text(row, 7, operation)?;
    Ok(AppleScepChallengeRecord {
        challenge_sha256,
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        enrollment_id: enrollment_id.to_owned(),
        udid: udid.to_owned(),
        serial_number: serial_number.to_owned(),
        expires_at: decode_ts(expires_at, operation)?,
        consumed_at: opt_ts(consumed_at, operation)?,
        created_at: decode_ts(created_at, operation)?,
    })
}

fn apple_ca_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<AppleCaRecord, Error> {
    let tenant_id = row_text(row, 0, operation)?;
    let issuer_id = row_text(row, 1, operation)?;
    let generation: i64 = row.get(2).db(operation)?;
    let cert_pem = row_text(row, 3, operation)?;
    let key_storage_key = row_text(row, 4, operation)?;
    let created_at = row_text(row, 5, operation)?;
    let not_after = row_text(row, 6, operation)?;
    let retired_at = row_opt_text(row, 7, operation)?;
    let is_current: i64 = row.get(8).db(operation)?;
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
    row: &mttx_sql::Row,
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
    let binding = AppleCertificateBinding {
        enrollment_id: row_text(row, 9, operation)?.to_owned(),
        udid: row_text(row, 10, operation)?.to_owned(),
        serial_number: row_text(row, 11, operation)?.to_owned(),
    };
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
        binding,
    })
}

fn apple_command_from_row(
    row: &mttx_sql::Row,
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
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<AppleApnsRequestRecord, Error> {
    let opt_text = |index| -> Result<Option<String>, Error> {
        Ok(row_opt_text(row, index, operation)?.map(str::to_owned))
    };
    let csr_der: Option<Vec<u8>> = row.get(4).db(operation)?;
    let plist: Option<Vec<u8>> = row.get(6).db(operation)?;
    Ok(AppleApnsRequestRecord {
        id: row_text(row, 0, operation)?.to_owned(),
        tenant_id: TenantId::parse(row_text(row, 1, operation)?).db(operation)?,
        apple_id: row_text(row, 2, operation)?.to_owned(),
        encrypted_key: row_text(row, 3, operation)?.to_owned(),
        csr_der,
        state: row_text(row, 5, operation)?.to_owned(),
        plist,
        certificate_pem: opt_text(7)?,
        topic: opt_text(8)?,
        fingerprint: opt_text(9)?,
        not_before: opt_ts(row_opt_text(row, 10, operation)?, operation)?,
        not_after: opt_ts(row_opt_text(row, 11, operation)?, operation)?,
        created_by: decode_actor(row_text(row, 12, operation)?, operation)?,
        imported_by: row_opt_text(row, 13, operation)?
            .map(|value| decode_actor(value, operation))
            .transpose()?,
        created_at: decode_ts(row_text(row, 14, operation)?, operation)?,
        updated_at: decode_ts(row_text(row, 15, operation)?, operation)?,
        completed_at: opt_ts(row_opt_text(row, 16, operation)?, operation)?,
    })
}

fn tenant_service_link_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<mttx_depot::services::TenantServiceLink, Error> {
    let encrypted_private_key: Option<Vec<u8>> = row.get(3).db(operation)?;
    let next_private_key: Option<Vec<u8>> = row.get(4).db(operation)?;
    let status_text = row_text(row, 2, operation)?;
    let status = mttx_depot::services::TenantServiceLinkStatus::parse(status_text)
        .ok_or_else(|| data_error(operation, format!("invalid service link status '{status_text}'")))?;
    Ok(mttx_depot::services::TenantServiceLink {
        tenant_id: TenantId::parse(row_text(row, 0, operation)?).db(operation)?,
        link_id: row_text(row, 1, operation)?.to_owned(),
        status,
        encrypted_private_key,
        next_private_key,
        billing_status: row_opt_text(row, 5, operation)?.map(str::to_owned),
        last_success_at: opt_ts(row_opt_text(row, 6, operation)?, operation)?,
        last_error_code: row_opt_text(row, 7, operation)?.map(str::to_owned),
        last_error_message: row_opt_text(row, 8, operation)?.map(str::to_owned),
        last_error_at: opt_ts(row_opt_text(row, 9, operation)?, operation)?,
        apns_expiry_notice: row_opt_text(row, 10, operation)?.map(str::to_owned),
        created_at: decode_ts(row_text(row, 11, operation)?, operation)?,
    })
}

fn service_outbox_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<mttx_depot::services::ServiceOutboxRow, Error> {
    let kind_text = row_text(row, 2, operation)?;
    let kind = mttx_depot::services::ServiceOutboxKind::parse(kind_text)
        .ok_or_else(|| data_error(operation, format!("invalid service outbox kind '{kind_text}'")))?;
    let state_text = row_text(row, 4, operation)?;
    let state = mttx_depot::services::ServiceOutboxState::parse(state_text)
        .ok_or_else(|| data_error(operation, format!("invalid service outbox state '{state_text}'")))?;
    let attempts_text: i64 = row.get(5).db(operation)?;
    let attempts = u32::try_from(attempts_text)
        .map_err(|_| data_error(operation, format!("invalid service outbox attempts {attempts_text}")))?;
    Ok(mttx_depot::services::ServiceOutboxRow {
        id: row_text(row, 0, operation)?.to_owned(),
        tenant_id: TenantId::parse(row_text(row, 1, operation)?).db(operation)?,
        kind,
        payload: row_text(row, 3, operation)?.to_owned(),
        state,
        attempts,
        next_attempt_at: decode_ts(row_text(row, 6, operation)?, operation)?,
        locked_until: opt_ts(row_opt_text(row, 7, operation)?, operation)?,
        expires_at: decode_ts(row_text(row, 8, operation)?, operation)?,
        last_error: row_opt_text(row, 9, operation)?.map(str::to_owned),
        result: row_opt_text(row, 10, operation)?.map(str::to_owned),
        completed_at: opt_ts(row_opt_text(row, 11, operation)?, operation)?,
        created_at: decode_ts(row_text(row, 12, operation)?, operation)?,
    })
}

async fn load_apple_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleDeviceRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql =
        format!("SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE tenant_id = ? AND id = ?");
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_device_from_row(row, operation))
        .transpose()
}

async fn load_apple_device_by_udid<E>(
    executor: E,
    tenant: &TenantId,
    udid: &str,
    operation: &'static str,
) -> Result<Option<AppleDeviceRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE tenant_id = ? AND udid = ?"
    );
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(udid)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_device_from_row(row, operation))
        .transpose()
}

async fn load_apple_user_channel<E>(
    executor: E,
    tenant: &TenantId,
    device_id: &str,
    user_id: &str,
    operation: &'static str,
) -> Result<Option<AppleUserChannelRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {APPLE_USER_CHANNEL_COLUMNS} FROM apple_user_channels
         WHERE tenant_id = ? AND device_id = ? AND user_id = ?"
    );
    let row = mttx_sql::query(sql.as_str())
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

async fn load_apple_certificate<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleIssuedCertificateRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {APPLE_CERTIFICATE_COLUMNS} FROM apple_issued_certificates
         WHERE tenant_id = ? AND id = ?"
    );
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_certificate_from_row(row, operation))
        .transpose()
}

async fn load_apple_command<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleCommandRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands WHERE tenant_id = ? AND id = ?"
    );
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| apple_command_from_row(row, operation))
        .transpose()
}

async fn load_apple_apns_request<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleApnsRequestRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {APPLE_APNS_COLUMNS} FROM apple_apns_requests WHERE tenant_id = ? AND id = ?"
    );
    let row = mttx_sql::query(sql.as_str())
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
impl Depot for $depot {
    fn kind(&self) -> &'static str {
        $kind
    }

    async fn health(&self) -> Result<(), Error> {
        const OP: &str = $check_op;
        mttx_sql::query_scalar::<i64>("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .db(OP)?;
        Ok(())
    }

    async fn tenant_claim_purge(&self, now: Timestamp, limit: u32) -> Result<Vec<TenantId>, Error> {
        backend_tenant_claim_purge(&self.pool, now, limit).await
    }

    async fn lease_acquire(
        &self,
        name: &str,
        holder: &str,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<bool, Error> {
        backend_lease_acquire(&self.pool, name, holder, now, expires_at).await
    }

    async fn secret_create(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<SecretVersionInfo, Error> {
        backend_secret_create(&self.pool, self.clock.as_ref(), tenant, name, envelope).await
    }

    async fn apple_command_next(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleCommandRecord>, Error> {
        backend_apple_command_next(&self.pool, tenant, device_id, now).await
    }

    async fn file_record(&self, tenant: &TenantId, file: &FileInfo) -> Result<(), Error> {
        backend_file_record(&self.pool, self.clock.as_ref(), tenant, file).await
    }

    async fn policy_mapping_put(
        &self,
        tenant: &TenantId,
        source_key: &str,
        policy_id: &PolicyId,
        revision: &str,
    ) -> Result<(), Error> {
        backend_policy_mapping_put(&self.pool, tenant, source_key, policy_id, revision).await
    }

    async fn declaration_put(
        &self,
        tenant: &TenantId,
        declaration: &Declaration,
    ) -> Result<(), Error> {
        backend_declaration_put(&self.pool, self.clock.as_ref(), tenant, declaration).await
    }

    async fn manifest_put(&self, tenant: &TenantId, manifest: &Manifest) -> Result<(), Error> {
        backend_manifest_put(&self.pool, self.clock.as_ref(), tenant, manifest).await
    }

    async fn deployment_manifest_set(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        manifest_token: &Sha256,
    ) -> Result<(), Error> {
        backend_deployment_manifest_set(&self.pool, tenant, version, manifest_token).await
    }

    async fn pki_state_put(&self, key: &str, value: &str, now: Timestamp) -> Result<(), Error> {
        backend_pki_state_put(&self.pool, key, value, now).await
    }

    async fn apple_user_channel_upsert(
        &self,
        channel: NewAppleUserChannel,
    ) -> Result<AppleUserChannelRecord, Error> {
        backend_apple_user_channel_upsert(&self.pool, channel).await
    }

        async fn tenant_create(&self, tenant: NewTenant, owner: &Email) -> Result<TenantCreate, Error> {
        const OP: &str = "create tenant";
        let NewTenant {
            id,
            name,
            created_at,
        } = tenant;
        let mut tx = begin_tx(&self.pool, OP).await?;

        // Lock the owner's account rows (and the index gap when there are
        // none) so concurrent creates for one email cannot both pass the
        // limit check. A losing racer gets a deadlock error instead.
        let sql = format!(
            "SELECT COUNT(*)
             FROM tenant_accounts ta
             JOIN tenants t ON t.id = ta.tenant_id
             WHERE ta.email = ? AND t.deleted_at IS NULL{}",
            row_lock_clause()
        );
        let active_count: i64 = mttx_sql::query_scalar(sql.as_str())
        .bind(owner.as_str())
        .fetch_one(&mut *tx)
        .await
        .db(OP)?;
        if active_count >= 5 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantCreate::EmailLimitReached { max: 5 });
        }

        mttx_sql::query(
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

        mttx_sql::query("INSERT INTO tenant_accounts (tenant_id, email) VALUES (?, ?)")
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
        let rows: Vec<TenantRow> = mttx_sql::query_as(sql)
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
        let row: Option<TenantRow> = mttx_sql::query_as(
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
        let rows: Vec<TenantRow> = mttx_sql::query_as(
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
        let row: Option<TenantRow> = mttx_sql::query_as(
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
        let now = self.clock.now();
        let mut tx = begin_tx(&self.pool, OP).await?;
        let result = mttx_sql::query(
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
        let row: TenantRow = mttx_sql::query_as(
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
        let now = self.clock.now();
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(String, String, String, Option<i64>, Option<String>, Option<String>)> =
            mttx_sql::query_as(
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

        let result = mttx_sql::query(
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
            name,
            created_at: decode_ts(&created_at, OP)?,
            active_deployment: opt_version(active_version, OP)?,
            deleted_at: None,
            restore_by: None,
        };
        Ok(TenantRestore::Restored(tenant))
    }

        async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool, Error> {
        const OP: &str = "finish tenant purge";
        let mut tx = begin_tx(&self.pool, OP).await?;
        const PURGE_STATEMENTS: &[&str] = &[
            "DELETE FROM service_outbox WHERE tenant_id = ?",
            "DELETE FROM tenant_service_links WHERE tenant_id = ?",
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
            "DELETE FROM tenant_sso_domains WHERE tenant_id = ?",
            "DELETE FROM android_manifests WHERE tenant_id = ?",
            "DELETE FROM android_declarations WHERE tenant_id = ?",
            "DELETE FROM android_policies WHERE tenant_id = ?",
            "DELETE FROM deployments WHERE tenant_id = ?",
            "DELETE FROM secret_versions WHERE tenant_id = ?",
            "DELETE FROM secret_names WHERE tenant_id = ?",
            "DELETE FROM files WHERE tenant_id = ?",
            "DELETE FROM tenant_accounts WHERE tenant_id = ?",
        ];
        for sql in PURGE_STATEMENTS {
            mttx_sql::query(*sql)
                .bind(id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
        }
        let result = mttx_sql::query("DELETE FROM tenants WHERE id = ?")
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
        mttx_sql::query(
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
        let now = self.clock.now();
        let now_text = encode_ts(now);
        let mut tx = begin_tx(&self.pool, OP).await?;
        let result = mttx_sql::query(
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
            let email: String = mttx_sql::query_scalar("SELECT email FROM logins WHERE id = ?")
                .bind(id.as_str())
                .fetch_one(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(LoginVerify::Verified {
                email: decode_email(&email, OP)?,
            });
        }

        let row: Option<(i64, String, Option<String>)> =
            mttx_sql::query_as("SELECT attempts, expires_at, used_at FROM logins WHERE id = ?")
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

        let result = mttx_sql::query(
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
        let new_attempts: i64 = mttx_sql::query_scalar("SELECT attempts FROM logins WHERE id = ?")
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        mttx_sql::query(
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
            mttx_sql::query(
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
            mttx_sql::query(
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(String, Vec<u8>, String, Option<String>, String, String, Option<String>)> =
            mttx_sql::query_as(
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
            mttx_sql::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(&now_text)
                .bind(session_id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }

        let result = mttx_sql::query(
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
            mttx_sql::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(&now_text)
                .bind(session_id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }

        mttx_sql::query(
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
        mttx_sql::query(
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(String, Vec<u8>)> =
            mttx_sql::query_as("SELECT session_id, secret_sha256 FROM refresh_tokens WHERE id = ?")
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
        mttx_sql::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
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
        let now = self.clock.now();
        let row: Option<(
            String,
            String,
            Vec<u8>,
            String,
            Option<String>,
            Option<String>,
            String,
        )> = mttx_sql::query_as(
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
        let _ = mttx_sql::query(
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
        let row: Option<(String, String, Option<String>)> =
            mttx_sql::query_as("SELECT id, expires_at, last_used_at FROM api_tokens WHERE id = ?")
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
        let rows: Vec<(String, i64, String, Option<String>)> = mttx_sql::query_as(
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

        async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error> {
        const OP: &str = "delete secret";
        let now = encode_ts(self.clock.now());
        let mut tx = begin_tx(&self.pool, OP).await?;
        let result = mttx_sql::query(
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
        mttx_sql::query(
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
        let envelope: Option<(Vec<u8>,)> = mttx_sql::query_as(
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
        let created_at = self.clock.now();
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

        let mut tx = begin_tx(&self.pool, OP).await?;
        let updated =
            mttx_sql::query("UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?")
                .bind(tenant.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentCreate::TenantNotFound);
        }
        let (latest_version, active_version): (i64, Option<i64>) =
            mttx_sql::query_as("SELECT latest_version, active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_one(&mut *tx)
                .await
                .db(OP)?;
        let version = parse_version(latest_version, OP)?;
        let base = opt_version(active_version, OP)?;

        mttx_sql::query(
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
            let mut query = mttx_sql::query(sql.as_str());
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
                mttx_sql::query_as::<(String, Option<i64>)>(sql.as_str())
                    .bind(tenant.as_str());
            for reference in &secret_refs {
                query = query.bind(reference.name.as_str());
            }
            let latest_versions: std::collections::BTreeMap<String, Option<i64>> = query
                .fetch_all(&mut *tx)
                .await
                .db(OP)?
                .into_iter()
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
            let mut query = mttx_sql::query(sql.as_str());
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
            let mut query = mttx_sql::query(sql.as_str())
                .bind(latest_version)
                .bind(tenant.as_str());
            for hash in &file_hashes {
                query = query.bind(hash.as_hex());
            }
            let inserted = query.execute(&mut *tx).await.db(OP)?;
            if inserted.rows_affected() < file_hashes.len() as u64 {
                let copied: Vec<(String,)> = mttx_sql::query_as(
                    "SELECT sha256 FROM deployment_files WHERE tenant_id = ? AND version = ?",
                )
                .bind(tenant.as_str())
                .bind(latest_version)
                .fetch_all(&mut *tx)
                .await
                .db(OP)?;
                let copied: std::collections::BTreeSet<&str> = copied.iter().map(|(sha,)| sha.as_str()).collect();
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
            mttx_sql::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };

        let rows: Vec<DeploymentRow> = match page.cursor {
            Some(cursor) => mttx_sql::query_as(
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
            None => mttx_sql::query_as(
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
            mttx_sql::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };
        let row: Option<DeploymentRow> = mttx_sql::query_as(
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

        let secret_rows: Vec<(String, i64)> = mttx_sql::query_as(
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

        let file_rows: Vec<(String, i64)> = mttx_sql::query_as(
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
        let config: Option<String> = mttx_sql::query_scalar(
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
        let rows: Vec<(String, i64, Vec<u8>)> = mttx_sql::query_as(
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
        let now = self.clock.now();
        let now_text = encode_ts(now);
        let approved_by_json = serde_json::to_string(approved_by).db(OP)?;
        let version_value = i64::from(version.get());
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(
            String,
            Option<i64>,
            Option<String>,
            String,
            String,
            Option<String>,
        )> = mttx_sql::query_as(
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
            mttx_sql::query_as("SELECT active_version FROM tenants WHERE id = ?")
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

        let updated = mttx_sql::query(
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
            mttx_sql::query("UPDATE tenants SET active_version = ? WHERE id = ?")
                .bind(version_value)
                .bind(tenant.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?
        } else {
            mttx_sql::query(
                "UPDATE tenants SET active_version = ?
                 WHERE id = ?
                   AND ((active_version IS NULL AND ? IS NULL) OR active_version = ?)",
            )
            .bind(version_value)
            .bind(tenant.as_str())
            .bind(base_version)
            .bind(base_version)
            .execute(&mut *tx)
            .await
            .db(OP)?
        };
        if tenant_update.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            let active_row: Option<(Option<i64>,)> =
                mttx_sql::query_as("SELECT active_version FROM tenants WHERE id = ?")
                    .bind(tenant.as_str())
                    .fetch_optional(&self.pool)
                    .await
                    .db(OP)?;
            let active = match active_row {
                Some((active_version,)) => opt_version(active_version, OP)?,
                None => None,
            };
            return Ok(DeploymentApprove::Warnings(vec![stale_base_warning(
                opt_version(base_version, OP)?,
                active,
            )]));
        }

        activate_deployment_rows(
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
            message,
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
        let now = self.clock.now();
        let now_text = encode_ts(now);
        let version_value = i64::from(version.get());
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(
            String,
            Option<i64>,
            Option<String>,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        )> = mttx_sql::query_as(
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
            mttx_sql::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let previous_active = previous_active_row.and_then(|(value,)| value);
        mttx_sql::query("UPDATE tenants SET active_version = ? WHERE id = ?")
            .bind(version_value)
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        activate_deployment_rows(
            &mut tx,
            tenant,
            version_value,
            previous_active,
            &now_text,
            OP,
        )
        .await?;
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
            message,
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
            mttx_sql::query_scalar::<String>(sql.as_str()).bind(tenant.as_str());
        for hash in hashes {
            query = query.bind(hash.as_hex());
        }
        let present: Vec<String> = query.fetch_all(&self.pool).await.db(OP)?;
        let present: std::collections::BTreeSet<String> = present.into_iter().collect();
        Ok(hashes
            .iter()
            .filter(|hash| !present.contains(hash.as_hex()))
            .cloned()
            .collect())
    }

        async fn policy_mapping_get(
        &self,
        tenant: &TenantId,
        source_key: &str,
    ) -> Result<Option<(PolicyId, String)>, Error> {
        const OP: &str = "get Android policy mapping";
        let row: Option<(String, String)> = mttx_sql::query_as(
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
                revision,
            ))),
            None => Ok(None),
        }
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
        let mut query = mttx_sql::query_as::<(String, String, String)>(sql.as_str())
            .bind(tenant.as_str());
        for reference in refs {
            query = query
                .bind(reference.id.as_str())
                .bind(reference.token.as_hex());
        }
        let rows = query.fetch_all(&self.pool).await.db(OP)?;
        let contents: std::collections::BTreeMap<(&str, &str), &str> = rows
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

        async fn manifest_get(
        &self,
        tenant: &TenantId,
        token: &Sha256,
    ) -> Result<Option<Manifest>, Error> {
        const OP: &str = "get Android manifest";
        let content: Option<String> = mttx_sql::query_scalar(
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

        async fn deployment_manifest_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        const OP: &str = "get deployment Android manifest";
        let token: Option<String> = mttx_sql::query_scalar(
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        mttx_sql::query("DELETE FROM tenant_domains WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        if let Some(domain) = domain {
            mttx_sql::query("INSERT INTO tenant_domains (tenant_id, domain) VALUES (?, ?)")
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
        let row: Option<TenantRow> = mttx_sql::query_as(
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

        async fn tenant_sso_domains_set(
        &self,
        tenant: &TenantId,
        domains: &[String],
    ) -> Result<(), Error> {
        const OP: &str = "set tenant SSO domains";
        let mut tx = begin_tx(&self.pool, OP).await?;
        mttx_sql::query("DELETE FROM tenant_sso_domains WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        let unique: std::collections::BTreeSet<&str> =
            domains.iter().map(String::as_str).collect();
        for domain in unique {
            mttx_sql::query("INSERT INTO tenant_sso_domains (tenant_id, domain) VALUES (?, ?)")
                .bind(tenant.as_str())
                .bind(domain)
                .execute(&mut *tx)
                .await
                .db(OP)?;
        }
        tx.commit().await.db(OP)?;
        Ok(())
    }

        async fn tenant_list_by_sso_domain(&self, domain: &str) -> Result<Vec<TenantId>, Error> {
        const OP: &str = "list tenants by SSO domain";
        let ids: Vec<String> = mttx_sql::query_scalar(
            "SELECT t.id
             FROM tenants t
             JOIN tenant_sso_domains sd ON sd.tenant_id = t.id
             WHERE sd.domain = ? AND t.deleted_at IS NULL
             ORDER BY t.created_at, t.id",
        )
        .bind(domain)
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        ids.iter().map(|id| TenantId::parse(id).db(OP)).collect()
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
        mttx_sql::query(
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
        load_token(&self.pool, token_sha256, OP).await
    }

        async fn enrollment_session_create(&self, session: NewEnrollmentSession) -> Result<(), Error> {
        const OP: &str = "create enrollment session";
        let NewEnrollmentSession {
            id,
            tenant_id,
            mode,
            device_public_key_spki,
            pkce_challenge,
            state,
            token_sha256,
            email,
            expires_at,
            created_at,
        } = session;
        mttx_sql::query(
            "INSERT INTO enrollment_sessions
                (id, tenant_id, mode, device_public_key_spki, pkce_challenge, state,
                 token_sha256, email, code_sha256, approver, expires_at, approved_at,
                 consumed_at, device_id, certificate_id, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, ?, NULL, NULL, NULL, NULL, ?)",
        )
        .bind(id.as_str())
        .bind(tenant_id.as_str())
        .bind(mode.as_str())
        .bind(device_public_key_spki.as_str())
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
        load_session(&self.pool, id, OP).await
    }

        async fn enrollment_session_find_by_token_key(
        &self,
        token_sha256: &[u8; 32],
        device_key: &str,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        const OP: &str = "find enrollment session by token key";
        let sql = format!(
            "SELECT {SESSION_COLUMNS} FROM enrollment_sessions
             WHERE token_sha256 = ? AND device_public_key_spki = ?
             ORDER BY created_at DESC, id DESC LIMIT 1"
        );
        let row = mttx_sql::query(sql.as_str())
            .bind(token_sha256.to_vec())
            .bind(device_key)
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let result = mttx_sql::query(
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
        let session = load_session(&mut *tx, id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(session)
    }

        async fn enrollment_complete(
        &self,
        completion: EnrollmentCompletion,
    ) -> Result<EnrollmentCompleteOutcome, Error> {
        const OP: &str = "complete enrollment";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(session) = lock_session(&mut *tx, &completion.session_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(EnrollmentCompleteOutcome::SessionNotFound);
        };
        match check_enrollment_completion(&session, &completion) {
            EnrollmentCompleteCheck::Reject(outcome) => {
                tx.rollback().await.db(OP)?;
                return Ok(outcome);
            }
            EnrollmentCompleteCheck::AlreadyEnrolled => {
                if let Some(device_id) = session.device_id.clone() {
                    let device =
                        load_device(&mut *tx, &session.tenant_id, &device_id, OP).await?;
                    if let Some(device) = device {
                        tx.commit().await.db(OP)?;
                        return Ok(EnrollmentCompleteOutcome::AlreadyEnrolled { device });
                    }
                }
                tx.rollback().await.db(OP)?;
                return Ok(EnrollmentCompleteOutcome::SessionConsumed);
            }
            EnrollmentCompleteCheck::Ready => {}
        }

        // Claim the session with a compare-and-swap so concurrent completions
        // cannot both mint a device from one enrollment grant.
        let now_text = encode_ts(completion.now);
        let claimed = mttx_sql::query(
            "UPDATE enrollment_sessions
             SET consumed_at = ?, device_id = ?, certificate_id = NULL
             WHERE id = ? AND consumed_at IS NULL AND expires_at > ?
               AND device_public_key_spki = ? AND mode = ?",
        )
        .bind(&now_text)
        .bind(completion.device_id.as_str())
        .bind(completion.session_id.as_str())
        .bind(&now_text)
        .bind(completion.device_public_key_spki.as_str())
        .bind(completion.mode.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if claimed.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            let fresh = load_session(&self.pool, &completion.session_id, OP).await?;
            let Some(fresh) = fresh else {
                return Ok(EnrollmentCompleteOutcome::SessionNotFound);
            };
            return match check_enrollment_completion(&fresh, &completion) {
                EnrollmentCompleteCheck::Reject(outcome) => Ok(outcome),
                EnrollmentCompleteCheck::AlreadyEnrolled => {
                    let mut read_tx = begin_tx(&self.pool, OP).await?;
                    let result = match fresh.device_id.clone() {
                        Some(device_id) => {
                            load_device(&mut *read_tx, &fresh.tenant_id, &device_id, OP).await?
                        }
                        None => None,
                    };
                    read_tx.commit().await.db(OP)?;
                    match result {
                        Some(device) => Ok(EnrollmentCompleteOutcome::AlreadyEnrolled { device }),
                        None => Ok(EnrollmentCompleteOutcome::SessionConsumed),
                    }
                }
                EnrollmentCompleteCheck::Ready => Ok(EnrollmentCompleteOutcome::SessionConsumed),
            };
        }

        if let Some(token_sha256) = completion.token_sha256 {
            let consumed = mttx_sql::query(
                "UPDATE enrollment_tokens SET consumed_at = ?
                 WHERE token_sha256 = ? AND consumed_at IS NULL",
            )
            .bind(&now_text)
            .bind(token_sha256.to_vec())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if consumed.rows_affected() == 0 {
                tx.rollback().await.db(OP)?;
                return Ok(EnrollmentCompleteOutcome::TokenConsumed);
            }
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
            current_certificate_id: None,
            pending_certificate_id: None,
            device_public_key_spki: Some(completion.device_public_key_spki.clone()),
            request_sequence: 0,
            approved_by: completion.approved_by.clone(),
            enrolled_at: completion.now,
            last_check_in_at: None,
            created_at: completion.now,
        };
        insert_device(&mut *tx, &device, OP).await?;

        tx.commit().await.db(OP)?;
        Ok(EnrollmentCompleteOutcome::Enrolled { device })
    }

        async fn device_get(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
    ) -> Result<Option<DeviceRecord>, Error> {
        const OP: &str = "get Android device";
        load_device(&self.pool, tenant, id, OP).await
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
        let mut query = mttx_sql::query(sql.as_str()).bind(tenant.as_str());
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut device) =
            load_device(&mut *tx, &update.tenant_id, &update.device_id, OP).await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(update.now);

        type ActionStateRow = (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let action_states: std::collections::BTreeMap<String, ActionStateRow> = if update.command_acks.is_empty() {
            std::collections::BTreeMap::new()
        } else {
            let sql = format!(
                "SELECT id, action_type, acknowledged_at, completed_at, cancelled_at, failed_at
                 FROM device_actions
                 WHERE tenant_id = ? AND device_id = ? AND platform = 'android'
                   AND id IN ({})",
                placeholders(update.command_acks.len())
            );
            let mut query = mttx_sql::query_as::<ActionStateRow>(sql.as_str())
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
                .map(|row| (row.0.clone(), row))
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
                    mttx_sql::query(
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
                    mttx_sql::query(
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
                    mttx_sql::query(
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

        apply_sync_metadata(&mut device, &update);

        let command_rows: Vec<(String, String)> = mttx_sql::query_as(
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
        mttx_sql::query(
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
            let id = CommandId::new(action_id);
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
        write_device_mutable(&mut *tx, &device, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(Some(DeviceSyncOutcome {
            device,
            commands,
            stored_status_token,
        }))
    }

        async fn tenant_active_device_count(
            &self,
            tenant: &TenantId,
            start: Timestamp,
            end: Timestamp,
        ) -> Result<u32, Error> {
            const OP: &str = "count active tenant devices";
            let start_text = encode_ts(start);
            let end_text = encode_ts(end);
            let count: i64 = mttx_sql::query_scalar(
                "SELECT COUNT(*) FROM (
                    SELECT id FROM devices
                    WHERE tenant_id = ? AND last_check_in_at IS NOT NULL
                      AND last_check_in_at >= ? AND last_check_in_at < ?
                    UNION
                    SELECT id FROM apple_devices
                    WHERE tenant_id = ? AND last_check_in_at IS NOT NULL
                      AND last_check_in_at >= ? AND last_check_in_at < ?
                 ) AS active_devices",
            )
            .bind(tenant.as_str())
            .bind(&start_text)
            .bind(&end_text)
            .bind(tenant.as_str())
            .bind(&start_text)
            .bind(&end_text)
            .fetch_one(&self.pool)
            .await
            .db(OP)?;
            decode_u32(count, OP)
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        // Lock the device row so two requests cannot both find no pending
        // action of this type and queue duplicates.
        let lock = row_lock_clause();
        let exists_sql = match platform {
            DevicePlatform::Android => format!(
                "SELECT 1 FROM devices WHERE tenant_id = ? AND id = ?{lock}"
            ),
            DevicePlatform::Apple => format!(
                "SELECT 1 FROM apple_devices WHERE tenant_id = ? AND id = ?{lock}"
            ),
        };
        let exists: Option<(i64,)> = mttx_sql::query_as(exists_sql.as_str())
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
        let pending = mttx_sql::query(pending_sql.as_str())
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
        mttx_sql::query(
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
            insert_wake_row(
                &mut *tx,
                &tenant_id,
                &DeviceId::new(device_id.clone()),
                WakeReason::CommandQueued,
                requested_at,
                OP,
            )
            .await?;
        }
        let record = load_device_action(&mut *tx, &tenant_id, &device_id, &id, OP)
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
        load_device_action(&self.pool, tenant, device_id, id, OP).await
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
        let rows = mttx_sql::query(sql.as_str())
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(record) = load_device_action(&mut *tx, tenant, device_id, id, OP).await? else {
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
        let result = mttx_sql::query(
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
            mttx_sql::query(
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
             WHERE tenant_id = ? AND device_id = ? AND platform = ? AND action_type = ?
               AND completed_at IS NULL AND cancelled_at IS NULL AND failed_at IS NULL
             ORDER BY requested_at ASC, id ASC{}",
            row_lock_clause()
        );
        let rows = mttx_sql::query(sql.as_str())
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
        mttx_sql::query(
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
        mttx_sql::query(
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
        load_device_action(&self.pool, tenant, device_id, id, OP).await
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
        mttx_sql::query(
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
        load_device_action(&self.pool, tenant, device_id, id, OP).await
    }

        async fn device_delete(
        &self,
        tenant: &TenantId,
        platform: DevicePlatform,
        device_id: &str,
    ) -> Result<DeviceDeleteOutcome, Error> {
        const OP: &str = "delete device";
        let mut tx = begin_tx(&self.pool, OP).await?;
        match platform {
            DevicePlatform::Android => {
                let row: Option<(String,)> =
                    mttx_sql::query_as("SELECT state FROM devices WHERE tenant_id = ? AND id = ?")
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
                mttx_sql::query(
                    "DELETE FROM device_actions
                     WHERE tenant_id = ? AND device_id = ? AND platform = 'android'",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                mttx_sql::query(
                    "DELETE FROM issued_certificates WHERE tenant_id = ? AND device_id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                mttx_sql::query("DELETE FROM wake_rows WHERE tenant_id = ? AND device_id = ?")
                    .bind(tenant.as_str())
                    .bind(device_id)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                mttx_sql::query("DELETE FROM devices WHERE tenant_id = ? AND id = ?")
                    .bind(tenant.as_str())
                    .bind(device_id)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
            }
            DevicePlatform::Apple => {
                let row: Option<(String,)> = mttx_sql::query_as(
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
                    data_error(OP, format!("invalid Apple device state '{}'", state.as_str()))
                })?;
                if matches!(
                    state,
                    AppleDeviceState::Enrolled | AppleDeviceState::Unenrolling
                ) {
                    tx.rollback().await.db(OP)?;
                    return Ok(DeviceDeleteOutcome::StillManaged);
                }
                mttx_sql::query(
                    "DELETE FROM device_actions
                     WHERE tenant_id = ? AND device_id = ? AND platform = 'apple'",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                mttx_sql::query(
                    "DELETE FROM apple_user_channels WHERE tenant_id = ? AND device_id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                mttx_sql::query("DELETE FROM apple_commands WHERE tenant_id = ? AND device_id = ?")
                    .bind(tenant.as_str())
                    .bind(device_id)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                mttx_sql::query(
                    "DELETE FROM apple_issued_certificates WHERE tenant_id = ? AND device_id = ?",
                )
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                mttx_sql::query("DELETE FROM apple_devices WHERE tenant_id = ? AND id = ?")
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut device) = load_device(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        mttx_sql::query(
            "UPDATE devices SET state = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(DeviceState::Unenrolled.as_str())
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        mttx_sql::query(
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut device) = load_device(&mut *tx, tenant, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let now_text = encode_ts(now);
        mttx_sql::query(
            "UPDATE devices SET state = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(DeviceState::Unenrolled.as_str())
        .bind(tenant.as_str())
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        mttx_sql::query(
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

        async fn device_advance_request_sequence(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        sequence: u64,
    ) -> Result<bool, Error> {
        const OP: &str = "advance device request sequence";
        let result = mttx_sql::query(
            "UPDATE devices SET request_sequence = ?
             WHERE tenant_id = ? AND id = ? AND request_sequence < ?",
        )
        .bind(sequence as i64)
        .bind(tenant.as_str())
        .bind(id.as_str())
        .bind(sequence as i64)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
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
        let row = mttx_sql::query(sql.as_str())
            .bind(issuer_id)
            .bind(serial)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        match row {
            Some(row) => Ok(CertificateLookup::Found(certificate_from_row(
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
        load_certificate(&self.pool, tenant, id, OP).await
    }

        async fn certificate_set_pending(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate: NewIssuedCertificate,
        now: Timestamp,
    ) -> Result<CertificatePending, Error> {
        const OP: &str = "set pending certificate";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut device) = load_device(&mut *tx, tenant, device, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificatePending::NotFound);
        };
        if device.state != DeviceState::Enrolled {
            tx.rollback().await.db(OP)?;
            return Ok(CertificatePending::InvalidState);
        }
        let now_text = encode_ts(now);
        mttx_sql::query(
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
        insert_certificate(&mut *tx, &record, OP).await?;
        mttx_sql::query("UPDATE devices SET pending_certificate_id = ? WHERE tenant_id = ? AND id = ?")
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(certificate) =
            load_certificate(&mut *tx, tenant, certificate_id, OP).await?
        else {
            tx.rollback().await.db(OP)?;
            return Ok(CertificateActivate::NotFound);
        };
        let Some(device) = load_device(&mut *tx, tenant, device, OP).await? else {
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
                mttx_sql::query(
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
            mttx_sql::query(
                "UPDATE issued_certificates SET kind = 'device', activated_at = ?
                 WHERE tenant_id = ? AND id = ?",
            )
            .bind(&now_text)
            .bind(tenant.as_str())
            .bind(certificate_id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            mttx_sql::query(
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
        let rows: Vec<(i64, String, String, String, String)> = mttx_sql::query_as(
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
                        device_id: DeviceId::new(device_id),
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
            mttx_sql::query_scalar::<Option<i64>>("SELECT MAX(id) FROM wake_rows")
                .fetch_one(&self.pool)
                .await
                .db(OP)?;
        Ok(latest.unwrap_or(0))
    }

        async fn pki_state_get(&self, key: &str) -> Result<Option<PkiStateRecord>, Error> {
        const OP: &str = "get PKI state";
        let row: Option<(String, String, String)> =
            mttx_sql::query_as("SELECT `key`, value, updated_at FROM pki_state WHERE `key` = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        match row {
            Some((key, value, updated_at)) => Ok(Some(PkiStateRecord {
                key,
                value,
                updated_at: decode_ts(&updated_at, OP)?,
            })),
            None => Ok(None),
        }
    }

        async fn lease_release(&self, name: &str, holder: &str) -> Result<bool, Error> {
        const OP: &str = "release depot lease";
        let result = mttx_sql::query("DELETE FROM depot_leases WHERE name = ? AND holder = ?")
            .bind(name)
            .bind(holder)
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

        async fn ephemeral_insert(
            &self,
            kind: &str,
            key: &str,
            value: &[u8],
            expires_at: Timestamp,
            now: Timestamp,
        ) -> Result<bool, Error> {
            const OP: &str = "insert ephemeral value";
            let now_text = encode_ts(now);
            let expires_text = encode_ts(expires_at);
            let sql = format!(
                "SELECT expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
                row_lock_clause()
            );
            let mut tx = begin_tx(&self.pool, OP).await?;
            let existing: Option<(String,)> = mttx_sql::query_as(sql.as_str())
                .bind(kind)
                .bind(key)
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
            let inserted = match existing {
                Some((expires,)) if expires > now_text => false,
                Some(_) => {
                    mttx_sql::query(
                        "UPDATE ephemeral_values SET value = ?, expires_at = ? WHERE kind = ? AND `key` = ?",
                    )
                    .bind(value)
                    .bind(&expires_text)
                    .bind(kind)
                    .bind(key)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                    true
                }
                None => {
                    mttx_sql::query(
                        "INSERT INTO ephemeral_values (kind, `key`, value, expires_at) VALUES (?, ?, ?, ?)",
                    )
                    .bind(kind)
                    .bind(key)
                    .bind(value)
                    .bind(&expires_text)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                    true
                }
            };
            tx.commit().await.db(OP)?;
            Ok(inserted)
        }

        async fn ephemeral_get(
            &self,
            kind: &str,
            key: &str,
            now: Timestamp,
        ) -> Result<Option<Vec<u8>>, Error> {
            const OP: &str = "get ephemeral value";
            let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(
                "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?",
            )
            .bind(kind)
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
            Ok(match row {
                Some((value, expires)) if expires > encode_ts(now) => {
                    Some(value.unwrap_or_default())
                }
                _ => None,
            })
        }

        async fn ephemeral_update(
            &self,
            kind: &str,
            key: &str,
            expected_sha256: &Sha256,
            new_value: &[u8],
            now: Timestamp,
        ) -> Result<bool, Error> {
            const OP: &str = "update ephemeral value";
            let now_text = encode_ts(now);
            let sql = format!(
                "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
                row_lock_clause()
            );
            let mut tx = begin_tx(&self.pool, OP).await?;
            let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(sql.as_str())
                .bind(kind)
                .bind(key)
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
            let swapped = match row {
                Some((Some(current), expires))
                    if expires > now_text && Sha256::from_bytes(&current) == *expected_sha256 =>
                {
                    mttx_sql::query(
                        "UPDATE ephemeral_values SET value = ? WHERE kind = ? AND `key` = ?",
                    )
                    .bind(new_value)
                    .bind(kind)
                    .bind(key)
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
                    true
                }
                _ => false,
            };
            tx.commit().await.db(OP)?;
            Ok(swapped)
        }

        async fn ephemeral_take(
            &self,
            kind: &str,
            key: &str,
            now: Timestamp,
        ) -> Result<Option<Vec<u8>>, Error> {
            const OP: &str = "take ephemeral value";
            let sql = format!(
                "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
                row_lock_clause()
            );
            let mut tx = begin_tx(&self.pool, OP).await?;
            let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(sql.as_str())
                .bind(kind)
                .bind(key)
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
            let taken = match row {
                Some((value, expires)) => {
                    mttx_sql::query("DELETE FROM ephemeral_values WHERE kind = ? AND `key` = ?")
                        .bind(kind)
                        .bind(key)
                        .execute(&mut *tx)
                        .await
                        .db(OP)?;
                    (expires > encode_ts(now)).then(|| value.unwrap_or_default())
                }
                None => None,
            };
            tx.commit().await.db(OP)?;
            Ok(taken)
        }

        async fn ephemeral_purge(&self, now: Timestamp) -> Result<u64, Error> {
            const OP: &str = "purge ephemeral values";
            let result = mttx_sql::query("DELETE FROM ephemeral_values WHERE expires_at <= ?")
                .bind(encode_ts(now))
                .execute(&self.pool)
                .await
                .db(OP)?;
            Ok(result.rows_affected())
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let enrollment_sessions = mttx_sql::query(
            "DELETE FROM enrollment_sessions
             WHERE consumed_at IS NOT NULL OR expires_at <= ?",
        )
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();
        let enrollment_tokens = mttx_sql::query(
            "DELETE FROM enrollment_tokens
             WHERE consumed_at IS NOT NULL OR expires_at <= ?",
        )
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();

        mttx_sql::query(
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
        let pending_certificates = mttx_sql::query(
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

        let manifests = mttx_sql::query(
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

        mttx_sql::query(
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
        session_get_sql(&self.pool, id).await
    }

        async fn access_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        token_session_sql(&self.pool, "api_tokens", id, secret_sha256).await
    }

        async fn refresh_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        token_session_sql(&self.pool, "refresh_tokens", id, secret_sha256).await
    }

        async fn session_revoke_by_id(&self, id: &SessionId, now: Timestamp) -> Result<bool, Error> {
        session_revoke_by_id_sql(&self.pool, id, now).await
    }

        async fn oauth_request_create(&self, request: NewOAuthRequest) -> Result<(), Error> {
        oauth_request_create_sql(&self.pool, request).await
    }

        async fn oauth_request_get(&self, id: &str) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_by_str_sql(&self.pool, "id", id).await
    }

        async fn oauth_request_find_by_user_code(
        &self,
        user_code: &str,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_by_str_sql(&self.pool, "user_code", user_code).await
    }

        async fn oauth_request_find_by_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_by_hash_sql(&self.pool, "code_hash", hash).await
    }

        async fn oauth_request_find_by_device_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_by_hash_sql(&self.pool, "device_code_hash", hash).await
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
        oauth_request_approve_sql(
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
        oauth_request_deny_sql(&self.pool, id, session_id, now).await
    }

        async fn oauth_request_consume(
        &self,
        id: &str,
        issued_session_id: &SessionId,
        now: Timestamp,
    ) -> Result<Option<OAuthRequestRecord>, Error> {
        oauth_request_consume_sql(&self.pool, id, issued_session_id, now).await
    }

        async fn oauth_request_touch_poll(&self, id: &str, at: Timestamp) -> Result<(), Error> {
        oauth_request_touch_poll_sql(&self.pool, id, at).await
    }

        async fn oauth_client_create(&self, client: NewOAuthClient) -> Result<(), Error> {
        oauth_client_create_sql(&self.pool, client).await
    }

        async fn oauth_client_get(&self, client_id: &str) -> Result<Option<OAuthClientRecord>, Error> {
        oauth_client_get_sql(&self.pool, client_id).await
    }

        async fn oauth_client_count(&self) -> Result<u64, Error> {
        oauth_client_count_sql(&self.pool).await
    }

        async fn passkey_create(&self, passkey: NewPasskey) -> Result<(), Error> {
        passkey_create_sql(&self.pool, passkey).await
    }

        async fn passkey_list_for(&self, email: &Email) -> Result<Vec<PasskeyRecord>, Error> {
        passkey_list_for_sql(&self.pool, email).await
    }

        async fn passkey_get(&self, credential_id: &str) -> Result<Option<PasskeyRecord>, Error> {
        passkey_get_sql(&self.pool, credential_id).await
    }

        async fn passkey_update_use(
        &self,
        credential_id: &str,
        sign_count: u64,
        now: Timestamp,
    ) -> Result<bool, Error> {
        passkey_update_use_sql(&self.pool, credential_id, sign_count, now).await
    }

        async fn apple_device_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "get Apple device";
        load_apple_device(&self.pool, tenant, id, OP).await
    }

        async fn apple_device_get_by_udid(
        &self,
        tenant: &TenantId,
        udid: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "get Apple device by udid";
        load_apple_device_by_udid(&self.pool, tenant, udid, OP).await
    }

        async fn apple_device_get_by_certificate(
        &self,
        certificate_id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "get Apple device by certificate";
        let sql = format!(
            "SELECT {APPLE_DEVICE_COLUMNS} FROM apple_devices WHERE certificate_id = ? LIMIT 1"
        );
        let row = mttx_sql::query(sql.as_str())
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
        let mut query = mttx_sql::query(sql.as_str()).bind(tenant.as_str());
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
        let count: i64 = mttx_sql::query_scalar(
            "SELECT COUNT(*) FROM apple_devices
             WHERE tenant_id = ? AND state IN ('enrolling', 'enrolled')",
        )
        .bind(tenant.as_str())
        .fetch_one(&self.pool)
        .await
        .db(OP)?;
        decode_u32(count, OP)
    }

        async fn apple_enrollment_device_count(
        &self,
        tenant: &TenantId,
        enrollment_id: &str,
    ) -> Result<u32, Error> {
        const OP: &str = "count Apple devices for enrollment";
        let count: i64 = mttx_sql::query_scalar(
            "SELECT COUNT(*) FROM apple_devices
             WHERE tenant_id = ? AND enrollment_link_id = ?
               AND state IN ('enrolling', 'enrolled')",
        )
        .bind(tenant.as_str())
        .bind(enrollment_id)
        .fetch_one(&self.pool)
        .await
        .db(OP)?;
        decode_u32(count, OP)
    }

        async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> Result<AppleAuthenticateOutcome, Error> {
        const OP: &str = "authenticate Apple device";
        let now_text = encode_ts(input.now);
        let lock = row_lock_clause();
        let mut tx = begin_tx(&self.pool, OP).await?;
        // Lock the tenant so concurrent enrollments of new devices count each
        // other before checking the device limits.
        let tenant_sql = format!("SELECT 1 FROM tenants WHERE id = ?{lock}");
        mttx_sql::query_as::<(i64,)>(tenant_sql.as_str())
            .bind(input.tenant_id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        let certificate =
            load_apple_certificate(&mut *tx, &input.tenant_id, &input.certificate_id, OP)
                .await?
                .ok_or_else(|| data_error(OP, "certificate does not exist".to_owned()))?;
        let existing =
            load_apple_device_by_udid(&mut *tx, &input.tenant_id, &input.udid, OP).await?;
        if let Some(bound) = &certificate.device_id
            && existing.as_ref().is_none_or(|device| &device.id != bound)
        {
            tx.rollback().await.db(OP)?;
            return Ok(AppleAuthenticateOutcome::CertificateBoundToAnotherDevice);
        }
        if let Some(existing) = &existing
            && existing.serial_number.is_some()
            && existing.serial_number != input.serial_number
        {
            tx.rollback().await.db(OP)?;
            return Ok(AppleAuthenticateOutcome::SerialNumberMismatch);
        }
        if existing.is_none() {
            let active: i64 = mttx_sql::query_scalar(
                "SELECT COUNT(*) FROM apple_devices
                 WHERE tenant_id = ? AND state IN ('enrolling', 'enrolled')",
            )
            .bind(input.tenant_id.as_str())
            .fetch_one(&mut *tx)
            .await
            .db(OP)?;
            let tenant_full = input
                .tenant_max_devices
                .is_some_and(|max| active >= i64::from(max));
            let link_max: Option<Option<i64>> = mttx_sql::query_scalar(
                "SELECT max_devices FROM apple_enrollments WHERE tenant_id = ? AND id = ?",
            )
            .bind(input.tenant_id.as_str())
            .bind(input.enrollment_link_id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
            let link_full = match link_max.flatten() {
                Some(max) => {
                    let enrolled: i64 = mttx_sql::query_scalar(
                        "SELECT COUNT(*) FROM apple_devices
                         WHERE tenant_id = ? AND enrollment_link_id = ?
                           AND state IN ('enrolling', 'enrolled')",
                    )
                    .bind(input.tenant_id.as_str())
                    .bind(input.enrollment_link_id.as_str())
                    .fetch_one(&mut *tx)
                    .await
                    .db(OP)?;
                    enrolled >= max
                }
                None => false,
            };
            if tenant_full || link_full {
                tx.rollback().await.db(OP)?;
                return Ok(AppleAuthenticateOutcome::DeviceLimitReached);
            }
        }
        let device_id = if let Some(existing) = existing {
            mttx_sql::query(
                "UPDATE apple_devices SET
                    enrollment_id = ?, serial_number = ?, device_name = ?, model = ?,
                    model_identifier = ?, product_name = ?, os_version = ?, build_version = ?,
                    state = 'enrolling', certificate_id = ?, enrollment_link_id = ?, topic = NULL,
                    push_token = NULL, push_magic = NULL, unlock_token = NULL,
                    bootstrap_token = NULL, facts = '{}', manifest_token = NULL, supervised = NULL,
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
            .bind(input.enrollment_link_id.as_str())
            .bind(&now_text)
            .bind(input.tenant_id.as_str())
            .bind(&existing.id)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            existing.id
        } else {
            mttx_sql::query(
                "INSERT INTO apple_devices
                    (id, tenant_id, udid, enrollment_id, serial_number, device_name, model,
                     model_identifier, product_name, os_version, build_version, state,
                     certificate_id, enrollment_link_id, topic, push_token, push_magic,
                     unlock_token, bootstrap_token, facts, manifest_token, last_check_in_at,
                     enrolled_at, unenrolled_at, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'enrolling', ?, ?, NULL, NULL, NULL,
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
            .bind(input.enrollment_link_id.as_str())
            .bind(&now_text)
            .bind(&now_text)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            input.new_device_id.clone()
        };
        mttx_sql::query(
            "UPDATE apple_issued_certificates SET device_id = ?
             WHERE tenant_id = ? AND id = ?",
        )
        .bind(&device_id)
        .bind(input.tenant_id.as_str())
        .bind(input.certificate_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        let record = load_apple_device(&mut *tx, &input.tenant_id, &device_id, OP)
            .await?
            .ok_or_else(|| data_error(OP, "authenticated device disappeared".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(AppleAuthenticateOutcome::Authenticated(Box::new(record)))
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        mttx_sql::query(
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
        let record = load_apple_device(&mut *tx, tenant, device_id, OP).await?;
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        mttx_sql::query(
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
        let record = load_apple_device(&mut *tx, tenant, device_id, OP).await?;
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
        let result = mttx_sql::query(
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
        let result = mttx_sql::query(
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

        async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device manifest";
        let result = mttx_sql::query(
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
        let result = mttx_sql::query(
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
        let result = mttx_sql::query(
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

        async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device supervised";
        let result = mttx_sql::query(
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

        async fn apple_device_set_state(
        &self,
        tenant: &TenantId,
        device_id: &str,
        state: AppleDeviceState,
        now: Timestamp,
    ) -> Result<AppleDeviceStateUpdate, Error> {
        const OP: &str = "set Apple device state";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(existing) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(AppleDeviceStateUpdate::NotFound);
        };
        if !existing.state.can_transition_to(state) {
            tx.rollback().await.db(OP)?;
            return Ok(AppleDeviceStateUpdate::InvalidTransition(existing));
        }
        let updated = mttx_sql::query(
            "UPDATE apple_devices SET
                state = ?,
                unenrolled_at = CASE WHEN ? = 'unenrolled' THEN ? ELSE unenrolled_at END
             WHERE tenant_id = ? AND id = ? AND state = ?",
        )
        .bind(state.as_str())
        .bind(state.as_str())
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(device_id)
        .bind(existing.state.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            let fresh = load_apple_device(&self.pool, tenant, device_id, OP).await?;
            return Ok(match fresh {
                None => AppleDeviceStateUpdate::NotFound,
                Some(record) if record.state == state => AppleDeviceStateUpdate::Updated(record),
                Some(record) => AppleDeviceStateUpdate::InvalidTransition(record),
            });
        }
        let record = load_apple_device(&mut *tx, tenant, device_id, OP)
            .await?
            .ok_or_else(|| data_error(OP, "Apple device disappeared".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(AppleDeviceStateUpdate::Updated(record))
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
        let rows = mttx_sql::query(sql.as_str())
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
        load_apple_user_channel(&self.pool, tenant, device_id, user_id, OP).await
    }

        async fn apple_user_channel_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<bool, Error> {
        const OP: &str = "clear Apple user channel push";
        let result = mttx_sql::query(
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
        mttx_sql::query(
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
        let row = mttx_sql::query(sql.as_str())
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
        let result = mttx_sql::query("DELETE FROM apple_enrollments WHERE tenant_id = ? AND id = ?")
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
        mttx_sql::query(
            "INSERT INTO apple_scep_challenges
                (challenge_sha256, tenant_id, enrollment_id, udid, serial_number, expires_at,
                 consumed_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, NULL, ?)",
        )
        .bind(challenge.challenge_sha256.as_slice())
        .bind(challenge.tenant_id.as_str())
        .bind(challenge.enrollment_id.as_str())
        .bind(challenge.udid.as_str())
        .bind(challenge.serial_number.as_str())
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let result = mttx_sql::query(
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
        let row = mttx_sql::query(sql.as_str())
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
        let row = mttx_sql::query(sql.as_str())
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
        let rows = mttx_sql::query(sql.as_str())
            .bind(tenant.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.iter()
            .map(|row| apple_ca_from_row(row, OP))
            .collect()
    }

        async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord, Error> {
        const OP: &str = "add Apple CA";
        let mut tx = begin_tx(&self.pool, OP).await?;
        mttx_sql::query(
            "UPDATE apple_ca SET is_current = 0, retired_at = COALESCE(retired_at, ?)
             WHERE tenant_id = ? AND is_current = 1",
        )
        .bind(encode_ts(ca.created_at))
        .bind(ca.tenant_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        mttx_sql::query(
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
            binding: cert.binding,
        };
        mttx_sql::query(
            "INSERT INTO apple_issued_certificates
                (id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem,
                 issued_at, expires_at, revoked_at, enrollment_id, udid, serial_number)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?)",
        )
        .bind(record.id.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.device_id.as_deref())
        .bind(record.serial.as_str())
        .bind(record.issuer_id.as_str())
        .bind(record.certificate_chain_pem.as_str())
        .bind(encode_ts(record.issued_at))
        .bind(encode_ts(record.expires_at))
        .bind(record.binding.enrollment_id.as_str())
        .bind(record.binding.udid.as_str())
        .bind(record.binding.serial_number.as_str())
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
        let row = mttx_sql::query(sql.as_str())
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
        load_apple_certificate(&self.pool, tenant, id, OP).await
    }

        async fn apple_certificate_bind_device(
        &self,
        tenant: &TenantId,
        certificate_id: &str,
        device_id: &str,
    ) -> Result<bool, Error> {
        const OP: &str = "bind Apple certificate to device";
        let result = mttx_sql::query(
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
        let result = mttx_sql::query(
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
        mttx_sql::query(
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        if status.eq_ignore_ascii_case("notnow") {
            let updated = mttx_sql::query(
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
        let updated = mttx_sql::query(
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
            mttx_sql::query(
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
            mttx_sql::query(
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
        let rows = mttx_sql::query(sql.as_str())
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
        mttx_sql::query(
            "INSERT INTO apple_apns_requests
                (id, tenant_id, apple_id, encrypted_key, csr_der, state, created_by, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(record.id.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.apple_id.as_str())
        .bind(record.encrypted_key.as_str())
        .bind(record.csr_der.as_deref())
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
        load_apple_apns_request(&self.pool, tenant, id, OP).await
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
        let rows = mttx_sql::query(sql.as_str())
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
        let result = mttx_sql::query(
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
        let result = mttx_sql::query(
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

        async fn tenant_service_link_get(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<mttx_depot::services::TenantServiceLink>, Error> {
        const OP: &str = "get tenant service link";
        let sql = format!(
            "SELECT {TENANT_SERVICE_LINK_COLUMNS} FROM tenant_service_links WHERE tenant_id = ?"
        );
        let row = mttx_sql::query(sql.as_str())
            .bind(tenant.as_str())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.as_ref()
            .map(|row| tenant_service_link_from_row(row, OP))
            .transpose()
    }

        async fn tenant_service_link_list(&self) -> Result<Vec<mttx_depot::services::TenantServiceLink>, Error> {
        const OP: &str = "list tenant service links";
        let sql = format!(
            "SELECT {TENANT_SERVICE_LINK_COLUMNS} FROM tenant_service_links ORDER BY created_at, tenant_id"
        );
        let rows = mttx_sql::query(sql.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.iter()
            .map(|row| tenant_service_link_from_row(row, OP))
            .collect()
    }

        async fn tenant_service_link_save(&self, link: &mttx_depot::services::TenantServiceLink) -> Result<(), Error> {
        const OP: &str = "save tenant service link";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let existing: Option<(String,)> = mttx_sql::query_as(
            "SELECT tenant_id FROM tenant_service_links WHERE tenant_id = ?",
        )
        .bind(link.tenant_id.as_str())
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        if existing.is_some() {
            mttx_sql::query(
                "UPDATE tenant_service_links SET
                    link_id = ?, status = ?, encrypted_private_key = ?, next_private_key = ?,
                    billing_status = ?, last_success_at = ?, last_error_code = ?, last_error_message = ?,
                    last_error_at = ?, apns_expiry_notice = ?, created_at = ?
                 WHERE tenant_id = ?",
            )
            .bind(link.link_id.as_str())
            .bind(link.status.as_str())
            .bind(link.encrypted_private_key.as_deref())
            .bind(link.next_private_key.as_deref())
            .bind(link.billing_status.as_deref())
            .bind(link.last_success_at.map(encode_ts))
            .bind(link.last_error_code.as_deref())
            .bind(link.last_error_message.as_deref())
            .bind(link.last_error_at.map(encode_ts))
            .bind(link.apns_expiry_notice.as_deref())
            .bind(encode_ts(link.created_at))
            .bind(link.tenant_id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        } else {
            mttx_sql::query(
                "INSERT INTO tenant_service_links
                    (tenant_id, link_id, status, encrypted_private_key, next_private_key,
                     billing_status, last_success_at, last_error_code, last_error_message,
                     last_error_at, apns_expiry_notice, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(link.tenant_id.as_str())
            .bind(link.link_id.as_str())
            .bind(link.status.as_str())
            .bind(link.encrypted_private_key.as_deref())
            .bind(link.next_private_key.as_deref())
            .bind(link.billing_status.as_deref())
            .bind(link.last_success_at.map(encode_ts))
            .bind(link.last_error_code.as_deref())
            .bind(link.last_error_message.as_deref())
            .bind(link.last_error_at.map(encode_ts))
            .bind(link.apns_expiry_notice.as_deref())
            .bind(encode_ts(link.created_at))
            .execute(&mut *tx)
            .await
            .db(OP)?;
        }
        tx.commit().await.db(OP)?;
        Ok(())
    }

        async fn tenant_service_link_delete(&self, tenant: &TenantId) -> Result<bool, Error> {
        const OP: &str = "delete tenant service link";
        let result = mttx_sql::query("DELETE FROM tenant_service_links WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

        async fn tenant_accounts_list(&self, tenant: &TenantId) -> Result<Vec<Email>, Error> {
        const OP: &str = "list tenant accounts";
        let rows: Vec<(String,)> = mttx_sql::query_as(
            "SELECT email FROM tenant_accounts WHERE tenant_id = ? ORDER BY email",
        )
        .bind(tenant.as_str())
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(|(email,)| decode_email(email.as_str(), OP))
            .collect()
    }

        async fn service_outbox_insert(
        &self,
        row: mttx_depot::services::NewServiceOutboxRow,
    ) -> Result<mttx_depot::services::ServiceOutboxRow, Error> {
        const OP: &str = "insert service outbox row";
        let stored = mttx_depot::services::ServiceOutboxRow {
            id: row.id,
            tenant_id: row.tenant_id,
            kind: row.kind,
            payload: row.payload,
            state: mttx_depot::services::ServiceOutboxState::Pending,
            attempts: 0,
            next_attempt_at: row.next_attempt_at,
            locked_until: None,
            expires_at: row.expires_at,
            last_error: None,
            result: None,
            completed_at: None,
            created_at: row.created_at,
        };
        mttx_sql::query(
            "INSERT INTO service_outbox
                (id, tenant_id, kind, payload, state, attempts, next_attempt_at,
                 expires_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(stored.id.as_str())
        .bind(stored.tenant_id.as_str())
        .bind(stored.kind.as_str())
        .bind(stored.payload.as_str())
        .bind(stored.state.as_str())
        .bind(i64::from(stored.attempts))
        .bind(encode_ts(stored.next_attempt_at))
        .bind(encode_ts(stored.expires_at))
        .bind(encode_ts(stored.created_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(stored)
    }

        async fn service_outbox_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<mttx_depot::services::ServiceOutboxRow>, Error> {
        const OP: &str = "get service outbox row";
        let sql = format!(
            "SELECT {SERVICE_OUTBOX_COLUMNS} FROM service_outbox WHERE tenant_id = ? AND id = ?"
        );
        let row = mttx_sql::query(sql.as_str())
            .bind(tenant.as_str())
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.as_ref()
            .map(|row| service_outbox_from_row(row, OP))
            .transpose()
    }

        async fn service_outbox_list_for_tenant(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<mttx_depot::services::ServiceOutboxRow>, Error> {
        const OP: &str = "list service outbox rows";
        let sql = format!(
            "SELECT {SERVICE_OUTBOX_COLUMNS} FROM service_outbox WHERE tenant_id = ? ORDER BY created_at, id"
        );
        let rows = mttx_sql::query(sql.as_str())
            .bind(tenant.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.iter()
            .map(|row| service_outbox_from_row(row, OP))
            .collect()
    }

        async fn service_outbox_claim_due(
        &self,
        now: Timestamp,
        lease_until: Timestamp,
        limit: u32,
    ) -> Result<Vec<mttx_depot::services::ServiceOutboxRow>, Error> {
        const OP: &str = "claim service outbox rows";
        let now_text = encode_ts(now);
        let lease_text = encode_ts(lease_until);
        let lock = row_lock_clause();
        let mut tx = begin_tx(&self.pool, OP).await?;
        let sql = format!(
            "SELECT {SERVICE_OUTBOX_COLUMNS} FROM service_outbox
             WHERE state = 'pending' AND next_attempt_at <= ?
               AND (locked_until IS NULL OR locked_until <= ?)
             ORDER BY next_attempt_at, id LIMIT ?{lock}"
        );
        let rows = mttx_sql::query(sql.as_str())
            .bind(&now_text)
            .bind(&now_text)
            .bind(i64::from(limit))
            .fetch_all(&mut *tx)
            .await
            .db(OP)?;
        let mut claimed = Vec::new();
        for row in &rows {
            let mut row = service_outbox_from_row(row, OP)?;
            let result = mttx_sql::query(
                "UPDATE service_outbox SET locked_until = ?
                 WHERE id = ? AND state = 'pending'
                   AND (locked_until IS NULL OR locked_until <= ?)",
            )
            .bind(&lease_text)
            .bind(row.id.as_str())
            .bind(&now_text)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if result.rows_affected() > 0 {
                row.locked_until = Some(lease_until);
                claimed.push(row);
            }
        }
        tx.commit().await.db(OP)?;
        Ok(claimed)
    }

        async fn service_outbox_save(
        &self,
        row: &mttx_depot::services::ServiceOutboxRow,
    ) -> Result<bool, Error> {
        const OP: &str = "save service outbox row";
        let result = mttx_sql::query(
            "UPDATE service_outbox SET
                kind = ?, payload = ?, state = ?, attempts = ?, next_attempt_at = ?,
                locked_until = ?, expires_at = ?, last_error = ?, result = ?, completed_at = ?
             WHERE id = ?",
        )
        .bind(row.kind.as_str())
        .bind(row.payload.as_str())
        .bind(row.state.as_str())
        .bind(i64::from(row.attempts))
        .bind(encode_ts(row.next_attempt_at))
        .bind(row.locked_until.map(encode_ts))
        .bind(encode_ts(row.expires_at))
        .bind(row.last_error.as_deref())
        .bind(row.result.as_deref())
        .bind(row.completed_at.map(encode_ts))
        .bind(row.id.as_str())
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

        async fn service_outbox_fail_pending(
        &self,
        tenant: &TenantId,
        error: &str,
        now: Timestamp,
    ) -> Result<u32, Error> {
        const OP: &str = "fail pending service outbox rows";
        let result = mttx_sql::query(
            "UPDATE service_outbox SET state = 'failed', last_error = ?, locked_until = NULL, completed_at = ?
             WHERE tenant_id = ? AND state = 'pending'",
        )
        .bind(error)
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(u32::try_from(result.rows_affected()).unwrap_or(u32::MAX))
    }

        async fn service_outbox_make_due(
        &self,
        tenant: &TenantId,
        now: Timestamp,
    ) -> Result<u32, Error> {
        const OP: &str = "make service outbox rows due";
        let result = mttx_sql::query(
            "UPDATE service_outbox SET next_attempt_at = ?, locked_until = NULL
             WHERE tenant_id = ? AND state = 'pending' AND expires_at > ?",
        )
        .bind(encode_ts(now))
        .bind(tenant.as_str())
        .bind(encode_ts(now))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(u32::try_from(result.rows_affected()).unwrap_or(u32::MAX))
    }

        async fn service_outbox_expire(
        &self,
        now: Timestamp,
    ) -> Result<Vec<mttx_depot::services::ServiceOutboxRow>, Error> {
        const OP: &str = "expire service outbox rows";
        let now_text = encode_ts(now);
        let mut tx = begin_tx(&self.pool, OP).await?;
        let lock = row_lock_clause();
        let sql = format!(
            "SELECT {SERVICE_OUTBOX_COLUMNS} FROM service_outbox
             WHERE state = 'pending' AND expires_at <= ? ORDER BY expires_at, id{lock}"
        );
        let rows = mttx_sql::query(sql.as_str())
            .bind(&now_text)
            .fetch_all(&mut *tx)
            .await
            .db(OP)?;
        let mut expired = Vec::new();
        for row in &rows {
            let mut row = service_outbox_from_row(row, OP)?;
            let result = mttx_sql::query(
                "UPDATE service_outbox SET state = 'failed', last_error = 'expired',
                    locked_until = NULL, completed_at = ?
                 WHERE id = ? AND state = 'pending' AND expires_at <= ?",
            )
            .bind(&now_text)
            .bind(row.id.as_str())
            .bind(&now_text)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if result.rows_affected() > 0 {
                row.state = mttx_depot::services::ServiceOutboxState::Failed;
                row.last_error = Some("expired".to_owned());
                row.locked_until = None;
                row.completed_at = Some(now);
                expired.push(row);
            }
        }
        tx.commit().await.db(OP)?;
        Ok(expired)
    }

        async fn service_outbox_prune(&self, now: Timestamp) -> Result<u32, Error> {
        const OP: &str = "prune service outbox rows";
        let cutoffs = now.add_days(-30);
        let done_cutoff = now.add_days(-7);
        let result = mttx_sql::query(
            "DELETE FROM service_outbox
             WHERE (state = 'done' AND COALESCE(completed_at, created_at) <= ?)
                OR (state = 'failed' AND COALESCE(completed_at, created_at) <= ?)",
        )
        .bind(encode_ts(done_cutoff))
        .bind(encode_ts(cutoffs))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(u32::try_from(result.rows_affected()).unwrap_or(u32::MAX))
    }
}

    };
}
