use super::*;

pub(super) fn apple_facts_with_metadata(record: &AppleDeviceRecord) -> Result<String, Error> {
    let mut value: serde_json::Value = if record.facts.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&record.facts)?
    };
    let Some(object) = value.as_object_mut() else {
        return Err(Error::data(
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
    Ok(serde_json::to_string(&value)?)
}

pub(super) fn encode_apple_platform_state(record: &AppleDeviceRecord) -> Result<String, Error> {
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
    .encode()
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
            return Err(Error::data("machine returned another platform"));
        }
    };
    let data = state
        .apple()
        .ok_or_else(|| Error::data("missing Apple platform state"))?;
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
    .await?;
    if updated.rows_affected() == 0 {
        return Err(Error::data(format!(
            "Apple command {} changed concurrently",
            record.id
        )));
    }
    Ok(())
}

pub(super) fn apple_device_from_row(row: &mttx_sql::Row) -> Result<AppleDeviceRecord, Error> {
    match stored_device_from_row(row)? {
        StoredDevice::Apple(device) => Ok(*device),
        StoredDevice::Android(_) => Err(Error::data("expected an Apple device row")),
    }
}

pub(super) async fn write_apple_device_cas<E>(
    executor: E,
    record: &AppleDeviceRecord,
    expected_version: u64,
) -> Result<u64, Error>
where
    E: mttx_sql::Executor,
{
    let facts = apple_facts_with_metadata(record)?;
    let platform_state = encode_apple_platform_state(record)?;
    let enrolled_user = encode_enrolled_user(record.enrolled_user.as_ref())?;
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
    .await?
    .rows_affected();
    Ok(result)
}

pub(super) async fn write_apple_device<E>(
    executor: E,
    record: &AppleDeviceRecord,
    bump_version: bool,
    expected_state: Option<&str>,
) -> Result<u64, Error>
where
    E: mttx_sql::Executor,
{
    let facts = apple_facts_with_metadata(record)?;
    let platform_state = encode_apple_platform_state(record)?;
    let enrolled_user = encode_enrolled_user(record.enrolled_user.as_ref())?;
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
    Ok(query.execute(executor).await?.rows_affected())
}

pub(super) async fn insert_apple_device<E>(
    executor: E,
    record: &AppleDeviceRecord,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let facts = apple_facts_with_metadata(record)?;
    let platform_state = encode_apple_platform_state(record)?;
    let enrolled_user = encode_enrolled_user(record.enrolled_user.as_ref())?;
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
    .await?;
    Ok(())
}

pub(super) fn apple_user_channel_from_row(
    row: &mttx_sql::Row,
) -> Result<AppleUserChannelRecord, Error> {
    let tenant_id = row_text(row, 0)?;
    let device_id = row_text(row, 1)?;
    let user_id = row_text(row, 2)?;
    let user_short_name = row_opt_text(row, 3)?;
    let user_long_name = row_opt_text(row, 4)?;
    let topic = row_opt_text(row, 5)?;
    let push_token: Option<Vec<u8>> = row.get(6)?;
    let push_magic = row_opt_text(row, 7)?;
    let configured: i64 = row.get(8)?;
    let updated_at = row_text(row, 9)?;
    let created_at = row_text(row, 10)?;
    Ok(AppleUserChannelRecord {
        tenant_id: TenantId::parse(tenant_id)?,
        device_id: device_id.to_owned(),
        user_id: user_id.to_owned(),
        user_short_name: user_short_name.map(str::to_owned),
        user_long_name: user_long_name.map(str::to_owned),
        topic: topic.map(str::to_owned),
        push_token,
        push_magic: push_magic.map(str::to_owned),
        configured: configured != 0,
        updated_at: decode_ts(updated_at)?,
        created_at: decode_ts(created_at)?,
    })
}

pub(super) fn apple_ca_from_row(row: &mttx_sql::Row) -> Result<AppleCaRecord, Error> {
    let tenant_id = row_text(row, 0)?;
    let issuer_id = row_text(row, 1)?;
    let generation: i64 = row.get(2)?;
    let cert_pem = row_text(row, 3)?;
    let key_storage_key = row_text(row, 4)?;
    let created_at = row_text(row, 5)?;
    let not_after = row_text(row, 6)?;
    let retired_at = row_opt_text(row, 7)?;
    let is_current: i64 = row.get(8)?;
    Ok(AppleCaRecord {
        tenant_id: TenantId::parse(tenant_id)?,
        issuer_id: issuer_id.to_owned(),
        generation: decode_u32(generation)?,
        cert_pem: cert_pem.to_owned(),
        key_storage_key: key_storage_key.to_owned(),
        created_at: decode_ts(created_at)?,
        not_after: decode_ts(not_after)?,
        retired_at: opt_ts(retired_at)?,
        is_current: is_current != 0,
    })
}

