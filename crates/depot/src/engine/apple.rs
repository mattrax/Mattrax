use super::*;

pub(super) fn apple_facts_with_metadata(
    record: &AppleDeviceRecord,
    operation: &'static str,
) -> Result<String, Error> {
    let mut value: serde_json::Value = if record.facts.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&record.facts).db(operation)?
    };
    let Some(object) = value.as_object_mut() else {
        return Err(data_error(
            operation,
            "Apple device facts must be a JSON object".to_owned(),
        ));
    };
    set_json_str(object, "product_name", record.product_name.as_deref());
    set_json_str(object, "os_version", record.os_version.as_deref());
    set_json_str(
        object,
        "model_identifier",
        record.model_identifier.as_deref(),
    );
    set_json_str(object, "build_version", record.build_version.as_deref());
    match record.supervised {
        Some(supervised) => {
            object.insert("supervised".to_owned(), serde_json::Value::Bool(supervised));
        }
        None => {
            object.remove("supervised");
        }
    }
    serde_json::to_string(&value).db(operation)
}

pub(super) fn encode_apple_platform_state(
    record: &AppleDeviceRecord,
    operation: &'static str,
) -> Result<String, Error> {
    ApplePlatformState {
        created_at: Some(record.created_at),
        topic: record.topic.clone(),
        push_token: record.push_token.clone(),
        push_magic: record.push_magic.clone(),
        unlock_token: record.unlock_token.clone(),
        bootstrap_token: record.bootstrap_token.clone(),
        unenrolled_at: record.unenrolled_at,
        last_woken_at: record.last_woken_at,
    }
    .encode(operation)
}

pub(super) fn apple_platform_state_of(record: &AppleDeviceRecord) -> ApplePlatformState {
    ApplePlatformState {
        created_at: Some(record.created_at),
        topic: record.topic.clone(),
        push_token: record.push_token.clone(),
        push_magic: record.push_magic.clone(),
        unlock_token: record.unlock_token.clone(),
        bootstrap_token: record.bootstrap_token.clone(),
        unenrolled_at: record.unenrolled_at,
        last_woken_at: record.last_woken_at,
    }
}

pub(super) fn apple_device_machine_state(
    record: &AppleDeviceRecord,
) -> Result<crate::machines::device::State, Error> {
    use crate::machines::device::{PlatformChannel, Resume, State};
    let data = apple_platform_state_of(record);
    match record.state {
        AppleDeviceState::Enrolling => Ok(State::Enrolling(data)),
        AppleDeviceState::Enrolled => Ok(State::Enrolled(PlatformChannel::Apple(data))),
        AppleDeviceState::Unenrolling => Ok(State::Unenrolling {
            data: PlatformChannel::Apple(data),
            resume: Resume::Enrolled,
        }),
        AppleDeviceState::Unenrolled => Ok(State::Unenrolled(PlatformChannel::Apple(data))),
        AppleDeviceState::Revoked => Ok(State::Revoked(PlatformChannel::Apple(data))),
    }
}

pub(super) fn apply_apple_machine_state(
    record: &mut AppleDeviceRecord,
    state: &crate::machines::device::State,
) -> Result<(), Error> {
    use crate::machines::device::State;
    record.state = match state {
        State::Enrolling(_) => AppleDeviceState::Enrolling,
        State::Enrolled(channel) if channel.as_apple().is_some() => AppleDeviceState::Enrolled,
        State::Unenrolling { data, .. } if data.as_apple().is_some() => {
            AppleDeviceState::Unenrolling
        }
        State::Unenrolled(channel) if channel.as_apple().is_some() => AppleDeviceState::Unenrolled,
        State::Revoked(channel) if channel.as_apple().is_some() => AppleDeviceState::Revoked,
        _ => {
            return Err(data_error(
                "step Apple device",
                "machine returned another platform".to_owned(),
            ));
        }
    };
    let data = state.apple().ok_or_else(|| {
        data_error(
            "step Apple device",
            "missing Apple platform state".to_owned(),
        )
    })?;
    record.topic = data.topic.clone();
    record.push_token = data.push_token.clone();
    record.push_magic = data.push_magic.clone();
    record.unlock_token = data.unlock_token.clone();
    record.bootstrap_token = data.bootstrap_token.clone();
    record.unenrolled_at = data.unenrolled_at;
    record.last_woken_at = data.last_woken_at;
    if let Some(created_at) = data.created_at {
        record.created_at = created_at;
    }
    Ok(())
}

pub(super) fn apple_command_machine_state(
    record: &AppleCommandRecord,
) -> Result<crate::machines::apple_command::State, Error> {
    use crate::machines::apple_command::{Outcome, State};
    let value = serde_json::from_str::<serde_json::Value>(&record.state_data)
        .unwrap_or_else(|_| serde_json::json!({}));
    match record.state {
        crate::AppleCommandStatus::Queued => Ok(State::Queued {
            not_now: value.get("outcome").and_then(|v| v.as_str()) == Some("not_now"),
        }),
        crate::AppleCommandStatus::Delivered => Ok(State::Delivered {
            at: record.delivered_at.unwrap_or(record.created_at),
        }),
        crate::AppleCommandStatus::Done => {
            let status = value
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("Acknowledged")
                .to_owned();
            let result = record.result.clone().or_else(|| {
                value
                    .get("result")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
            });
            let outcome = if value.get("outcome").and_then(|v| v.as_str()) == Some("acknowledged") {
                Outcome::Acknowledged { status, result }
            } else {
                Outcome::Failed { status, result }
            };
            Ok(State::Done {
                outcome,
                at: record.acknowledged_at.unwrap_or(record.created_at),
            })
        }
    }
}