pub(super) fn apple_certificate_from_row(
    row: &mttx_sql::Row,
) -> Result<AppleIssuedCertificateRecord, Error> {
    let id = row_text(row, 0)?;
    let tenant_id = row_text(row, 1)?;
    let device_id = row_opt_text(row, 2)?;
    let serial = row_text(row, 3)?;
    let issuer_id = row_text(row, 4)?;
    let certificate_chain_pem = row_text(row, 5)?;
    let issued_at = row_text(row, 6)?;
    let expires_at = row_text(row, 7)?;
    let revoked_at = row_opt_text(row, 8)?;
    let binding = AppleCertificateBinding {
        enrolled_user: decode_enrolled_user(row_opt_text(row, 11)?)?,
        udid: row_text(row, 9)?.to_owned(),
        serial_number: row_text(row, 10)?.to_owned(),
    };
    Ok(AppleIssuedCertificateRecord {
        id: id.to_owned(),
        tenant_id: TenantId::parse(tenant_id)?,
        device_id: device_id.map(str::to_owned),
        serial: serial.to_owned(),
        issuer_id: issuer_id.to_owned(),
        certificate_chain_pem: certificate_chain_pem.to_owned(),
        issued_at: decode_ts(issued_at)?,
        expires_at: decode_ts(expires_at)?,
        revoked_at: opt_ts(revoked_at)?,
        binding,
    })
}

pub(super) fn apple_command_from_row(row: &mttx_sql::Row) -> Result<AppleCommandRecord, Error> {
    let id = row_text(row, 0)?;
    let tenant_id = row_text(row, 1)?;
    let device_id = row_text(row, 2)?;
    let user_id = row_opt_text(row, 3)?;
    let command_type = row_text(row, 4)?;
    let payload = row_text(row, 5)?;
    let state_text = row_text(row, 6)?;
    let state = crate::AppleCommandStatus::parse(state_text)
        .ok_or_else(|| Error::data(format!("invalid Apple command state '{state_text}'")))?;
    let state_data = row_text(row, 7)?;
    let version: i64 = row.get(8)?;
    let device_action_id = row_opt_text(row, 9)?;
    let created_at = row_text(row, 10)?;
    let delivered_at = row_opt_text(row, 11)?;
    let acknowledged_at = row_opt_text(row, 12)?;
    let result = row_opt_text(row, 13)?;
    Ok(AppleCommandRecord {
        id: id.to_owned(),
        tenant_id: TenantId::parse(tenant_id)?,
        device_id: device_id.to_owned(),
        user_id: user_id.map(str::to_owned),
        command_type: command_type.to_owned(),
        payload: payload.to_owned(),
        state,
        state_data: state_data.to_owned(),
        version: u64::try_from(version)
            .map_err(|_| Error::data(format!("invalid Apple command version {version}")))?,
        device_action_id: device_action_id.map(str::to_owned),
        created_at: decode_ts(created_at)?,
        delivered_at: opt_ts(delivered_at)?,
        acknowledged_at: opt_ts(acknowledged_at)?,
        result: result.map(str::to_owned),
    })
}

pub(super) fn apple_apns_request_from_row(
    row: &mttx_sql::Row,
) -> Result<AppleApnsRequestRecord, Error> {
    let opt_text = |index| -> Result<Option<String>, Error> {
        Ok(row_opt_text(row, index)?.map(str::to_owned))
    };
    let csr_der: Option<Vec<u8>> = row.get(4)?;
    let plist: Option<Vec<u8>> = row.get(6)?;
    Ok(AppleApnsRequestRecord {
        id: row_text(row, 0)?.to_owned(),
        tenant_id: TenantId::parse(row_text(row, 1)?)?,
        apple_id: row_text(row, 2)?.to_owned(),
        encrypted_key: row_text(row, 3)?.to_owned(),
        csr_der,
        state: row_text(row, 5)?.to_owned(),
        plist,
        certificate_pem: opt_text(7)?,
        topic: opt_text(8)?,
        fingerprint: opt_text(9)?,
        not_before: opt_ts(row_opt_text(row, 10)?)?,
        not_after: opt_ts(row_opt_text(row, 11)?)?,
        created_by: decode_actor(row_text(row, 12)?)?,
        imported_by: row_opt_text(row, 13)?.map(decode_actor).transpose()?,
        created_at: decode_ts(row_text(row, 14)?)?,
        updated_at: decode_ts(row_text(row, 15)?)?,
        completed_at: opt_ts(row_opt_text(row, 16)?)?,
    })
}