pub(super) async fn write_apple_command_state<E>(
    executor: E,
    record: &AppleCommandRecord,
    state: &crate::machines::apple_command::State,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    use crate::machines::apple_command::State;
    let (delivered, acknowledged, result) = match state {
        State::Queued { .. } => (None, None, None),
        State::Delivered { at } => (Some(*at), None, None),
        State::Done { outcome, at } => match outcome {
            crate::machines::apple_command::Outcome::Acknowledged { result, .. }
            | crate::machines::apple_command::Outcome::Failed { result, .. } => {
                (None, Some(*at), result.as_deref())
            }
        },
    };
    let state_data = state.encode_data();
    let status = state.status().as_str();
    let updated = mttx_sql::query(
        "UPDATE apple_commands SET
            state = ?, state_data = ?, version = version + 1,
            delivered_at = COALESCE(?, delivered_at),
            acknowledged_at = COALESCE(?, acknowledged_at),
            result = COALESCE(?, result)
         WHERE tenant_id = ? AND id = ? AND version = ?",
    )
    .bind(status)
    .bind(state_data.as_str())
    .bind(delivered.map(Timestamp::to_sql_text))
    .bind(acknowledged.map(Timestamp::to_sql_text))
    .bind(result)
    .bind(record.tenant_id.as_str())
    .bind(record.id.as_str())
    .bind(record.version as i64)
    .execute(executor)
    .await
    .db(operation)?;
    if updated.rows_affected() == 0 {
        return Err(data_error(
            operation,
            format!("Apple command {} changed concurrently", record.id),
        ));
    }
    Ok(())
}

pub(super) fn apple_device_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<AppleDeviceRecord, Error> {
    match stored_device_from_row(row, operation)? {
        StoredDevice::Apple(device) => Ok(*device),
        StoredDevice::Android(_) => Err(data_error(
            operation,
            "expected an Apple device row".to_owned(),
        )),
    }
}

pub(super) async fn write_apple_device_cas<E>(
    executor: E,
    record: &AppleDeviceRecord,
    expected_version: u64,
    operation: &'static str,
) -> Result<u64, Error>
where
    E: mttx_sql::Executor,
{
    let facts = apple_facts_with_metadata(record, operation)?;
    let platform_state = encode_apple_platform_state(record, operation)?;
    let enrolled_user = encode_enrolled_user(record.enrolled_user.as_ref(), operation)?;
    let result = mttx_sql::query(
        "UPDATE devices SET
            state = ?, version = version + 1, manifest_token = ?, hardware_id = ?,
            serial_number = ?, name = ?, model = ?, certificate_id = ?, enrolled_user = ?,
            enrolled_at = ?, last_check_in_at = ?, facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'apple' AND version = ?",
    )
    .bind(record.state.as_str())
    .bind(record.manifest_token.as_ref().map(|token| token.as_hex()))
    .bind(record.udid.as_str())
    .bind(record.serial_number.as_deref())
    .bind(record.device_name.as_deref())
    .bind(record.model.as_deref())
    .bind(record.certificate_id.as_deref())
    .bind(enrolled_user.as_deref())
    .bind(
        record
            .enrolled_at
            .unwrap_or(record.created_at)
            .to_sql_text(),
    )
    .bind(record.last_check_in_at.map(Timestamp::to_sql_text))
    .bind(facts.as_str())
    .bind(platform_state.as_str())
    .bind(record.tenant_id.as_str())
    .bind(record.id.as_str())
    .bind(expected_version as i64)
    .execute(executor)
    .await
    .db(operation)?
    .rows_affected();
    Ok(result)
}

pub(super) async fn write_apple_device<E>(
    executor: E,
    record: &AppleDeviceRecord,
    bump_version: bool,
    expected_state: Option<&str>,
    operation: &'static str,
) -> Result<u64, Error>
where
    E: mttx_sql::Executor,
{
    let facts = apple_facts_with_metadata(record, operation)?;
    let platform_state = encode_apple_platform_state(record, operation)?;
    let enrolled_user = encode_enrolled_user(record.enrolled_user.as_ref(), operation)?;
    let bump = if bump_version { 1i64 } else { 0i64 };
    let sql = match expected_state {
        Some(_) => {
            "UPDATE devices SET
            state = ?, version = version + ?, manifest_token = ?, hardware_id = ?,
            serial_number = ?, name = ?, model = ?, certificate_id = ?, enrolled_user = ?,
            enrolled_at = ?, last_check_in_at = ?, facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'apple' AND state = ?"
        }
        None => {
            "UPDATE devices SET
            state = ?, version = version + ?, manifest_token = ?, hardware_id = ?,
            serial_number = ?, name = ?, model = ?, certificate_id = ?, enrolled_user = ?,
            enrolled_at = ?, last_check_in_at = ?, facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'apple'"
        }
    };
    let mut query = mttx_sql::query(sql)
        .bind(record.state.as_str())
        .bind(bump)
        .bind(record.manifest_token.as_ref().map(|token| token.as_hex()))
        .bind(record.udid.as_str())
        .bind(record.serial_number.as_deref())
        .bind(record.device_name.as_deref())
        .bind(record.model.as_deref())
        .bind(record.certificate_id.as_deref())
        .bind(enrolled_user.as_deref())
        .bind(
            record
                .enrolled_at
                .unwrap_or(record.created_at)
                .to_sql_text(),
        )
        .bind(record.last_check_in_at.map(Timestamp::to_sql_text))
        .bind(facts.as_str())
        .bind(platform_state.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.id.as_str());
    if let Some(expected_state) = expected_state {
        query = query.bind(expected_state);
    }
    Ok(query.execute(executor).await.db(operation)?.rows_affected())
}

pub(super) async fn insert_apple_device<E>(
    executor: E,
    record: &AppleDeviceRecord,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let facts = apple_facts_with_metadata(record, operation)?;
    let platform_state = encode_apple_platform_state(record, operation)?;
    let enrolled_user = encode_enrolled_user(record.enrolled_user.as_ref(), operation)?;
    mttx_sql::query(
        "INSERT INTO devices
            (tenant_id, id, platform, state, version, request_sequence, manifest_token,
             approval_id, mode, hardware_id, public_key_spki, serial_number, name, model,
             certificate_id, enrolled_user, enrolled_at, last_check_in_at, facts, platform_state)
         VALUES (?, ?, 'apple', ?, 0, NULL, ?, NULL, NULL, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(record.tenant_id.as_str())
    .bind(record.id.as_str())
    .bind(record.state.as_str())
    .bind(record.manifest_token.as_ref().map(|token| token.as_hex()))
    .bind(record.udid.as_str())
    .bind(record.serial_number.as_deref())
    .bind(record.device_name.as_deref())
    .bind(record.model.as_deref())
    .bind(record.certificate_id.as_deref())
    .bind(enrolled_user.as_deref())
    .bind(
        record
            .enrolled_at
            .unwrap_or(record.created_at)
            .to_sql_text(),
    )
    .bind(record.last_check_in_at.map(Timestamp::to_sql_text))
    .bind(facts.as_str())
    .bind(platform_state.as_str())
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

pub(super) fn apple_user_channel_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<AppleUserChannelRecord, Error> {
    let tenant_id = row_text(row, 0, operation)?;
    let device_id = row_text(row, 1, operation)?;
    let user_id = row_text(row, 2, operation)?;
    let user_short_name = row_opt_text(row, 3, operation)?;
    let user_long_name = row_opt_text(row, 4, operation)?;
    let topic = row_opt_text(row, 5, operation)?;
    let push_token: Option<Vec<u8>> = row.get(6).db(operation)?;
    let push_magic = row_opt_text(row, 7, operation)?;
    let configured: i64 = row.get(8).db(operation)?;
    let updated_at = row_text(row, 9, operation)?;
    let created_at = row_text(row, 10, operation)?;
    Ok(AppleUserChannelRecord {
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        device_id: device_id.to_owned(),
        user_id: user_id.to_owned(),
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

pub(super) fn apple_ca_from_row(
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

pub(super) fn apple_certificate_from_row(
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
        enrolled_user: decode_enrolled_user(row_opt_text(row, 11, operation)?, operation)?,
        udid: row_text(row, 9, operation)?.to_owned(),
        serial_number: row_text(row, 10, operation)?.to_owned(),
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

pub(super) fn apple_command_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<AppleCommandRecord, Error> {
    let id = row_text(row, 0, operation)?;
    let tenant_id = row_text(row, 1, operation)?;
    let device_id = row_text(row, 2, operation)?;
    let user_id = row_opt_text(row, 3, operation)?;
    let command_type = row_text(row, 4, operation)?;
    let payload = row_text(row, 5, operation)?;
    let state_text = row_text(row, 6, operation)?;
    let state = crate::AppleCommandStatus::parse(state_text).ok_or_else(|| {
        data_error(
            operation,
            format!("invalid Apple command state '{state_text}'"),
        )
    })?;
    let state_data = row_text(row, 7, operation)?;
    let version: i64 = row.get(8).db(operation)?;
    let device_action_id = row_opt_text(row, 9, operation)?;
    let created_at = row_text(row, 10, operation)?;
    let delivered_at = row_opt_text(row, 11, operation)?;
    let acknowledged_at = row_opt_text(row, 12, operation)?;
    let result = row_opt_text(row, 13, operation)?;
    Ok(AppleCommandRecord {
        id: id.to_owned(),
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        device_id: device_id.to_owned(),
        user_id: user_id.map(str::to_owned),
        command_type: command_type.to_owned(),
        payload: payload.to_owned(),
        state,
        state_data: state_data.to_owned(),
        version: u64::try_from(version).map_err(|_| {
            data_error(
                operation,
                format!("invalid Apple command version {version}"),
            )
        })?,
        device_action_id: device_action_id.map(str::to_owned),
        created_at: decode_ts(created_at, operation)?,
        delivered_at: opt_ts(delivered_at, operation)?,
        acknowledged_at: opt_ts(acknowledged_at, operation)?,
        result: result.map(str::to_owned),
    })
}

pub(super) fn apple_apns_request_from_row(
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

pub(super) async fn load_apple_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<AppleDeviceRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {APPLE_DEVICE_COLUMNS} FROM devices
         WHERE tenant_id = ? AND id = ? AND platform = 'apple'"
    );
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

pub(super) async fn load_apple_device_by_udid<E>(
    executor: E,
    tenant: &TenantId,
    udid: &str,
    operation: &'static str,
) -> Result<Option<AppleDeviceRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {APPLE_DEVICE_COLUMNS} FROM devices
         WHERE tenant_id = ? AND hardware_id = ? AND platform = 'apple'"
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

pub(super) async fn load_apple_user_channel<E>(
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

pub(super) async fn load_apple_certificate<E>(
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

pub(super) async fn load_apple_command<E>(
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

pub(super) async fn load_apple_apns_request<E>(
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

impl Depot {
    pub async fn apple_command_next(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleCommandRecord>, Error> {
        backend_apple_command_next(&self.pool, tenant, device_id, now).await
    }

    pub async fn apple_user_channel_upsert(
        &self,
        channel: NewAppleUserChannel,
    ) -> Result<AppleUserChannelRecord, Error> {
        backend_apple_user_channel_upsert(&self.pool, channel).await
    }

    pub async fn apple_device_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "get Apple device";
        load_apple_device(&self.pool, tenant, id, OP).await
    }

    pub async fn apple_device_get_by_certificate(
        &self,
        certificate_id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "get Apple device by certificate";
        let sql = format!(
            "SELECT {APPLE_DEVICE_COLUMNS} FROM devices
         WHERE platform = 'apple' AND certificate_id = ? LIMIT 1"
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

    pub async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> Result<AppleAuthenticateOutcome, Error> {
        const OP: &str = "authenticate Apple device";
        let lock = self.pool.dialect().lock();
        let mut tx = begin_tx(&self.pool, OP).await?;
        let tenant_sql = format!("SELECT 1 FROM tenants WHERE id = ?{lock}");
        mttx_sql::query_as::<(i64,)>(tenant_sql.as_str())
            .bind(input.tenant_id.as_str())
            .fetch_optional(&mut tx)
            .await
            .db(OP)?;
        let certificate =
            load_apple_certificate(&mut tx, &input.tenant_id, &input.certificate_id, OP)
                .await?
                .ok_or_else(|| data_error(OP, "certificate does not exist".to_owned()))?;
        let existing =
            load_apple_device_by_udid(&mut tx, &input.tenant_id, &input.udid, OP).await?;
        if let Some(bound) = &certificate.device_id
            && existing.as_ref().is_none_or(|device| &device.id != bound)
        {
            drop(tx);
            return Ok(AppleAuthenticateOutcome::CertificateBoundToAnotherDevice);
        }
        if let Some(existing) = &existing
            && existing.serial_number.is_some()
            && existing.serial_number != input.serial_number
        {
            drop(tx);
            return Ok(AppleAuthenticateOutcome::SerialNumberMismatch);
        }
        let already_active = existing
            .as_ref()
            .is_some_and(|device| device.state.is_active());
        if input.tenant_max_devices.is_some() {
            let counted = count_tenant_devices(&mut tx, &input.tenant_id, OP).await?;
            if !crate::admit(
                already_active,
                decode_u32(counted, OP)?,
                input.tenant_max_devices,
            ) {
                drop(tx);
                return Ok(AppleAuthenticateOutcome::DeviceLimitReached);
            }
        }
        let device_id = if let Some(mut record) = existing {
            let previous_version = record.version;
            let machine_state = apple_device_machine_state(&record)?;
            record.serial_number = input.serial_number.clone();
            record.device_name = input.device_name.clone();
            record.model = input.model.clone();
            record.model_identifier = input.model_identifier.clone();
            record.product_name = input.product_name.clone();
            record.os_version = input.os_version.clone();
            record.build_version = input.build_version.clone();
            record.certificate_id = Some(input.certificate_id.clone());
            record.facts = "{}".to_owned();
            record.manifest_token = None;
            record.supervised = None;
            record.enrolled_user = certificate.binding.enrolled_user.clone();
            record.last_check_in_at = Some(input.now);
            record.enrolled_at = Some(input.now);
            let apple = ApplePlatformState {
                created_at: Some(record.created_at),
                ..ApplePlatformState::default()
            };
            let cx = crate::machines::machine_cx(input.now);
            let transition = crate::machines::machine_run::<crate::machines::device::Device>(
                Some(&machine_state),
                crate::machines::device::Event::AuthenticateApple { apple },
                &cx,
            )
            .map_err(|_| data_error(OP, "Apple re-authentication was refused".to_owned()))?;
            let next = transition
                .to()
                .ok_or_else(|| data_error(OP, "re-authentication produced no state".to_owned()))?;
            apply_apple_machine_state(&mut record, next)?;
            let changed = write_apple_device_cas(&mut tx, &record, previous_version, OP).await?;
            if changed == 0 {
                drop(tx);
                return Err(data_error(
                    OP,
                    "Apple device changed concurrently".to_owned(),
                ));
            }
            record.id
        } else {
            let mut record = AppleDeviceRecord {
                id: input.new_device_id.clone(),
                tenant_id: input.tenant_id.clone(),
                udid: input.udid.clone(),
                serial_number: input.serial_number.clone(),
                device_name: input.device_name.clone(),
                model: input.model.clone(),
                model_identifier: input.model_identifier.clone(),
                product_name: input.product_name.clone(),
                os_version: input.os_version.clone(),
                build_version: input.build_version.clone(),
                supervised: None,
                enrolled_user: certificate.binding.enrolled_user.clone(),
                state: AppleDeviceState::Enrolling,
                certificate_id: Some(input.certificate_id.clone()),
                topic: None,
                push_token: None,
                push_magic: None,
                unlock_token: None,
                bootstrap_token: None,
                facts: "{}".to_owned(),
                manifest_token: None,
                last_check_in_at: Some(input.now),
                enrolled_at: Some(input.now),
                unenrolled_at: None,
                created_at: input.now,
                last_woken_at: None,
                version: 0,
            };
            let cx = crate::machines::machine_cx(input.now);
            let transition = crate::machines::machine_run::<crate::machines::device::Device>(
                None,
                crate::machines::device::Event::AuthenticateApple {
                    apple: ApplePlatformState {
                        created_at: Some(input.now),
                        ..ApplePlatformState::default()
                    },
                },
                &cx,
            )
            .map_err(|_| data_error(OP, "Apple authentication was refused".to_owned()))?;
            let next = transition
                .to()
                .ok_or_else(|| data_error(OP, "authentication produced no state".to_owned()))?;
            apply_apple_machine_state(&mut record, next)?;
            insert_apple_device(&mut tx, &record, OP).await?;
            input.new_device_id.clone()
        };
        mttx_sql::query(
            "UPDATE apple_issued_certificates SET device_id = ?
         WHERE tenant_id = ? AND id = ?",
        )
        .bind(&device_id)
        .bind(input.tenant_id.as_str())
        .bind(input.certificate_id.as_str())
        .execute(&mut tx)
        .await
        .db(OP)?;
        let record = load_apple_device(&mut tx, &input.tenant_id, &device_id, OP)
            .await?
            .ok_or_else(|| data_error(OP, "authenticated device disappeared".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(AppleAuthenticateOutcome::Authenticated(Box::new(record)))
    }

    pub async fn apple_device_token_update(
        &self,
        tenant: &TenantId,
        device_id: &str,
        input: AppleTokenUpdateInput,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "update Apple device token";
        let _ = input.awaiting_configuration;
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(None);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let was_enrolling = record.state == AppleDeviceState::Enrolling;
        let cx = crate::machines::machine_cx(input.now);
        let event = crate::machines::device::Event::TokenUpdate {
            at: input.now,
            topic: input.topic,
            token: input.token,
            push_magic: input.push_magic,
            unlock_token: input.unlock_token,
        };
        let transition = match crate::machines::machine_run::<crate::machines::device::Device>(
            Some(&machine_state),
            event,
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                drop(tx);
                return Ok(None);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "token update produced no state".to_owned()))?;
        apply_apple_machine_state(&mut record, next)?;
        if was_enrolling {
            record.enrolled_at = Some(input.now);
        }
        record.last_check_in_at = Some(input.now);
        let changed = write_apple_device_cas(&mut tx, &record, previous_version, OP).await?;
        if changed == 0 {
            drop(tx);
            return Err(data_error(
                OP,
                "Apple device changed concurrently".to_owned(),
            ));
        }
        let record = load_apple_device(&mut tx, tenant, device_id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    pub async fn apple_device_checkout(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "checkout Apple device";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(None);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let cx = crate::machines::machine_cx(now);
        let transition = match crate::machines::machine_run::<crate::machines::device::Device>(
            Some(&machine_state),
            crate::machines::device::Event::Checkout { at: now },
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                drop(tx);
                return Ok(None);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "checkout produced no state".to_owned()))?;
        apply_apple_machine_state(&mut record, next)?;
        record.last_check_in_at = Some(now);
        let changed = write_apple_device_cas(&mut tx, &record, previous_version, OP).await?;
        if changed == 0 {
            drop(tx);
            return Err(data_error(
                OP,
                "Apple device changed concurrently".to_owned(),
            ));
        }
        let record = load_apple_device(&mut tx, tenant, device_id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    pub async fn apple_device_set_bootstrap_token(
        &self,
        tenant: &TenantId,
        device_id: &str,
        token: Option<Vec<u8>>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple bootstrap token";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(false);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let cx = crate::machines::machine_cx(now);
        let transition = match crate::machines::machine_run::<crate::machines::device::Device>(
            Some(&machine_state),
            crate::machines::device::Event::SetBootstrapToken { token },
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                drop(tx);
                return Ok(false);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "bootstrap token update produced no state".to_owned()))?;
        apply_apple_machine_state(&mut record, next)?;
        record.last_check_in_at = Some(now);
        let changed = write_apple_device_cas(&mut tx, &record, previous_version, OP).await?;
        if changed == 0 {
            drop(tx);
            return Ok(false);
        }
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    pub async fn apple_device_set_facts(
        &self,
        tenant: &TenantId,
        device_id: &str,
        facts: &str,
        manifest_token: Option<&Sha256>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device facts";
        let incoming: serde_json::Value = serde_json::from_str(facts).db(OP)?;
        if !incoming.is_object() {
            return Err(data_error(
                OP,
                "Apple device facts must be a JSON object".to_owned(),
            ));
        }
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(false);
        };
        if let Some(value) = json_opt_str(&incoming, "product_name") {
            record.product_name = Some(value);
        }
        if let Some(value) = json_opt_str(&incoming, "os_version") {
            record.os_version = Some(value);
        }
        if let Some(value) = json_opt_str(&incoming, "model_identifier") {
            record.model_identifier = Some(value);
        }
        if let Some(value) = json_opt_str(&incoming, "build_version") {
            record.build_version = Some(value);
        }
        if let Some(value) = json_opt_bool(&incoming, "supervised") {
            record.supervised = Some(value);
        }
        if let Some(value) = json_opt_str(&incoming, "model") {
            record.model = Some(value);
        }
        if let Some(value) = json_opt_str(&incoming, "serial_number") {
            record.serial_number = Some(value);
        }
        record.facts = facts.to_owned();
        record.manifest_token = manifest_token.cloned();
        record.last_check_in_at = Some(now);
        write_apple_device(&mut tx, &record, true, None, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    pub async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device manifest";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(false);
        };
        record.manifest_token = Some(manifest_token.clone());
        record.last_check_in_at = Some(now);
        write_apple_device(&mut tx, &record, false, None, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    pub async fn apple_device_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<bool, Error> {
        const OP: &str = "clear Apple device push";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(false);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let cx = crate::machines::machine_cx(record.last_check_in_at.unwrap_or(record.created_at));
        let transition = match crate::machines::machine_run::<crate::machines::device::Device>(
            Some(&machine_state),
            crate::machines::device::Event::ClearPush,
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                drop(tx);
                return Ok(false);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "clearing push produced no state".to_owned()))?;
        apply_apple_machine_state(&mut record, next)?;
        let changed = write_apple_device_cas(&mut tx, &record, previous_version, OP).await?;
        if changed == 0 {
            drop(tx);
            return Ok(false);
        }
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    pub async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device supervised";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(false);
        };
        record.supervised = Some(supervised);
        record.last_check_in_at = Some(now);
        write_apple_device(&mut tx, &record, true, None, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    pub async fn apple_device_set_state(
        &self,
        tenant: &TenantId,
        device_id: &str,
        state: AppleDeviceState,
        now: Timestamp,
    ) -> Result<AppleDeviceStateUpdate, Error> {
        const OP: &str = "set Apple device state";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut existing) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(AppleDeviceStateUpdate::NotFound);
        };
        if existing.state == state && state == AppleDeviceState::Enrolling {
            drop(tx);
            return Ok(AppleDeviceStateUpdate::Updated(existing));
        }
        let event = match state {
            AppleDeviceState::Enrolling => {
                drop(tx);
                return Ok(AppleDeviceStateUpdate::InvalidTransition(existing));
            }
            AppleDeviceState::Unenrolling => crate::machines::device::Event::StartUnenroll,
            AppleDeviceState::Enrolled => crate::machines::device::Event::MarkEnrolled,
            AppleDeviceState::Unenrolled => crate::machines::device::Event::UnenrollCompleted,
            AppleDeviceState::Revoked => crate::machines::device::Event::Revoke,
        };
        let previous_version = existing.version;
        let machine_state = apple_device_machine_state(&existing)?;
        let cx = crate::machines::machine_cx(now);
        let transition = match crate::machines::machine_run::<crate::machines::device::Device>(
            Some(&machine_state),
            event,
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                drop(tx);
                return Ok(AppleDeviceStateUpdate::InvalidTransition(existing));
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "state update produced no state".to_owned()))?;
        apply_apple_machine_state(&mut existing, next)?;
        if state == AppleDeviceState::Unenrolled {
            existing.unenrolled_at = Some(now);
        }
        let updated = write_apple_device_cas(&mut tx, &existing, previous_version, OP).await?;
        if updated == 0 {
            drop(tx);
            let fresh = load_apple_device(&self.pool, tenant, device_id, OP).await?;
            return Ok(match fresh {
                None => AppleDeviceStateUpdate::NotFound,
                Some(record) if record.state == state => AppleDeviceStateUpdate::Updated(record),
                Some(record) => AppleDeviceStateUpdate::InvalidTransition(record),
            });
        }
        let record = load_apple_device(&mut tx, tenant, device_id, OP)
            .await?
            .ok_or_else(|| data_error(OP, "Apple device disappeared".to_owned()))?;
        tx.commit().await.db(OP)?;
        Ok(AppleDeviceStateUpdate::Updated(record))
    }

    /// Record that a push reached APNs, so the sweep waits before pushing again.
    pub async fn apple_device_mark_woken(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        const OP: &str = "mark Apple device woken";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut tx, tenant, device_id, OP).await? else {
            drop(tx);
            return Ok(None);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let cx = crate::machines::machine_cx(now);
        let transition = match crate::machines::machine_run::<crate::machines::device::Device>(
            Some(&machine_state),
            crate::machines::device::Event::Woken { at: now },
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                drop(tx);
                return Ok(Some(record));
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "marking woken produced no state".to_owned()))?;
        apply_apple_machine_state(&mut record, next)?;
        let changed = write_apple_device_cas(&mut tx, &record, previous_version, OP).await?;
        if changed == 0 {
            drop(tx);
            return Err(data_error(
                OP,
                "Apple device changed concurrently".to_owned(),
            ));
        }
        let record = load_apple_device(&mut tx, tenant, device_id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(record)
    }

    /// Apple devices with a due action or unenroll whose last push is older than cutoff.
    pub async fn apple_push_due(
        &self,
        now: Timestamp,
        cutoff: Timestamp,
        limit: u32,
    ) -> Result<Vec<(TenantId, AppleDeviceRecord)>, Error> {
        const OP: &str = "list due Apple pushes";
        let _ = now;
        let sql = format!(
            "SELECT {DEVICE_COLUMNS} FROM devices d
             WHERE d.platform = 'apple'
               AND d.state IN ('enrolling', 'enrolled', 'unenrolling')
               AND (
                 d.state = 'unenrolling'
                 OR EXISTS (
                   SELECT 1 FROM device_actions a
                   WHERE a.tenant_id = d.tenant_id AND a.device_id = d.id
                     AND a.state IN ('queued', 'delivered')
                 )
               )
             ORDER BY d.tenant_id, d.id"
        );
        let rows = mttx_sql::query(sql.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        let mut due = Vec::new();
        for row in &rows {
            let device = apple_device_from_row(row, OP)?;
            if device.push_token.is_none() || device.push_magic.is_none() {
                continue;
            }
            if device.last_woken_at.is_some_and(|at| at > cutoff) {
                continue;
            }
            due.push((device.tenant_id.clone(), device));
            if due.len() >= usize::try_from(limit).unwrap_or(usize::MAX) {
                break;
            }
        }
        Ok(due)
    }

    pub async fn apple_user_channel_list(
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

    pub async fn apple_user_channel_clear_push(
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

    pub async fn apple_ca_current(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<AppleCaRecord>, Error> {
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

    pub async fn apple_ca_history(&self, tenant: &TenantId) -> Result<Vec<AppleCaRecord>, Error> {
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
        rows.iter().map(|row| apple_ca_from_row(row, OP)).collect()
    }

    pub async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord, Error> {
        const OP: &str = "add Apple CA";
        let mut tx = begin_tx(&self.pool, OP).await?;
        mttx_sql::query(
            "UPDATE apple_ca SET is_current = 0, retired_at = COALESCE(retired_at, ?)
         WHERE tenant_id = ? AND is_current = 1",
        )
        .bind(ca.created_at.to_sql_text())
        .bind(ca.tenant_id.as_str())
        .execute(&mut tx)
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
        .bind(ca.created_at.to_sql_text())
        .bind(ca.not_after.to_sql_text())
        .execute(&mut tx)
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

    pub async fn apple_certificate_create(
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
             issued_at, expires_at, revoked_at, udid, serial_number, enrolled_user)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?)",
        )
        .bind(record.id.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.device_id.as_deref())
        .bind(record.serial.as_str())
        .bind(record.issuer_id.as_str())
        .bind(record.certificate_chain_pem.as_str())
        .bind(record.issued_at.to_sql_text())
        .bind(record.expires_at.to_sql_text())
        .bind(record.binding.udid.as_str())
        .bind(record.binding.serial_number.as_str())
        .bind(encode_enrolled_user(record.binding.enrolled_user.as_ref(), OP)?.as_deref())
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(record)
    }

    pub async fn apple_certificate_find_by_serial(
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

    pub async fn apple_certificate_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        const OP: &str = "get Apple certificate";
        load_apple_certificate(&self.pool, tenant, id, OP).await
    }

    pub async fn apple_certificate_revoke_for_device(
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
        .bind(now.to_sql_text())
        .bind(tenant.as_str())
        .bind(device_id)
        .execute(&self.pool)
        .await
        .db(OP)?;
        decode_u32(result.rows_affected() as i64, OP)
    }

    pub async fn apple_command_queue(
        &self,
        command: NewAppleCommand,
    ) -> Result<AppleCommandRecord, Error> {
        const OP: &str = "queue Apple command";
        let linked: Option<(i64,)> = mttx_sql::query_as(
            "SELECT 1 FROM device_actions WHERE tenant_id = ? AND device_id = ? AND id = ?",
        )
        .bind(command.tenant_id.as_str())
        .bind(command.device_id.as_str())
        .bind(command.id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        let device_action_id = linked.map(|_| command.id.clone());
        let cx = crate::machines::machine_cx(command.created_at);
        let created = crate::machines::machine_run::<crate::machines::apple_command::AppleCommand>(
            None,
            crate::machines::apple_command::Event::Create,
            &cx,
        )
        .map_err(|_| data_error(OP, "Apple command creation was refused".to_owned()))?;
        let created_state = created
            .to()
            .ok_or_else(|| data_error(OP, "Apple command creation produced no state".to_owned()))?;
        let record = AppleCommandRecord {
            id: command.id,
            tenant_id: command.tenant_id,
            device_id: command.device_id,
            user_id: command.user_id,
            command_type: command.command_type,
            payload: command.payload,
            state: created_state.status(),
            state_data: created_state.encode_data(),
            version: 0,
            device_action_id,
            created_at: command.created_at,
            delivered_at: None,
            acknowledged_at: None,
            result: None,
        };
        mttx_sql::query(
            "INSERT INTO apple_commands
            (id, tenant_id, device_id, user_id, command_type, payload, state, state_data,
             version, device_action_id, created_at, delivered_at, acknowledged_at, result)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL)",
        )
        .bind(record.id.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.device_id.as_str())
        .bind(record.user_id.as_deref())
        .bind(record.command_type.as_str())
        .bind(record.payload.as_str())
        .bind(record.state.as_str())
        .bind(record.state_data.as_str())
        .bind(record.version as i64)
        .bind(record.device_action_id.as_deref())
        .bind(record.created_at.to_sql_text())
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(record)
    }

    pub async fn apple_command_complete(
        &self,
        tenant: &TenantId,
        command_id: &str,
        status: &str,
        result: Option<&str>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "complete Apple command";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(command) = load_apple_command(&mut tx, tenant, command_id, OP).await? else {
            drop(tx);
            return Ok(false);
        };
        let state = apple_command_machine_state(&command)?;
        let acknowledged = status.eq_ignore_ascii_case("acknowledged");
        let not_now = status.eq_ignore_ascii_case("notnow");
        let event = crate::machines::apple_command::Event::Complete {
            status: status.to_owned(),
            result: result.map(str::to_owned),
            acknowledged,
            not_now,
            at: now,
        };
        let cx = crate::machines::machine_cx(now);
        let transition = match crate::machines::machine_run::<
            crate::machines::apple_command::AppleCommand,
        >(Some(&state), event, &cx)
        {
            Ok(transition) => transition,
            Err(_) => {
                drop(tx);
                return Ok(false);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "Apple command completion produced no state".to_owned()))?
            .clone();
        write_apple_command_state(&mut tx, &command, &next, OP).await?;
        if !not_now {
            let action_id = command
                .device_action_id
                .as_deref()
                .unwrap_or(command.id.as_str());
            if let Some(action) =
                load_device_action(&mut tx, tenant, &command.device_id, action_id, OP).await?
                && !action.state.is_terminal()
            {
                let action_event = if acknowledged {
                    crate::machines::device_action::Event::Acknowledged {
                        outcome: CommandOutcome::Completed,
                        detail: None,
                        at: now,
                    }
                } else {
                    crate::machines::device_action::Event::Acknowledged {
                        outcome: CommandOutcome::Failed,
                        detail: Some(result.unwrap_or(status).to_owned()),
                        at: now,
                    }
                };
                if let Some(action_transition) = step_device_action(&action, action_event, now)? {
                    let action_next = action_transition
                        .to()
                        .ok_or_else(|| {
                            data_error(OP, "Apple action completion produced no state".to_owned())
                        })?
                        .clone();
                    write_device_action_state(&mut tx, &action, &action_next, OP).await?;
                }
            }
        }
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    pub async fn apple_command_list(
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

    pub async fn apple_apns_request_create(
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
            state: "signed".to_owned(),
            plist: request.plist,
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
            (id, tenant_id, apple_id, encrypted_key, csr_der, state, plist, created_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(record.id.as_str())
    .bind(record.tenant_id.as_str())
    .bind(record.apple_id.as_str())
    .bind(record.encrypted_key.as_str())
    .bind(record.csr_der.as_deref())
    .bind(record.state.as_str())
    .bind(record.plist.as_deref())
    .bind(created_by)
    .bind(record.created_at.to_sql_text())
    .bind(record.updated_at.to_sql_text())
    .execute(&self.pool)
    .await
    .db(OP)?;
        Ok(record)
    }

    pub async fn apple_apns_request_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleApnsRequestRecord>, Error> {
        const OP: &str = "get Apple APNs request";
        load_apple_apns_request(&self.pool, tenant, id, OP).await
    }

    pub async fn apple_apns_request_list(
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

    /// Attach a validated certificate to a request and mark it imported.
    pub async fn apple_apns_request_complete(
        &self,
        tenant: &TenantId,
        id: &str,
        import: AppleApnsImport,
    ) -> Result<bool, Error> {
        const OP: &str = "complete Apple APNs request";
        let imported_by = serde_json::to_string(&import.imported_by).db(OP)?;
        let now_text = import.imported_at.to_sql_text();
        let result = mttx_sql::query(
            "UPDATE apple_apns_requests SET
            state = 'imported', certificate_pem = ?, topic = ?, fingerprint = ?,
            not_before = ?, not_after = ?, imported_by = ?, completed_at = ?, updated_at = ?
         WHERE tenant_id = ? AND id = ?",
        )
        .bind(import.certificate_pem.as_str())
        .bind(import.topic.as_str())
        .bind(import.fingerprint.as_str())
        .bind(import.not_before.to_sql_text())
        .bind(import.not_after.to_sql_text())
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

pub(super) async fn backend_apple_command_next(
    pool: &Pool,
    tenant: &TenantId,
    device_id: &str,
    now: Timestamp,
) -> Result<Option<AppleCommandRecord>, Error> {
    const OP: &str = "take next Apple command";
    let mut tx = pool.begin().await.db(OP)?;
    let sql = format!(
        "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands
         WHERE tenant_id = ? AND device_id = ? AND user_id IS NULL AND state = 'queued'
         ORDER BY created_at ASC, id ASC LIMIT 1{}",
        pool.dialect().lock()
    );
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(device_id)
        .fetch_optional(&mut tx)
        .await
        .db(OP)?;
    let Some(command) = row
        .as_ref()
        .map(|row| apple_command_from_row(row, OP))
        .transpose()?
    else {
        drop(tx);
        return Ok(None);
    };
    let state = apple_command_machine_state(&command)?;
    let cx = crate::machines::machine_cx(now);
    let transition =
        match crate::machines::machine_run::<crate::machines::apple_command::AppleCommand>(
            Some(&state),
            crate::machines::apple_command::Event::Deliver { at: now },
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                drop(tx);
                return Ok(None);
            }
        };
    let next = transition
        .to()
        .ok_or_else(|| data_error(OP, "Apple command delivery produced no state".to_owned()))?
        .clone();
    write_apple_command_state(&mut tx, &command, &next, OP).await?;
    let action_id = command
        .device_action_id
        .as_deref()
        .unwrap_or(command.id.as_str());
    if let Some(action) =
        load_device_action(&mut tx, tenant, &command.device_id, action_id, OP).await?
        && !action.state.is_terminal()
    {
        let event = crate::machines::device_action::Event::Delivered { at: now };
        if let Some(action_transition) = step_device_action(&action, event, now)? {
            let action_next = action_transition
                .to()
                .ok_or_else(|| {
                    data_error(OP, "device action delivery produced no state".to_owned())
                })?
                .clone();
            write_device_action_state(&mut tx, &action, &action_next, OP).await?;
        }
    }
    let record = load_apple_command(&mut tx, tenant, &command.id, OP).await?;
    tx.commit().await.db(OP)?;
    Ok(record)
}

pub(super) async fn backend_apple_user_channel_upsert(
    pool: &Pool,
    channel: NewAppleUserChannel,
) -> Result<AppleUserChannelRecord, Error> {
    const OP: &str = "upsert Apple user channel";
    let sql = format!(
        "INSERT INTO apple_user_channels
            (tenant_id, device_id, user_id, user_short_name,
             user_long_name, topic, push_token, push_magic, configured, updated_at,
             created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?){}",
        pool.dialect().upsert(
            "tenant_id, device_id, user_id",
            &[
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
    let mut tx = pool.begin().await.db(OP)?;
    mttx_sql::query(sql.as_str())
        .bind(channel.tenant_id.as_str())
        .bind(channel.device_id.as_str())
        .bind(channel.user_id.as_str())
        .bind(channel.user_short_name.as_deref())
        .bind(channel.user_long_name.as_deref())
        .bind(channel.topic.as_deref())
        .bind(channel.push_token.as_deref())
        .bind(channel.push_magic.as_deref())
        .bind(bool_int(channel.configured))
        .bind(channel.now.to_sql_text())
        .bind(channel.now.to_sql_text())
        .execute(&mut tx)
        .await
        .db(OP)?;
    let record = load_apple_user_channel(
        &mut tx,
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