pub(super) async fn load_apple_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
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
        .await?;
    row.as_ref().map(apple_device_from_row).transpose()
}

pub(super) async fn load_apple_device_by_udid<E>(
    executor: E,
    tenant: &TenantId,
    udid: &str,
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
        .await?;
    row.as_ref().map(apple_device_from_row).transpose()
}

pub(super) async fn load_apple_user_channel<E>(
    executor: E,
    tenant: &TenantId,
    device_id: &str,
    user_id: &str,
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
        .await?;
    row.as_ref().map(apple_user_channel_from_row).transpose()
}

pub(super) async fn load_apple_certificate<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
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
        .await?;
    row.as_ref().map(apple_certificate_from_row).transpose()
}

pub(super) async fn load_apple_command<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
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
        .await?;
    row.as_ref().map(apple_command_from_row).transpose()
}

pub(super) async fn load_apple_apns_request<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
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
        .await?;
    row.as_ref().map(apple_apns_request_from_row).transpose()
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
        op("get Apple device", async {
            load_apple_device(&self.pool, tenant, id).await
        })
        .await
    }

    pub async fn apple_device_get_by_certificate(
        &self,
        certificate_id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        op("get Apple device by certificate", async {
            let sql = format!(
                "SELECT {APPLE_DEVICE_COLUMNS} FROM devices
         WHERE platform = 'apple' AND certificate_id = ? LIMIT 1"
            );
            let row = mttx_sql::query(sql.as_str())
                .bind(certificate_id)
                .fetch_optional(&self.pool)
                .await?;
            row.as_ref().map(apple_device_from_row).transpose()
        })
        .await
    }

    pub async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> Result<AppleAuthenticateOutcome, Error> {
        op("authenticate Apple device", async {
            let lock = self.pool.dialect().lock();
            let mut tx = begin_tx(&self.pool).await?;
            let tenant_sql = format!("SELECT 1 FROM tenants WHERE id = ?{lock}");
            mttx_sql::query_as::<(i64,)>(tenant_sql.as_str())
                .bind(input.tenant_id.as_str())
                .fetch_optional(&mut tx)
                .await?;
            let certificate =
                load_apple_certificate(&mut tx, &input.tenant_id, &input.certificate_id)
                    .await?
                    .ok_or_else(|| Error::data("certificate does not exist"))?;
            let existing =
                load_apple_device_by_udid(&mut tx, &input.tenant_id, &input.udid).await?;
            if let Some(bound) = &certificate.device_id
                && existing.as_ref().is_none_or(|device| &device.id != bound)
            {
                return Ok(AppleAuthenticateOutcome::CertificateBoundToAnotherDevice);
            }
            if let Some(existing) = &existing
                && existing.serial_number.is_some()
                && existing.serial_number != input.serial_number
            {
                return Ok(AppleAuthenticateOutcome::SerialNumberMismatch);
            }
            let already_active = existing
                .as_ref()
                .is_some_and(|device| device.state.is_active());
            if input.tenant_max_devices.is_some() {
                let counted = count_tenant_devices(&mut tx, &input.tenant_id).await?;
                if !crate::admit(
                    already_active,
                    decode_u32(counted)?,
                    input.tenant_max_devices,
                ) {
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
                .map_err(|_| Error::data("Apple re-authentication was refused"))?;
                let next = transition
                    .to()
                    .ok_or_else(|| Error::data("re-authentication produced no state"))?;
                apply_apple_machine_state(&mut record, next)?;
                let changed = write_apple_device_cas(&mut tx, &record, previous_version).await?;
                if changed == 0 {
                    return Err(Error::data("Apple device changed concurrently"));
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
                .map_err(|_| Error::data("Apple authentication was refused"))?;
                let next = transition
                    .to()
                    .ok_or_else(|| Error::data("authentication produced no state"))?;
                apply_apple_machine_state(&mut record, next)?;
                insert_apple_device(&mut tx, &record).await?;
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
            .await?;
            let record = load_apple_device(&mut tx, &input.tenant_id, &device_id)
                .await?
                .ok_or_else(|| Error::data("authenticated device disappeared"))?;
            tx.commit().await?;
            Ok(AppleAuthenticateOutcome::Authenticated(Box::new(record)))
        })
        .await
    }

    pub async fn apple_device_token_update(
        &self,
        tenant: &TenantId,
        device_id: &str,
        input: AppleTokenUpdateInput,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        op("update Apple device token", async {
            let _ = input.awaiting_configuration;
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut record) = load_apple_device(&mut tx, tenant, device_id).await? else {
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
                    return Ok(None);
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("token update produced no state"))?;
            apply_apple_machine_state(&mut record, next)?;
            if was_enrolling {
                record.enrolled_at = Some(input.now);
            }
            record.last_check_in_at = Some(input.now);
            let changed = write_apple_device_cas(&mut tx, &record, previous_version).await?;
            if changed == 0 {
                return Err(Error::data("Apple device changed concurrently"));
            }
            let record = load_apple_device(&mut tx, tenant, device_id).await?;
            tx.commit().await?;
            Ok(record)
        })
        .await
    }

    pub async fn apple_device_checkout(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        op("checkout Apple device", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut record) = load_apple_device(&mut tx, tenant, device_id).await? else {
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
                    return Ok(None);
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("checkout produced no state"))?;
            apply_apple_machine_state(&mut record, next)?;
            record.last_check_in_at = Some(now);
            let changed = write_apple_device_cas(&mut tx, &record, previous_version).await?;
            if changed == 0 {
                return Err(Error::data("Apple device changed concurrently"));
            }
            let record = load_apple_device(&mut tx, tenant, device_id).await?;
            tx.commit().await?;
            Ok(record)
        })
        .await
    }

    pub async fn apple_device_set_bootstrap_token(
        &self,
        tenant: &TenantId,
        device_id: &str,
        token: Option<Vec<u8>>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("set Apple bootstrap token", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut record) = load_apple_device(&mut tx, tenant, device_id).await? else {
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
                    return Ok(false);
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("bootstrap token update produced no state"))?;
            apply_apple_machine_state(&mut record, next)?;
            record.last_check_in_at = Some(now);
            let changed = write_apple_device_cas(&mut tx, &record, previous_version).await?;
            if changed == 0 {
                return Ok(false);
            }
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    pub async fn apple_device_set_facts(
        &self,
        tenant: &TenantId,
        device_id: &str,
        facts: &str,
        manifest_token: Option<&Sha256>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("set Apple device facts", async {
            let incoming: serde_json::Value = serde_json::from_str(facts)?;
            if !incoming.is_object() {
                return Err(Error::data(
                    "Apple device facts must be a JSON object".to_owned(),
                ));
            }
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut record) = load_apple_device(&mut tx, tenant, device_id).await? else {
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
            write_apple_device(&mut tx, &record, true, None).await?;
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    pub async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("set Apple device manifest", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut record) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(false);
            };
            record.manifest_token = Some(manifest_token.clone());
            record.last_check_in_at = Some(now);
            write_apple_device(&mut tx, &record, false, None).await?;
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    pub async fn apple_device_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<bool, Error> {
        op("clear Apple device push", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut record) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(false);
            };
            let previous_version = record.version;
            let machine_state = apple_device_machine_state(&record)?;
            let cx =
                crate::machines::machine_cx(record.last_check_in_at.unwrap_or(record.created_at));
            let transition = match crate::machines::machine_run::<crate::machines::device::Device>(
                Some(&machine_state),
                crate::machines::device::Event::ClearPush,
                &cx,
            ) {
                Ok(transition) => transition,
                Err(_) => {
                    return Ok(false);
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("clearing push produced no state"))?;
            apply_apple_machine_state(&mut record, next)?;
            let changed = write_apple_device_cas(&mut tx, &record, previous_version).await?;
            if changed == 0 {
                return Ok(false);
            }
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    pub async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("set Apple device supervised", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut record) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(false);
            };
            record.supervised = Some(supervised);
            record.last_check_in_at = Some(now);
            write_apple_device(&mut tx, &record, true, None).await?;
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    pub async fn apple_device_set_state(
        &self,
        tenant: &TenantId,
        device_id: &str,
        state: AppleDeviceState,
        now: Timestamp,
    ) -> Result<AppleDeviceStateUpdate, Error> {
        op("set Apple device state", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut existing) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(AppleDeviceStateUpdate::NotFound);
            };
            if existing.state == state && state == AppleDeviceState::Enrolling {
                return Ok(AppleDeviceStateUpdate::Updated(existing));
            }
            let event = match state {
                AppleDeviceState::Enrolling => {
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
                    return Ok(AppleDeviceStateUpdate::InvalidTransition(existing));
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("state update produced no state"))?;
            apply_apple_machine_state(&mut existing, next)?;
            if state == AppleDeviceState::Unenrolled {
                existing.unenrolled_at = Some(now);
            }
            let updated = write_apple_device_cas(&mut tx, &existing, previous_version).await?;
            if updated == 0 {
                drop(tx);
                let fresh = load_apple_device(&self.pool, tenant, device_id).await?;
                return Ok(match fresh {
                    None => AppleDeviceStateUpdate::NotFound,
                    Some(record) if record.state == state => {
                        AppleDeviceStateUpdate::Updated(record)
                    }
                    Some(record) => AppleDeviceStateUpdate::InvalidTransition(record),
                });
            }
            let record = load_apple_device(&mut tx, tenant, device_id)
                .await?
                .ok_or_else(|| Error::data("Apple device disappeared"))?;
            tx.commit().await?;
            Ok(AppleDeviceStateUpdate::Updated(record))
        })
        .await
    }

    /// Record that a push reached APNs, so the sweep waits before pushing again.
    pub async fn apple_device_mark_woken(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        op("mark Apple device woken", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut record) = load_apple_device(&mut tx, tenant, device_id).await? else {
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
                    return Ok(Some(record));
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("marking woken produced no state"))?;
            apply_apple_machine_state(&mut record, next)?;
            let changed = write_apple_device_cas(&mut tx, &record, previous_version).await?;
            if changed == 0 {
                return Err(Error::data("Apple device changed concurrently"));
            }
            let record = load_apple_device(&mut tx, tenant, device_id).await?;
            tx.commit().await?;
            Ok(record)
        })
        .await
    }

    /// Apple devices with a due action or unenroll whose last push is older than cutoff.
    pub async fn apple_push_due(
        &self,
        now: Timestamp,
        cutoff: Timestamp,
        limit: u32,
    ) -> Result<Vec<(TenantId, AppleDeviceRecord)>, Error> {
        op("list due Apple pushes", async {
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
            let rows = mttx_sql::query(sql.as_str()).fetch_all(&self.pool).await?;
            let mut due = Vec::new();
            for row in &rows {
                let device = apple_device_from_row(row)?;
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
        })
        .await
    }

    pub async fn apple_user_channel_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<AppleUserChannelRecord>, Error> {
        op("list Apple user channels", async {
            let sql = format!(
                "SELECT {APPLE_USER_CHANNEL_COLUMNS} FROM apple_user_channels
         WHERE tenant_id = ? AND device_id = ? ORDER BY user_id ASC"
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant.as_str())
                .bind(device_id)
                .fetch_all(&self.pool)
                .await?;
            rows.iter().map(apple_user_channel_from_row).collect()
        })
        .await
    }

    pub async fn apple_user_channel_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<bool, Error> {
        op("clear Apple user channel push", async {
            let result = mttx_sql::query(
                "UPDATE apple_user_channels SET topic = NULL, push_token = NULL, push_magic = NULL
         WHERE tenant_id = ? AND device_id = ? AND user_id = ?",
            )
            .bind(tenant.as_str())
            .bind(device_id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
            Ok(result.rows_affected() > 0)
        })
        .await
    }

    pub async fn apple_ca_current(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<AppleCaRecord>, Error> {
        op("get current Apple CA", async {
            let sql = format!(
                "SELECT {APPLE_CA_COLUMNS} FROM apple_ca
         WHERE tenant_id = ? AND is_current = 1
         ORDER BY generation DESC LIMIT 1"
            );
            let row = mttx_sql::query(sql.as_str())
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await?;
            row.as_ref().map(apple_ca_from_row).transpose()
        })
        .await
    }

    pub async fn apple_ca_history(&self, tenant: &TenantId) -> Result<Vec<AppleCaRecord>, Error> {
        op("list Apple CA history", async {
            let sql = format!(
                "SELECT {APPLE_CA_COLUMNS} FROM apple_ca
         WHERE tenant_id = ? ORDER BY generation DESC, issuer_id ASC"
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant.as_str())
                .fetch_all(&self.pool)
                .await?;
            rows.iter().map(apple_ca_from_row).collect()
        })
        .await
    }

    pub async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord, Error> {
        op("add Apple CA", async {
            let mut tx = begin_tx(&self.pool).await?;
            mttx_sql::query(
                "UPDATE apple_ca SET is_current = 0, retired_at = COALESCE(retired_at, ?)
         WHERE tenant_id = ? AND is_current = 1",
            )
            .bind(ca.created_at.to_sql_text())
            .bind(ca.tenant_id.as_str())
            .execute(&mut tx)
            .await?;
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
            .await?;
            tx.commit().await?;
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
        })
        .await
    }

    pub async fn apple_certificate_create(
        &self,
        cert: NewAppleIssuedCertificate,
    ) -> Result<AppleIssuedCertificateRecord, Error> {
        op("create Apple certificate", async {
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
            .bind(encode_enrolled_user(record.binding.enrolled_user.as_ref())?.as_deref())
            .execute(&self.pool)
            .await?;
            Ok(record)
        })
        .await
    }

    pub async fn apple_certificate_find_by_serial(
        &self,
        serial: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        op("find Apple certificate by serial", async {
            let sql = format!(
                "SELECT {APPLE_CERTIFICATE_COLUMNS} FROM apple_issued_certificates WHERE serial = ?"
            );
            let row = mttx_sql::query(sql.as_str())
                .bind(serial)
                .fetch_optional(&self.pool)
                .await?;
            row.as_ref().map(apple_certificate_from_row).transpose()
        })
        .await
    }

    pub async fn apple_certificate_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        op("get Apple certificate", async {
            load_apple_certificate(&self.pool, tenant, id).await
        })
        .await
    }

    pub async fn apple_certificate_revoke_for_device(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<u32, Error> {
        op("revoke Apple certificates for device", async {
            let result = mttx_sql::query(
                "UPDATE apple_issued_certificates SET revoked_at = ?
         WHERE tenant_id = ? AND device_id = ? AND revoked_at IS NULL",
            )
            .bind(now.to_sql_text())
            .bind(tenant.as_str())
            .bind(device_id)
            .execute(&self.pool)
            .await?;
            decode_u32(result.rows_affected() as i64)
        })
        .await
    }

    pub async fn apple_command_queue(
        &self,
        command: NewAppleCommand,
    ) -> Result<AppleCommandRecord, Error> {
        op("queue Apple command", async {
            let linked: Option<(i64,)> = mttx_sql::query_as(
                "SELECT 1 FROM device_actions WHERE tenant_id = ? AND device_id = ? AND id = ?",
            )
            .bind(command.tenant_id.as_str())
            .bind(command.device_id.as_str())
            .bind(command.id.as_str())
            .fetch_optional(&self.pool)
            .await?;
            let device_action_id = linked.map(|_| command.id.clone());
            let cx = crate::machines::machine_cx(command.created_at);
            let created = crate::machines::machine_run::<
                crate::machines::apple_command::AppleCommand,
            >(None, crate::machines::apple_command::Event::Create, &cx)
            .map_err(|_| Error::data("Apple command creation was refused"))?;
            let created_state = created
                .to()
                .ok_or_else(|| Error::data("Apple command creation produced no state"))?;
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
            .await?;
            Ok(record)
        })
        .await
    }

    pub async fn apple_command_complete(
        &self,
        tenant: &TenantId,
        command_id: &str,
        status: &str,
        result: Option<&str>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("complete Apple command", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(command) = load_apple_command(&mut tx, tenant, command_id).await? else {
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
                    return Ok(false);
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("Apple command completion produced no state"))?
                .clone();
            write_apple_command_state(&mut tx, &command, &next).await?;
            if !not_now {
                let action_id = command
                    .device_action_id
                    .as_deref()
                    .unwrap_or(command.id.as_str());
                if let Some(action) =
                    load_device_action(&mut tx, tenant, &command.device_id, action_id).await?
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
                    if let Some(action_transition) = step_device_action(&action, action_event, now)?
                    {
                        let action_next = action_transition
                            .to()
                            .ok_or_else(|| {
                                Error::data("Apple action completion produced no state")
                            })?
                            .clone();
                        write_device_action_state(&mut tx, &action, &action_next).await?;
                    }
                }
            }
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    pub async fn apple_command_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<AppleCommandRecord>, Error> {
        op("list Apple commands", async {
            let sql = format!(
                "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands
         WHERE tenant_id = ? AND device_id = ?
         ORDER BY created_at ASC, id ASC"
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant.as_str())
                .bind(device_id)
                .fetch_all(&self.pool)
                .await?;
            rows.iter().map(apple_command_from_row).collect()
        })
        .await
    }

    pub async fn apple_apns_request_create(
        &self,
        request: NewAppleApnsRequest,
    ) -> Result<AppleApnsRequestRecord, Error> {
        op("create Apple APNs request", async {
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
        let created_by = serde_json::to_string(&record.created_by)?;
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
    ?;
        Ok(record)
    }).await
    }

    pub async fn apple_apns_request_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleApnsRequestRecord>, Error> {
        op("get Apple APNs request", async {
            load_apple_apns_request(&self.pool, tenant, id).await
        })
        .await
    }

    pub async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<AppleApnsRequestRecord>, Error> {
        op("list Apple APNs requests", async {
            let sql = format!(
                "SELECT {APPLE_APNS_COLUMNS} FROM apple_apns_requests
         WHERE tenant_id = ? ORDER BY created_at DESC, id DESC"
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant.as_str())
                .fetch_all(&self.pool)
                .await?;
            rows.iter().map(apple_apns_request_from_row).collect()
        })
        .await
    }

    /// Attach a validated certificate to a request and mark it imported.
    pub async fn apple_apns_request_complete(
        &self,
        tenant: &TenantId,
        id: &str,
        import: AppleApnsImport,
    ) -> Result<bool, Error> {
        op("complete Apple APNs request", async {
            let imported_by = serde_json::to_string(&import.imported_by)?;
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
            .await?;
            Ok(result.rows_affected() > 0)
        })
        .await
    }
}

pub(super) async fn backend_apple_command_next(
    pool: &Pool,
    tenant: &TenantId,
    device_id: &str,
    now: Timestamp,
) -> Result<Option<AppleCommandRecord>, Error> {
    op("take next Apple command", async {
        let mut tx = pool.begin().await?;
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
            .await?;
        let Some(command) = row.as_ref().map(apple_command_from_row).transpose()? else {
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
                    return Ok(None);
                }
            };
        let next = transition
            .to()
            .ok_or_else(|| Error::data("Apple command delivery produced no state"))?
            .clone();
        write_apple_command_state(&mut tx, &command, &next).await?;
        let action_id = command
            .device_action_id
            .as_deref()
            .unwrap_or(command.id.as_str());
        if let Some(action) =
            load_device_action(&mut tx, tenant, &command.device_id, action_id).await?
            && !action.state.is_terminal()
        {
            let event = crate::machines::device_action::Event::Delivered { at: now };
            if let Some(action_transition) = step_device_action(&action, event, now)? {
                let action_next = action_transition
                    .to()
                    .ok_or_else(|| Error::data("device action delivery produced no state"))?
                    .clone();
                write_device_action_state(&mut tx, &action, &action_next).await?;
            }
        }
        let record = load_apple_command(&mut tx, tenant, &command.id).await?;
        tx.commit().await?;
        Ok(record)
    })
    .await
}

pub(super) async fn backend_apple_user_channel_upsert(
    pool: &Pool,
    channel: NewAppleUserChannel,
) -> Result<AppleUserChannelRecord, Error> {
    op("upsert Apple user channel", async {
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
        let mut tx = pool.begin().await?;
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
            .await?;
        let record = load_apple_user_channel(
            &mut tx,
            &channel.tenant_id,
            &channel.device_id,
            &channel.user_id,
        )
        .await?
        .ok_or_else(|| Error::data("user channel disappeared"))?;
        tx.commit().await?;
        Ok(record)
    })
    .await
}
