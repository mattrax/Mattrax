//! Shared SQL depot implementation macro.
//!
//! Generated from the MySQL backend; both SQL backends expand the same method bodies.

#[macro_export]
macro_rules! depot_sql_impl {
    ($depot:ty, $pool:ty, $tx:ty, $kind:literal, $check_op:literal $(,)?) => {
const TENANT_COLUMNS: &str = "id, name, created_at, active_version, deleted_at, domain, management_host";

type TenantRow = (
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
);

const DEPLOYMENT_COLUMNS: &str = "version, base_version, message, created_at, created_by, warnings";

type DeploymentRow = (i64, Option<i64>, Option<String>, String, String, Option<String>);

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

fn set_json_str(object: &mut serde_json::Map<String, serde_json::Value>, key: &str, value: Option<&str>) {
    match value {
        Some(value) => {
            object.insert(key.to_owned(), serde_json::Value::String(value.to_owned()));
        }
        None => {
            object.remove(key);
        }
    }
}

fn json_opt_str(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

fn json_opt_bool(value: &serde_json::Value, key: &str) -> Option<bool> {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .and_then(|value| value.as_bool())
}

fn apple_facts_with_metadata(record: &AppleDeviceRecord, operation: &'static str) -> Result<String, Error> {
    let mut value: serde_json::Value = if record.facts.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&record.facts).db(operation)?
    };
    let Some(object) = value.as_object_mut() else {
        return Err(data_error(operation, "Apple device facts must be a JSON object".to_owned()));
    };
    set_json_str(object, "product_name", record.product_name.as_deref());
    set_json_str(object, "os_version", record.os_version.as_deref());
    set_json_str(object, "model_identifier", record.model_identifier.as_deref());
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

fn encode_android_platform_state(device: &DeviceRecord, operation: &'static str) -> Result<String, Error> {
    AndroidPlatformState {
        created_at: Some(device.created_at),
        last_status_token: device.last_status_token.clone(),
        statuses: device.statuses.clone(),
        last_error: device.last_error.clone(),
    }
    .encode(operation)
}

fn encode_apple_platform_state(record: &AppleDeviceRecord, operation: &'static str) -> Result<String, Error> {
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
    let state_text = row_text(row, 15, operation)?;
    let state = CommandState::parse(state_text)
        .ok_or_else(|| data_error(operation, format!("invalid device action state '{state_text}'")))?;
    let state_data = row_text(row, 16, operation)?.to_owned();
    let version: i64 = row.get(17).db(operation)?;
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
        state,
        state_data,
        version: u64::try_from(version).map_err(|_| data_error(operation, format!("invalid device action version {version}")))?,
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

fn device_action_machine_state(
    record: &DeviceActionRecord,
) -> Result<mttx_depot::machines::device_action::State, Error> {
    use mttx_depot::machines::device_action::State;
    match record.state {
        CommandState::Queued => Ok(State::Queued),
        CommandState::Delivered => Ok(State::Delivered {
            at: record.delivered_at.unwrap_or(record.requested_at),
        }),
        CommandState::Acknowledged => Ok(State::Acknowledged {
            delivered_at: record.delivered_at,
            at: record.acknowledged_at.unwrap_or(record.requested_at),
        }),
        CommandState::Completed => Ok(State::Completed {
            delivered_at: record.delivered_at,
            acknowledged_at: record.acknowledged_at,
            at: record
                .completed_at
                .or(record.acknowledged_at)
                .unwrap_or(record.requested_at),
        }),
        CommandState::Failed => {
            let fallback = serde_json::from_str::<serde_json::Value>(&record.state_data)
                .ok()
                .and_then(|value| value.get("error").and_then(|error| error.as_str()).map(str::to_owned));
            Ok(State::Failed {
                code: record.error.clone().or(fallback).unwrap_or_default(),
                at: record.failed_at.unwrap_or(record.requested_at),
            })
        }
        CommandState::Cancelled => Ok(State::Cancelled {
            at: record.cancelled_at.unwrap_or(record.requested_at),
        }),
    }
}

fn step_device_action(
    record: &DeviceActionRecord,
    event: mttx_depot::machines::device_action::Event,
    now: Timestamp,
) -> Result<Option<mttx_depot::machines::MachineTransition<mttx_depot::machines::device_action::DeviceAction>>, Error> {
    let state = device_action_machine_state(record)?;
    let cx = mttx_depot::machines::machine_cx(now);
    match mttx_depot::machines::machine_run::<mttx_depot::machines::device_action::DeviceAction>(
        Some(&state),
        event,
        &cx,
    ) {
        Ok(transition) => Ok(Some(transition)),
        Err(_) => Ok(None),
    }
}

async fn write_device_action_state<E>(
    executor: E,
    record: &DeviceActionRecord,
    state: &mttx_depot::machines::device_action::State,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    use mttx_depot::machines::device_action::State;
    let (delivered, acknowledged, completed, cancelled, failed, error) = match state {
        State::Queued => (None, None, None, None, None, None),
        State::Delivered { at } => (Some(*at), None, None, None, None, None),
        State::Acknowledged { delivered_at, at } => (*delivered_at, Some(*at), None, None, None, None),
        State::Completed { delivered_at, acknowledged_at, at } => {
            (*delivered_at, *acknowledged_at, Some(*at), None, None, None)
        }
        State::Failed { code, at } => (None, None, None, None, Some(*at), Some(code.as_str())),
        State::Cancelled { at } => (None, None, None, Some(*at), None, None),
    };
    let state_data = state.encode_data();
    let status = state.status().as_str();
    let result = mttx_sql::query(
        "UPDATE device_actions SET
            state = ?, state_data = ?, version = version + 1,
            delivered_at = COALESCE(?, delivered_at),
            acknowledged_at = COALESCE(?, acknowledged_at),
            completed_at = COALESCE(?, completed_at),
            cancelled_at = COALESCE(?, cancelled_at),
            failed_at = COALESCE(?, failed_at),
            error = COALESCE(?, error)
         WHERE tenant_id = ? AND device_id = ? AND id = ? AND version = ?",
    )
    .bind(status)
    .bind(state_data.as_str())
    .bind(delivered.map(encode_ts))
    .bind(acknowledged.map(encode_ts))
    .bind(completed.map(encode_ts))
    .bind(cancelled.map(encode_ts))
    .bind(failed.map(encode_ts))
    .bind(error)
    .bind(record.tenant_id.as_str())
    .bind(record.device_id.as_str())
    .bind(record.id.as_str())
    .bind(record.version as i64)
    .execute(executor)
    .await
    .db(operation)?;
    if result.rows_affected() == 0 {
        return Err(data_error(operation, format!("device action {} changed concurrently", record.id)));
    }
    Ok(())
}

fn android_platform_state_of(device: &DeviceRecord) -> AndroidPlatformState {
    AndroidPlatformState {
        created_at: Some(device.created_at),
        last_status_token: device.last_status_token.clone(),
        statuses: device.statuses.clone(),
        last_error: device.last_error.clone(),
    }
}

fn apple_platform_state_of(record: &AppleDeviceRecord) -> ApplePlatformState {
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

fn android_device_machine_state(
    device: &DeviceRecord,
) -> Result<mttx_depot::machines::device::State, Error> {
    use mttx_depot::machines::device::{PlatformChannel, State};
    let data = android_platform_state_of(device);
    match device.state {
        DeviceState::Enrolled => Ok(State::Enrolled(PlatformChannel::Android(data))),
        DeviceState::Unenrolling => Ok(State::Unenrolling {
            data: PlatformChannel::Android(data),
        }),
        DeviceState::UnenrollUnconfirmed => Ok(State::UnenrollUnconfirmed(data)),
        DeviceState::Unenrolled => Ok(State::Unenrolled(PlatformChannel::Android(data))),
        DeviceState::Revoked => Ok(State::Revoked(PlatformChannel::Android(data))),
        DeviceState::Enrolling => Err(data_error(
            "load Android device",
            "an Android device cannot be enrolling".to_owned(),
        )),
    }
}

fn apple_device_machine_state(
    record: &AppleDeviceRecord,
) -> Result<mttx_depot::machines::device::State, Error> {
    use mttx_depot::machines::device::{PlatformChannel, State};
    let data = apple_platform_state_of(record);
    match record.state {
        AppleDeviceState::Enrolling => Ok(State::Enrolling(data)),
        AppleDeviceState::Enrolled => Ok(State::Enrolled(PlatformChannel::Apple(data))),
        AppleDeviceState::Unenrolling => Ok(State::Unenrolling {
            data: PlatformChannel::Apple(data),
        }),
        AppleDeviceState::Unenrolled => Ok(State::Unenrolled(PlatformChannel::Apple(data))),
        AppleDeviceState::Revoked => Ok(State::Revoked(PlatformChannel::Apple(data))),
    }
}

fn apply_android_machine_state(
    device: &mut DeviceRecord,
    state: &mttx_depot::machines::device::State,
) -> Result<(), Error> {
    use mttx_depot::machines::device::State;
    device.state = match state {
        State::Enrolled(channel) if channel.as_android().is_some() => DeviceState::Enrolled,
        State::Unenrolling { data, .. } if data.as_android().is_some() => DeviceState::Unenrolling,
        State::UnenrollUnconfirmed(_) => DeviceState::UnenrollUnconfirmed,
        State::Unenrolled(channel) if channel.as_android().is_some() => DeviceState::Unenrolled,
        State::Revoked(channel) if channel.as_android().is_some() => DeviceState::Revoked,
        _ => return Err(data_error("step Android device", "machine returned another platform".to_owned())),
    };
    let data = state.android().ok_or_else(|| data_error("step Android device", "missing Android platform state".to_owned()))?;
    device.last_status_token = data.last_status_token.clone();
    device.statuses = data.statuses.clone();
    device.last_error = data.last_error.clone();
    if let Some(created_at) = data.created_at {
        device.created_at = created_at;
    }
    Ok(())
}

fn apply_apple_machine_state(
    record: &mut AppleDeviceRecord,
    state: &mttx_depot::machines::device::State,
) -> Result<(), Error> {
    use mttx_depot::machines::device::State;
    record.state = match state {
        State::Enrolling(_) => AppleDeviceState::Enrolling,
        State::Enrolled(channel) if channel.as_apple().is_some() => AppleDeviceState::Enrolled,
        State::Unenrolling { data, .. } if data.as_apple().is_some() => AppleDeviceState::Unenrolling,
        State::Unenrolled(channel) if channel.as_apple().is_some() => AppleDeviceState::Unenrolled,
        State::Revoked(channel) if channel.as_apple().is_some() => AppleDeviceState::Revoked,
        _ => return Err(data_error("step Apple device", "machine returned another platform".to_owned())),
    };
    let data = state.apple().ok_or_else(|| data_error("step Apple device", "missing Apple platform state".to_owned()))?;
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

fn step_android_device_state(
    device: &mut DeviceRecord,
    event: mttx_depot::machines::device::Event,
    now: Timestamp,
    operation: &'static str,
) -> Result<bool, Error> {
    let state = android_device_machine_state(device)?;
    let cx = mttx_depot::machines::machine_cx(now);
    match mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(Some(&state), event, &cx) {
        Ok(transition) => {
            let next = transition.to().ok_or_else(|| data_error(operation, "device machine deleted a live device".to_owned()))?;
            apply_android_machine_state(device, next)?;
            Ok(true)
        }
        Err(_) => Ok(false),
    }
}

fn step_apple_device_state(
    record: &mut AppleDeviceRecord,
    event: mttx_depot::machines::device::Event,
    now: Timestamp,
) -> Result<bool, Error> {
    let state = apple_device_machine_state(record)?;
    let cx = mttx_depot::machines::machine_cx(now);
    match mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(Some(&state), event, &cx) {
        Ok(transition) => {
            let next = transition.to().ok_or_else(|| data_error("step Apple device", "device machine deleted a live device".to_owned()))?;
            apply_apple_machine_state(record, next)?;
            Ok(true)
        }
        Err(_) => Ok(false),
    }
}

fn apple_command_machine_state(
    record: &AppleCommandRecord,
) -> Result<mttx_depot::machines::apple_command::State, Error> {
    use mttx_depot::machines::apple_command::{Outcome, State};
    let value = serde_json::from_str::<serde_json::Value>(&record.state_data)
        .unwrap_or_else(|_| serde_json::json!({}));
    match record.state {
        mttx_depot::AppleCommandStatus::Queued => Ok(State::Queued {
            not_now: value.get("outcome").and_then(|v| v.as_str()) == Some("not_now"),
        }),
        mttx_depot::AppleCommandStatus::Delivered => Ok(State::Delivered {
            at: record.delivered_at.unwrap_or(record.created_at),
        }),
        mttx_depot::AppleCommandStatus::Done => {
            let status = value
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("Acknowledged")
                .to_owned();
            let result = record
                .result
                .clone()
                .or_else(|| value.get("result").and_then(|v| v.as_str()).map(str::to_owned));
            let outcome = match value.get("outcome").and_then(|v| v.as_str()) {
                Some("cancelled") => Outcome::Cancelled,
                Some("acknowledged") => Outcome::Acknowledged { status, result },
                _ => Outcome::Failed { status, result },
            };
            Ok(State::Done {
                outcome,
                at: record.acknowledged_at.unwrap_or(record.created_at),
            })
        }
    }
}

async fn write_apple_command_state<E>(
    executor: E,
    record: &AppleCommandRecord,
    state: &mttx_depot::machines::apple_command::State,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    use mttx_depot::machines::apple_command::State;
    let (delivered, acknowledged, result) = match state {
        State::Queued { .. } => (None, None, None),
        State::Delivered { at } => (Some(*at), None, None),
        State::Done { outcome, at } => match outcome {
            mttx_depot::machines::apple_command::Outcome::Acknowledged { result, .. }
            | mttx_depot::machines::apple_command::Outcome::Failed { result, .. } => {
                (None, Some(*at), result.as_deref())
            }
            mttx_depot::machines::apple_command::Outcome::Cancelled => (None, None, None),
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
    .bind(delivered.map(encode_ts))
    .bind(acknowledged.map(encode_ts))
    .bind(result)
    .bind(record.tenant_id.as_str())
    .bind(record.id.as_str())
    .bind(record.version as i64)
    .execute(executor)
    .await
    .db(operation)?;
    if updated.rows_affected() == 0 {
        return Err(data_error(operation, format!("Apple command {} changed concurrently", record.id)));
    }
    Ok(())
}

struct DeviceRowParts {
    id: String,
    tenant_id: TenantId,
    platform: String,
    state: String,
    version: u64,
    request_sequence: Option<u64>,
    manifest_token: Option<Sha256>,
    approval_id: Option<String>,
    mode: Option<ManagementMode>,
    hardware_id: Option<String>,
    public_key_spki: Option<Vec<u8>>,
    serial_number: Option<String>,
    name: Option<String>,
    model: Option<String>,
    certificate_id: Option<String>,
    enrolled_user: Option<EnrolledUser>,
    enrolled_at: Timestamp,
    last_check_in_at: Option<Timestamp>,
    facts: String,
    platform_state: String,
}

fn device_row_parts(row: &mttx_sql::Row, operation: &'static str) -> Result<DeviceRowParts, Error> {
    let tenant_id = row_text(row, 0, operation)?;
    let id = row_text(row, 1, operation)?.to_owned();
    let platform = row_text(row, 2, operation)?.to_owned();
    let state = row_text(row, 3, operation)?.to_owned();
    let version: i64 = row.get(4).db(operation)?;
    let request_sequence: Option<i64> = row.get(5).db(operation)?;
    let manifest_token = row_opt_text(row, 6, operation)?;
    let approval_id = row_opt_text(row, 7, operation)?;
    let mode = row_opt_text(row, 8, operation)?;
    let hardware_id = row_opt_text(row, 9, operation)?;
    let public_key_spki: Option<Vec<u8>> = row.get(10).db(operation)?;
    let serial_number = row_opt_text(row, 11, operation)?;
    let name = row_opt_text(row, 12, operation)?;
    let model = row_opt_text(row, 13, operation)?;
    let certificate_id = row_opt_text(row, 14, operation)?;
    let enrolled_user = row_opt_text(row, 15, operation)?;
    let enrolled_at = row_text(row, 16, operation)?;
    let last_check_in_at = row_opt_text(row, 17, operation)?;
    let facts = row_text(row, 18, operation)?.to_owned();
    let platform_state = row_text(row, 19, operation)?.to_owned();
    Ok(DeviceRowParts {
        id,
        tenant_id: TenantId::parse(tenant_id).db(operation)?,
        platform,
        state,
        version: u64::try_from(version)
            .map_err(|_| data_error(operation, format!("invalid device version {version}")))?,
        request_sequence: request_sequence
            .map(|value| {
                u64::try_from(value)
                    .map_err(|_| data_error(operation, format!("invalid request sequence {value}")))
            })
            .transpose()?,
        manifest_token: manifest_token
            .map(|value| decode_sha256(value, operation))
            .transpose()?,
        approval_id: approval_id.map(str::to_owned),
        mode: decode_optional_mode(mode, operation)?,
        hardware_id: hardware_id.map(str::to_owned),
        public_key_spki,
        serial_number: serial_number.map(str::to_owned),
        name: name.map(str::to_owned),
        model: model.map(str::to_owned),
        certificate_id: certificate_id.map(str::to_owned),
        enrolled_user: decode_enrolled_user(enrolled_user, operation)?,
        enrolled_at: decode_ts(enrolled_at, operation)?,
        last_check_in_at: opt_ts(last_check_in_at, operation)?,
        facts,
        platform_state,
    })
}

fn stored_device_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<StoredDevice, Error> {
    let parts = device_row_parts(row, operation)?;
    match decode_device_platform(&parts.platform, operation)? {
        DevicePlatform::Android => {
            let mode = parts
                .mode
                .ok_or_else(|| data_error(operation, "Android device has no management mode".to_owned()))?;
            let state = decode_device_state(&parts.state, operation)?;
            let facts = serde_json::from_str(&parts.facts).db(operation)?;
            let platform_state = AndroidPlatformState::decode(&parts.platform_state, operation)?;
            let public_key_spki = parts
                .public_key_spki
                .ok_or_else(|| data_error(operation, "Android device has no public key".to_owned()))?;
            let public_key_spki = String::from_utf8(public_key_spki)
                .map_err(|_| data_error(operation, "Android device public key is not UTF-8".to_owned()))?;
            let created_at = platform_state.created_at.unwrap_or(parts.enrolled_at);
            Ok(StoredDevice::Android(DeviceRecord {
                id: DeviceId::new(parts.id),
                tenant_id: parts.tenant_id,
                mode,
                state,
                facts,
                manifest_token: parts.manifest_token,
                last_status_token: platform_state.last_status_token,
                statuses: platform_state.statuses,
                last_error: platform_state.last_error,
                device_public_key_spki: public_key_spki,
                approval_id: parts.approval_id.unwrap_or_default(),
                request_sequence: parts.request_sequence.unwrap_or(0),
                enrolled_user: parts.enrolled_user,
                enrolled_at: parts.enrolled_at,
                last_check_in_at: parts.last_check_in_at,
                created_at,
                version: parts.version,
            }))
        }
        DevicePlatform::Apple => {
            let facts_value: serde_json::Value = serde_json::from_str(&parts.facts).db(operation)?;
            if !facts_value.is_object() {
                return Err(data_error(operation, "Apple device facts must be a JSON object".to_owned()));
            }
            let state_text = parts.state.as_str();
            let state = decode_apple_device_state(state_text, operation)?;
            let platform_state = ApplePlatformState::decode(&parts.platform_state, operation)?;
            let udid = parts
                .hardware_id
                .ok_or_else(|| data_error(operation, "Apple device has no UDID".to_owned()))?;
            let created_at = platform_state.created_at.unwrap_or(parts.enrolled_at);
            Ok(StoredDevice::Apple(Box::new(AppleDeviceRecord {
                id: parts.id,
                tenant_id: parts.tenant_id,
                udid,
                serial_number: parts.serial_number,
                device_name: parts.name,
                model: parts.model,
                model_identifier: json_opt_str(&facts_value, "model_identifier"),
                product_name: json_opt_str(&facts_value, "product_name"),
                os_version: json_opt_str(&facts_value, "os_version"),
                build_version: json_opt_str(&facts_value, "build_version"),
                supervised: json_opt_bool(&facts_value, "supervised"),
                enrolled_user: parts.enrolled_user,
                state,
                certificate_id: parts.certificate_id,
                topic: platform_state.topic,
                push_token: platform_state.push_token,
                push_magic: platform_state.push_magic,
                unlock_token: platform_state.unlock_token,
                bootstrap_token: platform_state.bootstrap_token,
                facts: parts.facts,
                manifest_token: parts.manifest_token,
                last_check_in_at: parts.last_check_in_at,
                enrolled_at: Some(parts.enrolled_at),
                unenrolled_at: platform_state.unenrolled_at,
                created_at,
                last_woken_at: platform_state.last_woken_at,
                version: parts.version,
            })))
        }
    }
}

fn device_from_row(row: &mttx_sql::Row, operation: &'static str) -> Result<DeviceRecord, Error> {
    match stored_device_from_row(row, operation)? {
        StoredDevice::Android(device) => Ok(device),
        StoredDevice::Apple(_) => Err(data_error(operation, "expected an Android device row".to_owned())),
    }
}

fn apple_device_from_row(row: &mttx_sql::Row, operation: &'static str) -> Result<AppleDeviceRecord, Error> {
    match stored_device_from_row(row, operation)? {
        StoredDevice::Apple(device) => Ok(*device),
        StoredDevice::Android(_) => Err(data_error(operation, "expected an Apple device row".to_owned())),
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
    let platform_state = encode_android_platform_state(device, operation)?;
    let enrolled_user = encode_enrolled_user(device.enrolled_user.as_ref(), operation)?;
    mttx_sql::query(
        "INSERT INTO devices
            (tenant_id, id, platform, state, version, request_sequence, manifest_token,
             approval_id, mode, hardware_id, public_key_spki, serial_number, name, model,
             certificate_id, enrolled_user, enrolled_at, last_check_in_at, facts, platform_state)
         VALUES (?, ?, 'android', ?, ?, ?, ?, ?, ?, NULL, ?, NULL, NULL, NULL, NULL, ?, ?, ?, ?, ?)",
    )
    .bind(device.tenant_id.as_str())
    .bind(device.id.as_str())
    .bind(device.state.as_str())
    .bind(device.version as i64)
    .bind(device.request_sequence as i64)
    .bind(device.manifest_token.as_ref().map(|token| token.as_hex()))
    .bind(device.approval_id.as_str())
    .bind(device.mode.as_str())
    .bind(device.device_public_key_spki.as_bytes())
    .bind(enrolled_user.as_deref())
    .bind(encode_ts(device.enrolled_at))
    .bind(device.last_check_in_at.map(encode_ts))
    .bind(facts.as_str())
    .bind(platform_state.as_str())
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

async fn write_device_mutable<E>(
    executor: E,
    device: &DeviceRecord,
    expected_version: u64,
    operation: &'static str,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let facts = serde_json::to_string(&device.facts).db(operation)?;
    let platform_state = encode_android_platform_state(device, operation)?;
    let result = mttx_sql::query(
        "UPDATE devices SET
            state = ?, version = version + 1, manifest_token = ?, enrolled_at = ?,
            last_check_in_at = ?, facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'android' AND version = ?",
    )
    .bind(device.state.as_str())
    .bind(device.manifest_token.as_ref().map(|token| token.as_hex()))
    .bind(encode_ts(device.enrolled_at))
    .bind(device.last_check_in_at.map(encode_ts))
    .bind(facts.as_str())
    .bind(platform_state.as_str())
    .bind(device.tenant_id.as_str())
    .bind(device.id.as_str())
    .bind(expected_version as i64)
    .execute(executor)
    .await
    .db(operation)?;
    if result.rows_affected() == 0 {
        return Err(data_error(operation, "Android device changed concurrently".to_owned()));
    }
    Ok(())
}

async fn write_apple_device_cas<E>(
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
    .bind(encode_ts(record.enrolled_at.unwrap_or(record.created_at)))
    .bind(record.last_check_in_at.map(encode_ts))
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

async fn write_apple_device<E>(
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
        Some(_) => "UPDATE devices SET
            state = ?, version = version + ?, manifest_token = ?, hardware_id = ?,
            serial_number = ?, name = ?, model = ?, certificate_id = ?, enrolled_user = ?,
            enrolled_at = ?, last_check_in_at = ?, facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'apple' AND state = ?",
        None => "UPDATE devices SET
            state = ?, version = version + ?, manifest_token = ?, hardware_id = ?,
            serial_number = ?, name = ?, model = ?, certificate_id = ?, enrolled_user = ?,
            enrolled_at = ?, last_check_in_at = ?, facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'apple'",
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
        .bind(encode_ts(record.enrolled_at.unwrap_or(record.created_at)))
        .bind(record.last_check_in_at.map(encode_ts))
        .bind(facts.as_str())
        .bind(platform_state.as_str())
        .bind(record.tenant_id.as_str())
        .bind(record.id.as_str());
    if let Some(expected_state) = expected_state {
        query = query.bind(expected_state);
    }
    Ok(query.execute(executor).await.db(operation)?.rows_affected())
}

async fn insert_apple_device<E>(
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
    .bind(encode_ts(record.enrolled_at.unwrap_or(record.created_at)))
    .bind(record.last_check_in_at.map(encode_ts))
    .bind(facts.as_str())
    .bind(platform_state.as_str())
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

async fn count_tenant_devices<E>(
    executor: E,
    tenant: &TenantId,
    operation: &'static str,
) -> Result<i64, Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query_scalar(
        "SELECT COUNT(*) FROM devices
         WHERE tenant_id = ?
           AND ((platform = 'android' AND state IN ('enrolled', 'unenrolling'))
             OR (platform = 'apple' AND state IN ('enrolling', 'enrolled')))",
    )
    .bind(tenant.as_str())
    .fetch_one(executor)
    .await
    .db(operation)
}

fn classify_existing_device(device: DeviceRecord, approval_id: &str) -> DeviceEnrollOutcome {
    if device.state == DeviceState::Enrolled && device.approval_id == approval_id {
        DeviceEnrollOutcome::Existing(device)
    } else {
        DeviceEnrollOutcome::Retired(device)
    }
}

async fn load_device_by_key<E>(
    executor: E,
    tenant: &TenantId,
    public_key_spki: &str,
    operation: &'static str,
) -> Result<Option<DeviceRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!(
        "SELECT {DEVICE_COLUMNS} FROM devices
         WHERE tenant_id = ? AND platform = 'android' AND public_key_spki = ?"
    );
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(public_key_spki.as_bytes())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| device_from_row(row, operation))
        .transpose()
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
    let sql = format!(
        "SELECT {DEVICE_COLUMNS} FROM devices
         WHERE tenant_id = ? AND id = ? AND platform = 'android'"
    );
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

async fn load_any_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
    operation: &'static str,
) -> Result<Option<StoredDevice>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ? AND id = ?");
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.as_ref()
        .map(|row| stored_device_from_row(row, operation))
        .transpose()
}

const SESSION_RECORD_COLUMNS: &str = "id, jkt, provider, origin, subject, email, claims, claims_checked_at, idp_refresh_token, created_at, revoked_at";

fn session_record_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<SessionRecord, Error> {
    let id: &str = row_text(row, 0, operation)?;
    let email: Option<&str> = row_opt_text(row, 5, operation)?;
    Ok(SessionRecord {
        id: SessionId::parse(id).db(operation)?,
        jkt: row.get::<Option<String>>(1).db(operation)?,
        provider: row_text(row, 2, operation)?.to_owned(),
        origin: row_text(row, 3, operation)?.to_owned(),
        subject: row_text(row, 4, operation)?.to_owned(),
        email: email.map(Email::parse).transpose().db(operation)?,
        claims: row_text(row, 6, operation)?.to_owned(),
        claims_checked_at: decode_ts(row_text(row, 7, operation)?, operation)?,
        idp_refresh_token: row.get::<Option<Vec<u8>>>(8).db(operation)?,
        created_at: decode_ts(row_text(row, 9, operation)?, operation)?,
        revoked_at: opt_ts(row_opt_text(row, 10, operation)?, operation)?,
    })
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

async fn replace_grant_rows(
    tx: &mut $tx,
    tenant: &TenantId,
    grants: &[[u8; 32]],
    operation: &'static str,
) -> Result<(), Error> {
    mttx_sql::query("DELETE FROM tenant_grants WHERE tenant_id = ?")
        .bind(tenant.as_str())
        .execute(&mut **tx)
        .await
        .db(operation)?;
    let unique: std::collections::BTreeSet<[u8; 32]> = grants.iter().copied().collect();
    if unique.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT INTO tenant_grants (tenant_id, lookup_hash) VALUES {}",
        row_placeholders(unique.len(), 2)
    );
    let mut query = mttx_sql::query(sql.as_str());
    for hash in &unique {
        query = query.bind(tenant.as_str()).bind(hash.to_vec());
    }
    query.execute(&mut **tx).await.db(operation)?;
    Ok(())
}

async fn append_activation(
    tx: &mut $tx,
    tenant: &TenantId,
    version: i64,
    actor_json: &str,
    now_text: &str,
    operation: &'static str,
) -> Result<(), Error> {
    let (last_seq,): (i64,) = mttx_sql::query_as(
        "SELECT COALESCE(MAX(seq), 0) FROM deployment_activations WHERE tenant_id = ?",
    )
    .bind(tenant.as_str())
    .fetch_one(&mut **tx)
    .await
    .db(operation)?;
    mttx_sql::query(
        "INSERT INTO deployment_activations (tenant_id, seq, version, actor, activated_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(tenant.as_str())
    .bind(last_seq + 1)
    .bind(version)
    .bind(actor_json)
    .bind(now_text)
    .execute(&mut **tx)
    .await
    .db(operation)?;
    Ok(())
}

async fn wake_devices_for_new_version(
    tx: &mut $tx,
    tenant: &TenantId,
    now_text: &str,
    operation: &'static str,
) -> Result<(), Error> {
    mttx_sql::query(
        "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at)
         SELECT ?, id, ?, ? FROM devices WHERE tenant_id = ? AND platform = 'android'",
    )
    .bind(tenant.as_str())
    .bind(wake_reason_str(WakeReason::DesiredStateChanged))
    .bind(now_text)
    .bind(tenant.as_str())
    .execute(&mut **tx)
    .await
    .db(operation)?;
    Ok(())
}

async fn activations_of<E>(
    executor: E,
    tenant: &TenantId,
    versions: &[i64],
    operation: &'static str,
) -> Result<std::collections::BTreeMap<i64, Vec<Activation>>, Error>
where
    E: mttx_sql::Executor,
{
    if versions.is_empty() {
        return Ok(std::collections::BTreeMap::new());
    }
    let sql = format!(
        "SELECT version, seq, actor, activated_at FROM deployment_activations
         WHERE tenant_id = ? AND version IN ({})
         ORDER BY version, seq",
        placeholders(versions.len())
    );
    let mut query = mttx_sql::query_as::<(i64, i64, String, String)>(sql.as_str()).bind(tenant.as_str());
    for version in versions {
        query = query.bind(*version);
    }
    let rows = query.fetch_all(executor).await.db(operation)?;
    let mut by_version: std::collections::BTreeMap<i64, Vec<Activation>> = std::collections::BTreeMap::new();
    for (version, seq, actor, activated_at) in rows {
        let seq = u32::try_from(seq)
            .map_err(|_| data_error(operation, format!("invalid activation sequence {seq}")))?;
        by_version.entry(version).or_default().push(Activation {
            seq,
            actor: decode_actor(&actor, operation)?,
            activated_at: decode_ts(&activated_at, operation)?,
        });
    }
    Ok(by_version)
}

async fn tenant_creator_of<E>(
    executor: E,
    id: &TenantId,
    operation: &'static str,
) -> Result<Option<Actor>, Error>
where
    E: mttx_sql::Executor,
{
    let row: Option<(String,)> = mttx_sql::query_as("SELECT created_by FROM tenants WHERE id = ?")
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.map(|(json,)| decode_actor(&json, operation)).transpose()
}

fn tenant_from_row(row: TenantRow, operation: &'static str) -> Result<Tenant, Error> {
    let (id, name, created_at, active_version, deleted_at, domain, management_host) = row;
    let id = TenantId::parse(&id).db(operation)?;
    let created_at = decode_ts(&created_at, operation)?;
    let active_deployment = opt_version(active_version, operation)?;
    let deleted_at = opt_ts(deleted_at, operation)?;
    let restore_by = deleted_at.map(|deleted_at| deleted_at.add_days(30));
    Ok(Tenant {
        id,
        name,
        domain,
        management_host,
        created_at,
        active_deployment,
        deleted_at,
        restore_by,
    })
}

fn deployment_from_row(
    row: DeploymentRow,
    active_version: Option<DeploymentVersion>,
    activations: Vec<Activation>,
    operation: &'static str,
) -> Result<Deployment, Error> {
    let (version, base, message, created_at, created_by, warnings) = row;
    let version = parse_version(version, operation)?;
    let state = if active_version == Some(version) {
        DeploymentState::Active
    } else if activations.is_empty() {
        DeploymentState::Pending
    } else {
        DeploymentState::Superseded
    };
    Ok(Deployment {
        version,
        state,
        base: opt_version(base, operation)?,
        message,
        created_at: decode_ts(&created_at, operation)?,
        created_by: decode_actor(&created_by, operation)?,
        activations,
        warnings: decode_warnings(warnings, operation)?,
    })
}

fn apple_user_channel_from_row(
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
    let state_text = row_text(row, 6, operation)?;
    let state = mttx_depot::AppleCommandStatus::parse(state_text)
        .ok_or_else(|| data_error(operation, format!("invalid Apple command state '{state_text}'")))?;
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
        version: u64::try_from(version)
            .map_err(|_| data_error(operation, format!("invalid Apple command version {version}")))?,
        device_action_id: device_action_id.map(str::to_owned),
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

async fn load_apple_device<E>(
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
        created_by: &Actor,
    ) -> Result<SecretVersionInfo, Error> {
        backend_secret_create(&self.pool, self.clock.as_ref(), tenant, name, envelope, created_by).await
    }

    async fn apple_command_next(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
        skip_not_now: bool,
    ) -> Result<Option<AppleCommandRecord>, Error> {
        backend_apple_command_next(&self.pool, tenant, device_id, now, skip_not_now).await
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

    async fn pki_state_replace(
        &self,
        key: &str,
        expected: &str,
        value: &str,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "replace PKI state";
        let result = mttx_sql::query(
            "UPDATE pki_state SET value = ?, updated_at = ? WHERE `key` = ? AND value = ?",
        )
        .bind(value)
        .bind(encode_ts(now))
        .bind(key)
        .bind(expected)
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn pki_state_insert_if_absent(
        &self,
        key: &str,
        value: &str,
        now: Timestamp,
    ) -> Result<String, Error> {
        const OP: &str = "insert PKI state";
        backend_pki_state_insert_if_absent(&self.pool, key, value, now).await?;
        let stored: Option<(String,)> =
            mttx_sql::query_as("SELECT value FROM pki_state WHERE `key` = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        stored
            .map(|(value,)| value)
            .ok_or_else(|| data_error(OP, "the inserted value is missing".to_owned()))
    }

    async fn apple_user_channel_upsert(
        &self,
        channel: NewAppleUserChannel,
    ) -> Result<AppleUserChannelRecord, Error> {
        backend_apple_user_channel_upsert(&self.pool, channel).await
    }

        async fn tenant_create(
        &self,
        tenant: NewTenant,
        genesis: NewDeployment,
        created_by: &Actor,
        grants: &[[u8; 32]],
    ) -> Result<TenantCreate, Error> {
        const OP: &str = "create tenant";
        let NewTenant {
            id,
            name,
            enrollment_token,
            created_at,
        } = tenant;
        let NewDeployment {
            config,
            message,
            secrets,
            files,
            warnings,
        } = genesis;
        if !secrets.is_empty() || !files.is_empty() {
            return Err(data_error(OP, "a genesis deployment has no secrets or files".to_owned()));
        }
        let created_by_json = serde_json::to_string(created_by).db(OP)?;
        let warnings_json = encode_warnings(&warnings, OP)?;
        let now_text = encode_ts(created_at);

        let mut tx = begin_tx(&self.pool, OP).await?;
        if let Some(existing) = tenant_creator_of(&mut *tx, &id, OP).await? {
            tx.rollback().await.db(OP)?;
            return Ok(TenantCreate::Exists { created_by: existing });
        }
        let inserted = mttx_sql::query(
            "INSERT INTO tenants
                (id, name, enrollment_token, domain, created_by, latest_version, active_version,
                 created_at, deleted_at, purge_started_at)
             VALUES (?, ?, ?, NULL, ?, 1, 1, ?, NULL, NULL)",
        )
        .bind(id.as_str())
        .bind(&name)
        .bind(&enrollment_token)
        .bind(&created_by_json)
        .bind(&now_text)
        .execute(&mut *tx)
        .await;
        if inserted.is_err() {
            tx.rollback().await.db(OP)?;
            // A concurrent create may have taken the ID first.
            if let Some(existing) = tenant_creator_of(&self.pool, &id, OP).await? {
                return Ok(TenantCreate::Exists { created_by: existing });
            }
            inserted.db(OP)?;
            return Err(data_error(OP, "tenant insert failed".to_owned()));
        }

        mttx_sql::query(
            "INSERT INTO deployments
                (tenant_id, version, base_version, config_sha256, message, created_at, created_by, warnings)
             VALUES (?, 1, NULL, ?, ?, ?, ?, ?)",
        )
        .bind(id.as_str())
        .bind(config.as_hex())
        .bind(message.as_deref())
        .bind(&now_text)
        .bind(&created_by_json)
        .bind(&warnings_json)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        append_activation(&mut tx, &id, 1, &created_by_json, &now_text, OP).await?;
        replace_grant_rows(&mut tx, &id, grants, OP).await?;
        tx.commit().await.db(OP)?;

        Ok(TenantCreate::Created(Tenant {
            id,
            name,
            domain: None,
            management_host: None,
            created_at,
            active_deployment: Some(parse_version(1, OP)?),
            deleted_at: None,
            restore_by: None,
        }))
    }






        async fn tenant_enrolled_device_count(&self, id: &TenantId) -> Result<u32, Error> {
        const OP: &str = "count enrolled tenant devices";
        let count = count_tenant_devices(&self.pool, id, OP).await?;
        decode_u32(count, OP)
    }

        async fn tenant_list_active(&self) -> Result<Vec<Tenant>, Error> {
        const OP: &str = "list active tenants";
        let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE deleted_at IS NULL ORDER BY created_at, id");
        let rows: Vec<TenantRow> = mttx_sql::query_as(sql.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.into_iter()
            .map(|row| tenant_from_row(row, OP))
            .collect()
    }


        async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE id = ? AND deleted_at IS NULL");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

        async fn tenant_get_any(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE id = ?");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }


        async fn tenant_created_by(&self, id: &TenantId) -> Result<Option<Actor>, Error> {
            tenant_creator_of(&self.pool, id, "get tenant creator").await
        }

        async fn tenant_enrollment_token(&self, id: &TenantId) -> Result<Option<String>, Error> {
            const OP: &str = "get enrollment token";
            let row: Option<(String,)> =
                mttx_sql::query_as("SELECT enrollment_token FROM tenants WHERE id = ?")
                    .bind(id.as_str())
                    .fetch_optional(&self.pool)
                    .await
                    .db(OP)?;
            Ok(row.map(|(token,)| token))
        }

        async fn tenant_services_allowance(&self, id: &TenantId) -> Result<Option<String>, Error> {
            const OP: &str = "get tenant services allowance";
            let row: Option<(Option<String>,)> =
                mttx_sql::query_as("SELECT services_allowance FROM tenants WHERE id = ?")
                    .bind(id.as_str())
                    .fetch_optional(&self.pool)
                    .await
                    .db(OP)?;
            Ok(row.and_then(|(allowance,)| allowance))
        }

        async fn tenant_services_allowance_set(
            &self,
            id: &TenantId,
            allowance: &str,
        ) -> Result<bool, Error> {
            const OP: &str = "set tenant services allowance";
            let result = mttx_sql::query("UPDATE tenants SET services_allowance = ? WHERE id = ?")
                .bind(allowance)
                .bind(id.as_str())
                .execute(&self.pool)
                .await
                .db(OP)?;
            Ok(result.rows_affected() > 0)
        }

        async fn tenant_delete(&self, id: &TenantId) -> Result<TenantDelete, Error> {
            const OP: &str = "delete tenant";
            let now = self.clock.now();
            let mut tx = begin_tx(&self.pool, OP).await?;
            let sql = format!("SELECT {TENANT_COLUMNS}, purge_started_at FROM tenants WHERE id = ?{}", row_lock_clause());
            let row: Option<(String, String, String, Option<i64>, Option<String>, Option<String>, Option<String>, Option<String>)> =
                mttx_sql::query_as(sql.as_str())
                    .bind(id.as_str())
                    .fetch_optional(&mut *tx)
                    .await
                    .db(OP)?;
            let Some((id_text, name, created_at, active_version, deleted_at, domain, management_host, purge_started_at)) = row else {
                tx.rollback().await.db(OP)?;
                return Ok(TenantDelete::NotFound);
            };
            let state = match deleted_at.as_deref() {
                None => mttx_depot::machines::tenant::TenantState::Active,
                Some(value) => mttx_depot::machines::tenant::TenantState::Deleted {
                    at: decode_ts(value, OP)?,
                },
            };
            if purge_started_at.is_some() {
                tx.rollback().await.db(OP)?;
                return Ok(TenantDelete::NotFound);
            }
            let cx = mttx_depot::machines::machine_cx(now);
            let transition = match mttx_depot::machines::machine_run::<mttx_depot::machines::tenant::Tenant>(
                Some(&state),
                mttx_depot::machines::tenant::Event::Delete,
                &cx,
            ) {
                Ok(transition) => transition,
                Err(_) => {
                    tx.rollback().await.db(OP)?;
                    return Ok(TenantDelete::NotFound);
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| data_error(OP, "tenant delete produced no state".to_owned()))?;
            let next_deleted_at = match next {
                mttx_depot::machines::tenant::TenantState::Deleted { at } => *at,
                mttx_depot::machines::tenant::TenantState::Active => {
                    tx.rollback().await.db(OP)?;
                    return Ok(TenantDelete::NotFound);
                }
            };
            let result = mttx_sql::query(
                "UPDATE tenants SET deleted_at = ?
                 WHERE id = ? AND deleted_at IS NULL AND purge_started_at IS NULL",
            )
            .bind(encode_ts(next_deleted_at))
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if result.rows_affected() == 0 {
                tx.rollback().await.db(OP)?;
                return Ok(TenantDelete::NotFound);
            }
            let tenant = tenant_from_row(
                (id_text, name, created_at, active_version, Some(encode_ts(next_deleted_at)), domain, management_host),
                OP,
            )?;
            tx.commit().await.db(OP)?;
            Ok(TenantDelete::Deleted(tenant))
        }

        async fn tenant_restore(&self, id: &TenantId) -> Result<TenantRestore, Error> {
            const OP: &str = "restore tenant";
            let now = self.clock.now();
            let mut tx = begin_tx(&self.pool, OP).await?;
            let sql = format!("SELECT {TENANT_COLUMNS}, purge_started_at FROM tenants WHERE id = ?{}", row_lock_clause());
            let row: Option<(String, String, String, Option<i64>, Option<String>, Option<String>, Option<String>, Option<String>)> =
                mttx_sql::query_as(sql.as_str())
                    .bind(id.as_str())
                    .fetch_optional(&mut *tx)
                    .await
                    .db(OP)?;
            let Some((id_text, name, created_at, active_version, deleted_at, domain, management_host, purge_started_at)) = row else {
                tx.rollback().await.db(OP)?;
                return Ok(TenantRestore::NotFound);
            };
            let tenant = tenant_from_row(
                (id_text, name, created_at, active_version, deleted_at.clone(), domain, management_host),
                OP,
            )?;
            let Some(deleted_at_value) = deleted_at else {
                tx.rollback().await.db(OP)?;
                return Ok(TenantRestore::NotDeleted);
            };
            if purge_started_at.is_some() {
                tx.rollback().await.db(OP)?;
                return Ok(TenantRestore::Expired);
            }
            let state = mttx_depot::machines::tenant::TenantState::Deleted {
                at: decode_ts(&deleted_at_value, OP)?,
            };
            let cx = mttx_depot::machines::machine_cx(now);
            match mttx_depot::machines::machine_run::<mttx_depot::machines::tenant::Tenant>(
                Some(&state),
                mttx_depot::machines::tenant::Event::Restore,
                &cx,
            ) {
                Ok(_) => {}
                Err(mttx_depot::machines::tenant::Error::Expired) => {
                    tx.rollback().await.db(OP)?;
                    return Ok(TenantRestore::Expired);
                }
                Err(_) => {
                    tx.rollback().await.db(OP)?;
                    return Ok(TenantRestore::NotFound);
                }
            }
            let result = mttx_sql::query(
                "UPDATE tenants SET deleted_at = NULL WHERE id = ? AND deleted_at = ?",
            )
            .bind(id.as_str())
            .bind(&deleted_at_value)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if result.rows_affected() == 0 {
                tx.rollback().await.db(OP)?;
                return Ok(TenantRestore::Expired);
            }
            tx.commit().await.db(OP)?;
            Ok(TenantRestore::Restored(Tenant {
                deleted_at: None,
                restore_by: None,
                ..tenant
            }))
        }

        async fn tenant_purge_finish(&self, id: &TenantId, now: Timestamp) -> Result<bool, Error> {
            const OP: &str = "finish tenant purge";
            let mut tx = begin_tx(&self.pool, OP).await?;
            let sql = format!("SELECT deleted_at FROM tenants WHERE id = ?{}", row_lock_clause());
            let row: Option<(Option<String>,)> = mttx_sql::query_as(sql.as_str())
                .bind(id.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
            let Some((deleted_at,)) = row else {
                tx.rollback().await.db(OP)?;
                return Ok(false);
            };
            let Some(deleted_at_value) = deleted_at else {
                tx.rollback().await.db(OP)?;
                return Ok(false);
            };
            let state = mttx_depot::machines::tenant::TenantState::Deleted {
                at: decode_ts(&deleted_at_value, OP)?,
            };
            let cx = mttx_depot::machines::machine_cx(now);
            match mttx_depot::machines::machine_run::<mttx_depot::machines::tenant::Tenant>(
                Some(&state),
                mttx_depot::machines::tenant::Event::Purge,
                &cx,
            ) {
                Ok(_) => {}
                Err(_) => {
                    tx.rollback().await.db(OP)?;
                    return Ok(false);
                }
            }
            const PURGE_STATEMENTS: &[&str] = &[
                "DELETE FROM apple_apns_requests WHERE tenant_id = ?",
                "DELETE FROM apple_commands WHERE tenant_id = ?",
                "DELETE FROM apple_issued_certificates WHERE tenant_id = ?",
                "DELETE FROM apple_ca WHERE tenant_id = ?",
                "DELETE FROM apple_user_channels WHERE tenant_id = ?",
                "DELETE FROM deployment_activations WHERE tenant_id = ?",
                "DELETE FROM deployment_secret_refs WHERE tenant_id = ?",
                "DELETE FROM deployment_files WHERE tenant_id = ?",
                "DELETE FROM deployment_android WHERE tenant_id = ?",
                "DELETE FROM device_actions WHERE tenant_id = ?",
                "DELETE FROM wake_rows WHERE tenant_id = ?",
                "DELETE FROM devices WHERE tenant_id = ?",
                "DELETE FROM tenant_grants WHERE tenant_id = ?",
                "DELETE FROM android_manifests WHERE tenant_id = ?",
                "DELETE FROM android_declarations WHERE tenant_id = ?",
                "DELETE FROM android_policies WHERE tenant_id = ?",
                "DELETE FROM deployments WHERE tenant_id = ?",
                "DELETE FROM secret_versions WHERE tenant_id = ?",
                "DELETE FROM secret_names WHERE tenant_id = ?",
                "DELETE FROM files WHERE tenant_id = ?",
            ];
            for sql in PURGE_STATEMENTS {
                mttx_sql::query(*sql)
                    .bind(id.as_str())
                    .execute(&mut *tx)
                    .await
                    .db(OP)?;
            }
            let result = mttx_sql::query(
                "DELETE FROM tenants WHERE id = ? AND deleted_at = ?",
            )
            .bind(id.as_str())
            .bind(&deleted_at_value)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if result.rows_affected() == 0 {
                tx.rollback().await.db(OP)?;
                return Ok(false);
            }
            tx.commit().await.db(OP)?;
            Ok(true)
        }

        async fn session_create(&self, session: NewSession) -> Result<(), Error> {
            const OP: &str = "create session";
            let secret = session.secret_sha256.to_vec();
            let created_at = encode_ts(session.created_at);
            let checked_at = encode_ts(session.claims_checked_at);
            mttx_sql::query(
                "INSERT INTO sessions (id, secret_sha256, jkt, provider, origin, subject, email, claims, claims_checked_at, idp_refresh_token, created_at, revoked_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)",
            )
            .bind(session.id.as_str())
            .bind(secret)
            .bind(session.jkt)
            .bind(session.provider)
            .bind(session.origin)
            .bind(session.subject)
            .bind(session.email.map(|email| email.as_str().to_owned()))
            .bind(session.claims)
            .bind(checked_at)
            .bind(session.idp_refresh_token)
            .bind(created_at)
            .execute(&self.pool)
            .await
            .db(OP)?;
            Ok(())
        }

        async fn session_by_secret(
            &self,
            secret_sha256: &[u8; 32],
        ) -> Result<Option<SessionRecord>, Error> {
            const OP: &str = "find session by secret";
            let row = mttx_sql::query(format!(
                "SELECT {SESSION_RECORD_COLUMNS} FROM sessions WHERE secret_sha256 = ?"
            ))
            .bind(secret_sha256.to_vec())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
            row.as_ref().map(|row| session_record_from_row(row, OP)).transpose()
        }

        async fn session_get(&self, id: &SessionId) -> Result<Option<SessionRecord>, Error> {
            const OP: &str = "get session";
            let row = mttx_sql::query(format!(
                "SELECT {SESSION_RECORD_COLUMNS} FROM sessions WHERE id = ?"
            ))
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
            row.as_ref().map(|row| session_record_from_row(row, OP)).transpose()
        }

        async fn session_refresh_claims(
            &self,
            id: &SessionId,
            expected: Timestamp,
            update: SessionClaimsUpdate,
        ) -> Result<bool, Error> {
            const OP: &str = "refresh session claims";
            let result = mttx_sql::query(
                "UPDATE sessions SET claims = ?, email = ?, claims_checked_at = ?, idp_refresh_token = COALESCE(?, idp_refresh_token)
                 WHERE id = ? AND claims_checked_at = ? AND revoked_at IS NULL",
            )
            .bind(update.claims)
            .bind(update.email.map(|email| email.as_str().to_owned()))
            .bind(encode_ts(update.claims_checked_at))
            .bind(update.idp_refresh_token)
            .bind(id.as_str())
            .bind(encode_ts(expected))
            .execute(&self.pool)
            .await
            .db(OP)?;
            Ok(result.rows_affected() == 1)
        }

        async fn session_revoke(&self, id: &SessionId, now: Timestamp) -> Result<bool, Error> {
            const OP: &str = "revoke session";
            let result = mttx_sql::query(
                "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
            )
            .bind(encode_ts(now))
            .bind(id.as_str())
            .execute(&self.pool)
            .await
            .db(OP)?;
            Ok(result.rows_affected() == 1)
        }

        async fn session_purge(&self, claims_checked_before: Timestamp) -> Result<u64, Error> {
            const OP: &str = "purge sessions";
            let result = mttx_sql::query(
                "DELETE FROM sessions WHERE revoked_at IS NOT NULL OR claims_checked_at < ?",
            )
            .bind(encode_ts(claims_checked_before))
            .execute(&self.pool)
            .await
            .db(OP)?;
            Ok(result.rows_affected())
        }


        async fn tenant_grants_lookup(&self, lookup_hashes: &[[u8; 32]]) -> Result<Vec<TenantId>, Error> {
            const OP: &str = "look up tenant grants";
            let mut tenants = std::collections::BTreeSet::new();
            for hash in lookup_hashes {
                let rows: Vec<(String,)> = mttx_sql::query_as(
                    "SELECT tenant_id FROM tenant_grants WHERE lookup_hash = ?",
                )
                .bind(hash.to_vec())
                .fetch_all(&self.pool)
                .await
                .db(OP)?;
                for (tenant,) in rows {
                    tenants.insert(TenantId::parse(&tenant).db(OP)?);
                }
            }
            Ok(tenants.into_iter().collect())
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

        async fn secret_detail(
        &self,
        tenant: &TenantId,
        name: &SecretName,
    ) -> Result<Option<SecretDetail>, Error> {
        const OP: &str = "get secret";
        let Some(secret) = self
            .secret_list(tenant, true)
            .await?
            .into_iter()
            .find(|secret| &secret.name == name)
        else {
            return Ok(None);
        };
        let rows: Vec<(i64, String, Option<String>, Option<String>)> = mttx_sql::query_as(
            "SELECT version, created_at, created_by, deleted_at FROM secret_versions
             WHERE tenant_id = ? AND name = ?
             ORDER BY version",
        )
        .bind(tenant.as_str())
        .bind(name.as_str())
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let references: Vec<(i64, i64)> = mttx_sql::query_as(
            "SELECT version, deployment FROM deployment_secret_refs
             WHERE tenant_id = ? AND name = ?
             ORDER BY version, deployment",
        )
        .bind(tenant.as_str())
        .bind(name.as_str())
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let mut versions = Vec::with_capacity(rows.len());
        for (version, created_at, created_by, deleted_at) in rows {
            let number = u32::try_from(version)
                .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
            let mut deployments = Vec::new();
            for (_, deployment) in references.iter().filter(|(referenced, _)| *referenced == version) {
                let deployment = u32::try_from(*deployment)
                    .map_err(|_| data_error(OP, format!("invalid deployment version {deployment}")))?;
                deployments.push(
                    DeploymentVersion::new(deployment)
                        .map_err(|error| data_error(OP, error.to_string()))?,
                );
            }
            versions.push(SecretVersionDetail {
                version: number,
                created_at: decode_ts(&created_at, OP)?,
                created_by: created_by
                    .map(|created_by| decode_actor(&created_by, OP))
                    .transpose()?,
                deleted_at: opt_ts(deleted_at, OP)?,
                deployments,
            });
        }
        Ok(Some(SecretDetail { secret, versions }))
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
                (tenant_id, version, base_version, config_sha256, message, created_at, created_by, warnings)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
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
            state: DeploymentState::Pending,
            base,
            message,
            created_at,
            created_by: created_by.clone(),
            activations: Vec::new(),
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
                &format!(
                    "SELECT {DEPLOYMENT_COLUMNS} FROM deployments
                     WHERE tenant_id = ? AND version < ?
                     ORDER BY version DESC
                     LIMIT ?"
                ),
            )
            .bind(tenant.as_str())
            .bind(i64::from(cursor.get()))
            .bind(fetch_limit)
            .fetch_all(&self.pool)
            .await
            .db(OP)?,
            None => mttx_sql::query_as(
                &format!(
                    "SELECT {DEPLOYMENT_COLUMNS} FROM deployments
                     WHERE tenant_id = ?
                     ORDER BY version DESC
                     LIMIT ?"
                ),
            )
            .bind(tenant.as_str())
            .bind(fetch_limit)
            .fetch_all(&self.pool)
            .await
            .db(OP)?,
        };

        let mut page_rows = Vec::new();
        let mut has_more = false;
        for (index, row) in rows.into_iter().enumerate() {
            if index == limit as usize {
                has_more = true;
                break;
            }
            page_rows.push(row);
        }
        let versions: Vec<i64> = page_rows.iter().map(|row| row.0).collect();
        let mut activations = activations_of(&self.pool, tenant, &versions, OP).await?;
        let mut items = Vec::new();
        for row in page_rows {
            let logged = activations.remove(&row.0).unwrap_or_default();
            items.push(deployment_from_row(row, active, logged, OP)?);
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
        let sql = format!("SELECT {DEPLOYMENT_COLUMNS} FROM deployments WHERE tenant_id = ? AND version = ?");
        let row: Option<DeploymentRow> = mttx_sql::query_as(sql.as_str())
            .bind(tenant.as_str())
            .bind(i64::from(version.get()))
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let mut logged = activations_of(&self.pool, tenant, &[i64::from(version.get())], OP).await?;
        let deployment = deployment_from_row(
            row,
            active,
            logged.remove(&i64::from(version.get())).unwrap_or_default(),
            OP,
        )?;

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
        approved_by: &Actor,
        plan: ActivationPlan,
    ) -> Result<DeploymentApprove, Error> {
        const OP: &str = "approve deployment";
        let now_text = encode_ts(self.clock.now());
        let actor_json = serde_json::to_string(approved_by).db(OP)?;
        let version_value = i64::from(version.get());
        let ActivationPlan {
            force,
            grants,
            domain,
            management_host,
            warnings: planned_warnings,
        } = plan;
        let mut tx = begin_tx(&self.pool, OP).await?;

        let sql = format!("SELECT {DEPLOYMENT_COLUMNS} FROM deployments WHERE tenant_id = ? AND version = ?");
        let row: Option<DeploymentRow> = mttx_sql::query_as(sql.as_str())
            .bind(tenant.as_str())
            .bind(version_value)
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        let Some(row) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotFound);
        };
        let (active_row,): (Option<i64>,) = match mttx_sql::query_as(
            "SELECT active_version FROM tenants WHERE id = ? AND deleted_at IS NULL",
        )
        .bind(tenant.as_str())
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?
        {
            Some(active) => active,
            None => {
                tx.rollback().await.db(OP)?;
                return Ok(DeploymentApprove::NotFound);
            }
        };
        if active_row == Some(version_value) {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::AlreadyActive);
        }

        let (previous_activations,): (i64,) = mttx_sql::query_as(
            "SELECT COUNT(*) FROM deployment_activations WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .fetch_one(&mut *tx)
        .await
        .db(OP)?;
        let base_version = row.1;
        let mut warnings = decode_warnings(row.5.clone(), OP)?;
        if previous_activations == 0 && base_version != active_row {
            warnings.push(stale_base_warning(
                opt_version(base_version, OP)?,
                opt_version(active_row, OP)?,
            ));
        }
        warnings.extend(planned_warnings);
        if !warnings.is_empty() && !force {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::Warnings(warnings));
        }

        if let Some(domain) = domain.as_deref() {
            let taken: Option<(String,)> = mttx_sql::query_as(
                "SELECT id FROM tenants WHERE domain = ? AND id <> ?",
            )
            .bind(domain)
            .bind(tenant.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
            if taken.is_some() {
                tx.rollback().await.db(OP)?;
                return Ok(DeploymentApprove::DomainTaken);
            }
        }
        if let Some(host) = management_host.as_deref() {
            let taken: Option<(String,)> = mttx_sql::query_as(
                "SELECT id FROM tenants WHERE management_host = ? AND id <> ?",
            )
            .bind(host)
            .bind(tenant.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
            if taken.is_some() {
                tx.rollback().await.db(OP)?;
                return Ok(DeploymentApprove::DomainTaken);
            }
        }

        let moved = mttx_sql::query(
            "UPDATE tenants SET active_version = ?, domain = ?, management_host = ?
             WHERE id = ? AND deleted_at IS NULL
               AND ((active_version IS NULL AND ? IS NULL) OR active_version = ?)",
        )
        .bind(version_value)
        .bind(domain.as_deref())
        .bind(management_host.as_deref())
        .bind(tenant.as_str())
        .bind(active_row)
        .bind(active_row)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if moved.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::Conflict);
        }

        replace_grant_rows(&mut tx, tenant, &grants, OP).await?;
        append_activation(&mut tx, tenant, version_value, &actor_json, &now_text, OP).await?;
        wake_devices_for_new_version(&mut tx, tenant, &now_text, OP).await?;
        tx.commit().await.db(OP)?;

        match self.deployment_get(tenant, version).await? {
            Some(detail) => Ok(DeploymentApprove::Approved(detail.deployment)),
            None => Ok(DeploymentApprove::NotFound),
        }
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



        async fn tenant_find_by_domain(&self, domain: &str) -> Result<Option<Tenant>, Error> {
        const OP: &str = "find tenant by domain";
        let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE domain = ? AND deleted_at IS NULL");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(domain)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }


        async fn tenant_find_by_host(&self, host: &str) -> Result<Option<Tenant>, Error> {
        const OP: &str = "find tenant by host";
        let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE management_host = ? AND deleted_at IS NULL");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(host)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        if let Some(row) = row {
            return tenant_from_row(row, OP).map(Some);
        }
        let Some(domain) = host.strip_prefix(mttx_domain::WINDOWS_DISCOVERY_HOST_PREFIX) else {
            return Ok(None);
        };
        let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE domain = ? AND deleted_at IS NULL");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(domain)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

        async fn tenant_get_by_enrollment_token(&self, token: &str) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant by enrollment token";
        let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE enrollment_token = ? AND deleted_at IS NULL");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(token)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

        async fn tenant_enrollment_token_rotate(&self, id: &TenantId, token: &str) -> Result<bool, Error> {
        const OP: &str = "rotate enrollment token";
        let result = mttx_sql::query("UPDATE tenants SET enrollment_token = ? WHERE id = ? AND deleted_at IS NULL")
            .bind(token)
            .bind(id.as_str())
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

        async fn device_get_any(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
    ) -> Result<Option<StoredDevice>, Error> {
        const OP: &str = "get device";
        load_any_device(&self.pool, tenant, id.as_str(), OP).await
    }

        async fn device_by_key(
        &self,
        tenant: &TenantId,
        public_key_spki: &str,
    ) -> Result<Option<DeviceRecord>, Error> {
        const OP: &str = "get device by key";
        load_device_by_key(&self.pool, tenant, public_key_spki, OP).await
    }

        async fn device_enroll(
        &self,
        enrollment: NewDeviceEnrollment,
    ) -> Result<DeviceEnrollOutcome, Error> {
        const OP: &str = "enroll device";
        let mut tx = begin_tx(&self.pool, OP).await?;
        // The tenant row lock serialises enrollments, so the device count and
        // the insert below see every device created before them.
        let tenant_sql = format!("SELECT 1 FROM tenants WHERE id = ?{}", row_lock_clause());
        mttx_sql::query_as::<(i64,)>(tenant_sql.as_str())
            .bind(enrollment.tenant_id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        if let Some(existing) = load_device_by_key(
            &mut *tx,
            &enrollment.tenant_id,
            &enrollment.device_public_key_spki,
            OP,
        )
        .await?
        {
            tx.rollback().await.db(OP)?;
            return Ok(classify_existing_device(existing, &enrollment.approval_id));
        }
        if enrollment.max_devices.is_some() {
            let counted = count_tenant_devices(&mut *tx, &enrollment.tenant_id, OP).await?;
            if !mttx_depot::admit(false, decode_u32(counted, OP)?, enrollment.max_devices) {
                tx.rollback().await.db(OP)?;
                return Ok(DeviceEnrollOutcome::LimitReached);
            }
        }
        let mut device = DeviceRecord {
            id: enrollment.device_id,
            tenant_id: enrollment.tenant_id,
            mode: enrollment.mode,
            state: DeviceState::Enrolled,
            facts: DeviceFacts::default(),
            manifest_token: None,
            last_status_token: None,
            statuses: Vec::new(),
            last_error: None,
            device_public_key_spki: enrollment.device_public_key_spki,
            approval_id: enrollment.approval_id,
            request_sequence: 0,
            enrolled_user: enrollment.enrolled_user,
            enrolled_at: enrollment.now,
            last_check_in_at: None,
            created_at: enrollment.now,
            version: 0,
        };
        let cx = mttx_depot::machines::machine_cx(enrollment.now);
        let transition = mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
            None,
            mttx_depot::machines::device::Event::EnrollAndroid {
                data: AndroidPlatformState {
                    created_at: Some(enrollment.now),
                    ..AndroidPlatformState::default()
                },
            },
            &cx,
        )
        .map_err(|_| data_error(OP, "Android enrollment was refused".to_owned()))?;
        if let Some(state) = transition.to() {
            apply_android_machine_state(&mut device, state)?;
        }
        insert_device(&mut *tx, &device, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(DeviceEnrollOutcome::Enrolled(device))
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
        let mut sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ? AND platform = 'android'");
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

        async fn device_list_all(
        &self,
        tenant: &TenantId,
        filter: DeviceListFilter,
    ) -> Result<DeviceListPage, Error> {
        const OP: &str = "list devices";
        let limit = i64::from(filter.limit.clamp(1, 100));
        let mut sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ?");
        if filter.platform.is_some() {
            sql.push_str(" AND platform = ?");
        }
        if filter.mode.is_some() {
            sql.push_str(" AND mode = ?");
        }
        if filter.state.is_some() {
            sql.push_str(" AND state = ?");
        }
        if filter.search.is_some() {
            sql.push_str(
                " AND (INSTR(LOWER(id), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(hardware_id, '')), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(serial_number, '')), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(name, '')), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(model, '')), LOWER(?)) > 0
                    OR INSTR(LOWER(facts), LOWER(?)) > 0)",
            );
        }
        if filter.cursor.is_some() {
            sql.push_str(" AND id > ?");
        }
        sql.push_str(" ORDER BY id ASC LIMIT ?");
        let mut query = mttx_sql::query(sql.as_str()).bind(tenant.as_str());
        if let Some(platform) = filter.platform {
            query = query.bind(platform.as_str());
        }
        if let Some(mode) = filter.mode {
            query = query.bind(mode.as_str());
        }
        if let Some(state) = filter.state {
            query = query.bind(state.as_str());
        }
        if let Some(search) = &filter.search {
            for _ in 0..6 {
                query = query.bind(search.as_str());
            }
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
            items.push(stored_device_from_row(row, OP)?);
        }
        let next_cursor = if has_more {
            match items.last() {
                Some(StoredDevice::Android(device)) => Some(device.id.clone()),
                Some(StoredDevice::Apple(device)) => Some(DeviceId::new(device.id.clone())),
                None => None,
            }
        } else {
            None
        };
        Ok(DeviceListPage { items, next_cursor })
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
        let expected_version = device.version;

        for ack in &update.command_acks {
            let Some(record) = load_device_action(
                &mut *tx,
                &update.tenant_id,
                update.device_id.as_str(),
                ack.id.as_str(),
                OP,
            )
            .await?
            else {
                continue;
            };
            let event = mttx_depot::machines::device_action::Event::Acknowledged {
                outcome: ack.outcome,
                detail: ack.detail.clone(),
                at: update.now,
            };
            let Some(transition) = step_device_action(&record, event, update.now)? else {
                continue;
            };
            let next = transition
                .to()
                .ok_or_else(|| data_error(OP, "acknowledgement produced no state".to_owned()))?
                .clone();
            write_device_action_state(&mut *tx, &record, &next, OP).await?;
            if matches!(record.action_type.as_str(), "unenroll" | "wipe") {
                match ack.outcome {
                    CommandOutcome::Received => {
                        if device.state == DeviceState::Enrolled {
                            let _ = step_android_device_state(
                                &mut device,
                                mttx_depot::machines::device::Event::StartUnenroll,
                                update.now,
                                OP,
                            )?;
                        }
                    }
                    CommandOutcome::Completed => {
                        let _ = step_android_device_state(
                            &mut device,
                            mttx_depot::machines::device::Event::UnenrollCompleted,
                            update.now,
                            OP,
                        )?;
                    }
                    CommandOutcome::Failed | CommandOutcome::Unsupported => {
                        if device.state == DeviceState::Unenrolling {
                            let _ = step_android_device_state(
                                &mut device,
                                mttx_depot::machines::device::Event::UnenrollReverted,
                                update.now,
                                OP,
                            )?;
                        }
                    }
                }
            }
        }

        apply_sync_metadata(&mut device, &update);

        let command_sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
             WHERE tenant_id = ? AND device_id = ?
               AND action_type IN ('sync', 'unenroll', 'wipe', 'restart', 'lock')
               AND state IN ('queued', 'delivered')
               AND cancelled_at IS NULL AND completed_at IS NULL AND failed_at IS NULL
               AND acknowledged_at IS NULL
             ORDER BY requested_at, id"
        );
        let command_rows = mttx_sql::query(command_sql.as_str())
            .bind(update.tenant_id.as_str())
            .bind(update.device_id.as_str())
            .fetch_all(&mut *tx)
            .await
            .db(OP)?;
        let command_records = command_rows
            .iter()
            .map(|row| device_action_from_row(row, OP))
            .collect::<Result<Vec<_>, _>>()?;
        let mut commands = Vec::with_capacity(command_records.len());
        for record in &command_records {
            if record.state == CommandState::Queued {
                let event = mttx_depot::machines::device_action::Event::Delivered {
                    at: update.now,
                };
                if let Some(transition) = step_device_action(record, event, update.now)? {
                    let next = transition
                        .to()
                        .ok_or_else(|| data_error(OP, "delivery produced no state".to_owned()))?
                        .clone();
                    write_device_action_state(&mut *tx, record, &next, OP).await?;
                }
            }
            let id = CommandId::new(record.id.clone());
            let command = match record.action_type.as_str() {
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
        write_device_mutable(&mut *tx, &device, expected_version, OP).await?;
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        // Lock the device row so two requests cannot both find no pending
        // action of this type and queue duplicates.
        let lock = row_lock_clause();
        let exists_sql = format!(
            "SELECT platform FROM devices WHERE tenant_id = ? AND id = ?{lock}"
        );
        let exists: Option<(String,)> = mttx_sql::query_as(exists_sql.as_str())
            .bind(tenant_id.as_str())
            .bind(device_id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        let Some((device_platform,)) = exists else {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCreateOutcome::DeviceNotFound);
        };
        if decode_device_platform(device_platform.as_str(), OP)? != platform {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCreateOutcome::DeviceNotFound);
        }
        let pending_sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
             WHERE tenant_id = ? AND device_id = ? AND action_type = ?
               AND state NOT IN ('completed', 'failed', 'cancelled')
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
        let cx = mttx_depot::machines::machine_cx(requested_at);
        let created = mttx_depot::machines::machine_run::<mttx_depot::machines::device_action::DeviceAction>(
            None,
            mttx_depot::machines::device_action::Event::Create,
            &cx,
        )
        .map_err(|_| data_error(OP, "device action creation was refused".to_owned()))?;
        let created_state = created
            .to()
            .ok_or_else(|| data_error(OP, "device action creation produced no state".to_owned()))?;
        let created_status = created_state.status().as_str();
        let created_data = created_state.encode_data();
        mttx_sql::query(
            "INSERT INTO device_actions
                (id, tenant_id, device_id, action_type, parameters, encrypted_secret,
                 requested_at, requested_by, delivered_at, acknowledged_at, completed_at,
                 cancelled_at, failed_at, error, state, state_data, version)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, NULL, NULL, NULL, ?, ?, 0)",
        )
        .bind(id.as_str())
        .bind(tenant_id.as_str())
        .bind(device_id.as_str())
        .bind(action_type.as_str())
        .bind(parameters.as_str())
        .bind(encrypted_secret.as_deref())
        .bind(encode_ts(requested_at))
        .bind(requested_by.as_str())
        .bind(created_status)
        .bind(created_data.as_str())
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

        async fn device_action_page(
        &self,
        tenant: &TenantId,
        device_id: &str,
        filter: DeviceActionListFilter,
    ) -> Result<DeviceActionPage, Error> {
        const OP: &str = "list device action page";
        let limit = i64::from(filter.limit.clamp(1, 100));
        let mut sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions WHERE tenant_id = ? AND device_id = ?"
        );
        if filter.state.is_some() {
            sql.push_str(" AND state = ?");
        }
        if filter.cursor.is_some() {
            sql.push_str(" AND (requested_at < ? OR (requested_at = ? AND id < ?))");
        }
        sql.push_str(" ORDER BY requested_at DESC, id DESC LIMIT ?");
        let mut query = mttx_sql::query(sql.as_str())
            .bind(tenant.as_str())
            .bind(device_id);
        if let Some(state) = filter.state {
            query = query.bind(state.as_str());
        }
        if let Some(cursor) = &filter.cursor {
            let requested_at = encode_ts(cursor.requested_at);
            query = query
                .bind(requested_at.clone())
                .bind(requested_at)
                .bind(cursor.id.as_str());
        }
        query = query.bind(limit + 1);
        let rows = query.fetch_all(&self.pool).await.db(OP)?;
        let mut items = Vec::new();
        let mut has_more = false;
        for row in &rows {
            if items.len() == limit as usize {
                has_more = true;
                break;
            }
            items.push(device_action_from_row(row, OP)?);
        }
        let next_cursor = if has_more {
            items.last().map(|record: &DeviceActionRecord| record.id.clone())
        } else {
            None
        };
        Ok(DeviceActionPage { items, next_cursor })
    }

        async fn device_action_pending_counts(
        &self,
        tenant: &TenantId,
        device_ids: &[String],
    ) -> Result<std::collections::BTreeMap<String, u32>, Error> {
        const OP: &str = "count pending device actions";
        if device_ids.is_empty() {
            return Ok(std::collections::BTreeMap::new());
        }
        let placeholders = vec!["?"; device_ids.len()].join(", ");
        let sql = format!(
            "SELECT device_id, COUNT(*) FROM device_actions
             WHERE tenant_id = ? AND device_id IN ({placeholders})
               AND state IN ('queued', 'delivered', 'acknowledged')
             GROUP BY device_id"
        );
        let mut query = mttx_sql::query(sql.as_str()).bind(tenant.as_str());
        for device_id in device_ids {
            query = query.bind(device_id.as_str());
        }
        let rows = query.fetch_all(&self.pool).await.db(OP)?;
        let mut counts = std::collections::BTreeMap::new();
        for row in &rows {
            let device_id = row_text(row, 0, OP)?.to_owned();
            let count: i64 = row.get(1).db(OP)?;
            let count = u32::try_from(count)
                .map_err(|_| data_error(OP, format!("invalid pending action count {count}")))?;
            counts.insert(device_id, count);
        }
        Ok(counts)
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
        let event = mttx_depot::machines::device_action::Event::Cancel { at: now };
        let Some(transition) = step_device_action(&record, event, now)? else {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceActionCancelOutcome::InvalidState(record));
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "cancel produced no state".to_owned()))?
            .clone();
        write_device_action_state(&mut *tx, &record, &next, OP).await?;
        if record.platform == DevicePlatform::Apple {
            let sql = format!(
                "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands
                 WHERE tenant_id = ? AND state IN ('queued', 'delivered')
                   AND (device_action_id = ? OR id = ?)"
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant.as_str())
                .bind(id)
                .bind(id)
                .fetch_all(&mut *tx)
                .await
                .db(OP)?;
            let commands = rows
                .iter()
                .map(|row| apple_command_from_row(row, OP))
                .collect::<Result<Vec<_>, _>>()?;
            for command in commands {
                let state = apple_command_machine_state(&command)?;
                let cx = mttx_depot::machines::machine_cx(now);
                let transition = mttx_depot::machines::machine_run::<
                    mttx_depot::machines::apple_command::AppleCommand,
                >(
                    Some(&state),
                    mttx_depot::machines::apple_command::Event::Cancel,
                    &cx,
                );
                let Ok(transition) = transition else {
                    continue;
                };
                match transition.to() {
                    Some(next) => {
                        write_apple_command_state(&mut *tx, &command, next, OP).await?;
                    }
                    None => {
                        let deleted = mttx_sql::query(
                            "DELETE FROM apple_commands WHERE tenant_id = ? AND id = ? AND version = ?",
                        )
                        .bind(tenant.as_str())
                        .bind(command.id.as_str())
                        .bind(command.version as i64)
                        .execute(&mut *tx)
                        .await
                        .db(OP)?;
                        if deleted.rows_affected() == 0 {
                            return Err(data_error(OP, "Apple command changed concurrently".to_owned()));
                        }
                    }
                }
            }
        }
        let updated = load_device_action(&mut *tx, tenant, device_id, id, OP)
            .await?
            .ok_or_else(|| data_error(OP, "cancelled device action disappeared".to_owned()))?;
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
             WHERE tenant_id = ? AND device_id = ? AND action_type = ?
               AND EXISTS (
                   SELECT 1 FROM devices d
                   WHERE d.tenant_id = device_actions.tenant_id
                     AND d.id = device_actions.device_id
                     AND d.platform = ?
               )
               AND state NOT IN ('completed', 'failed', 'cancelled')
             ORDER BY requested_at ASC, id ASC{}",
            row_lock_clause()
        );
        let rows = mttx_sql::query(sql.as_str())
            .bind(tenant.as_str())
            .bind(device_id)
            .bind(action_type)
            .bind(platform.as_str())
            .fetch_all(&mut *tx)
            .await
            .db(OP)?;
        let records = rows
            .iter()
            .map(|row| device_action_from_row(row, OP))
            .collect::<Result<Vec<_>, _>>()?;
        let mut ids = Vec::with_capacity(records.len());
        for record in &records {
            let event = mttx_depot::machines::device_action::Event::CheckedIn { at: now };
            if let Some(transition) = step_device_action(record, event, now)? {
                let next = transition
                    .to()
                    .ok_or_else(|| data_error(OP, "check-in produced no state".to_owned()))?
                    .clone();
                write_device_action_state(&mut *tx, record, &next, OP).await?;
            }
            ids.push(record.id.clone());
        }
        let mut updated = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(record) = load_device_action(&mut *tx, tenant, device_id, &id, OP).await? {
                updated.push(record);
            }
        }
        tx.commit().await.db(OP)?;
        Ok(updated)
    }

        async fn device_action_mark_delivered(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        const OP: &str = "mark device action delivered";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(record) = load_device_action(&mut *tx, tenant, device_id, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let event = mttx_depot::machines::device_action::Event::Delivered { at: now };
        if let Some(transition) = step_device_action(&record, event, now)? {
            let next = transition
                .to()
                .ok_or_else(|| data_error(OP, "delivery produced no state".to_owned()))?
                .clone();
            write_device_action_state(&mut *tx, &record, &next, OP).await?;
        }
        let updated = load_device_action(&mut *tx, tenant, device_id, id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(updated)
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(record) = load_device_action(&mut *tx, tenant, device_id, id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let event = mttx_depot::machines::device_action::Event::Failed {
            code: error.to_owned(),
            at: now,
        };
        if let Some(transition) = step_device_action(&record, event, now)? {
            let next = transition
                .to()
                .ok_or_else(|| data_error(OP, "failure produced no state".to_owned()))?
                .clone();
            write_device_action_state(&mut *tx, &record, &next, OP).await?;
        }
        let updated = load_device_action(&mut *tx, tenant, device_id, id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(updated)
    }

        async fn device_delete(
        &self,
        tenant: &TenantId,
        platform: DevicePlatform,
        device_id: &str,
    ) -> Result<DeviceDeleteOutcome, Error> {
        const OP: &str = "delete device";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(String, String)> = mttx_sql::query_as(
            "SELECT platform, state FROM devices WHERE tenant_id = ? AND id = ?",
        )
        .bind(tenant.as_str())
        .bind(device_id)
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        let Some((row_platform, state)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceDeleteOutcome::NotFound);
        };
        let actual_platform = decode_device_platform(row_platform.as_str(), OP)?;
        if actual_platform != platform {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceDeleteOutcome::NotFound);
        }
        let still_managed = match actual_platform {
            DevicePlatform::Android => {
                let state = decode_device_state(state.as_str(), OP)?;
                !matches!(
                    state,
                    DeviceState::Unenrolled
                        | DeviceState::UnenrollUnconfirmed
                        | DeviceState::Revoked
                )
            }
            DevicePlatform::Apple => {
                let state = decode_apple_device_state(state.as_str(), OP)?;
                matches!(
                    state,
                    AppleDeviceState::Enrolled | AppleDeviceState::Unenrolling
                )
            }
        };
        if still_managed {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceDeleteOutcome::StillManaged);
        }
        mttx_sql::query("DELETE FROM apple_commands WHERE tenant_id = ? AND device_id = ?")
            .bind(tenant.as_str())
            .bind(device_id)
            .execute(&mut *tx)
            .await
            .db(OP)?;
        mttx_sql::query("DELETE FROM device_actions WHERE tenant_id = ? AND device_id = ?")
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
        mttx_sql::query(
            "DELETE FROM apple_issued_certificates WHERE tenant_id = ? AND device_id = ?",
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
        let result = mttx_sql::query("DELETE FROM devices WHERE tenant_id = ? AND id = ?")
            .bind(tenant.as_str())
            .bind(device_id)
            .execute(&mut *tx)
            .await
            .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeviceDeleteOutcome::NotFound);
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
        let expected_version = device.version;
        if !step_android_device_state(
            &mut device,
            mttx_depot::machines::device::Event::UnenrollCompleted,
            now,
            OP,
        )? {
            let current = load_device(&mut *tx, tenant, id, OP).await?;
            tx.commit().await.db(OP)?;
            return Ok(current);
        }
        let sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
             WHERE tenant_id = ? AND device_id = ?
               AND action_type IN ('unenroll', 'wipe')
               AND state NOT IN ('completed', 'failed', 'cancelled')"
        );
        let rows = mttx_sql::query(sql.as_str())
            .bind(tenant.as_str())
            .bind(id.as_str())
            .fetch_all(&mut *tx)
            .await
            .db(OP)?;
        let actions = rows
            .iter()
            .map(|row| device_action_from_row(row, OP))
            .collect::<Result<Vec<_>, _>>()?;
        for action in &actions {
            let event = mttx_depot::machines::device_action::Event::CheckedIn { at: now };
            if let Some(transition) = step_device_action(action, event, now)? {
                let next = transition
                    .to()
                    .ok_or_else(|| data_error(OP, "check-in produced no state".to_owned()))?
                    .clone();
                write_device_action_state(&mut *tx, action, &next, OP).await?;
            }
        }
        write_device_mutable(&mut *tx, &device, expected_version, OP).await?;
        let updated = load_device(&mut *tx, tenant, id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(updated)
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
        let expected_version = device.version;
        if !step_android_device_state(
            &mut device,
            mttx_depot::machines::device::Event::UnenrollCompleted,
            now,
            OP,
        )? {
            let current = load_device(&mut *tx, tenant, id, OP).await?;
            tx.commit().await.db(OP)?;
            return Ok(current);
        }
        let sql = format!(
            "SELECT {DEVICE_ACTION_COLUMNS} FROM device_actions
             WHERE tenant_id = ? AND device_id = ?
               AND action_type IN ('unenroll', 'wipe')
               AND state NOT IN ('completed', 'failed', 'cancelled')"
        );
        let rows = mttx_sql::query(sql.as_str())
            .bind(tenant.as_str())
            .bind(id.as_str())
            .fetch_all(&mut *tx)
            .await
            .db(OP)?;
        let actions = rows
            .iter()
            .map(|row| device_action_from_row(row, OP))
            .collect::<Result<Vec<_>, _>>()?;
        for action in &actions {
            let event = mttx_depot::machines::device_action::Event::CheckedIn { at: now };
            if let Some(transition) = step_device_action(action, event, now)? {
                let next = transition
                    .to()
                    .ok_or_else(|| data_error(OP, "check-in produced no state".to_owned()))?
                    .clone();
                write_device_action_state(&mut *tx, action, &next, OP).await?;
            }
        }
        write_device_mutable(&mut *tx, &device, expected_version, OP).await?;
        let updated = load_device(&mut *tx, tenant, id, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(updated)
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
             WHERE tenant_id = ? AND id = ? AND platform = 'android' AND request_sequence < ?",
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

        async fn ephemeral_take_if(
            &self,
            kind: &str,
            key: &str,
            expected_sha256: &Sha256,
            now: Timestamp,
        ) -> Result<bool, Error> {
            const OP: &str = "take ephemeral value if unchanged";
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
            let taken = match row {
                Some((Some(current), expires))
                    if expires > now_text && Sha256::from_bytes(&current) == *expected_sha256 =>
                {
                    mttx_sql::query("DELETE FROM ephemeral_values WHERE kind = ? AND `key` = ?")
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
        manifest_cutoff: Timestamp,
        unenroll_window_cutoff: Timestamp,
    ) -> Result<CleanupCounts, Error> {
        const OP: &str = "Android cleanup";
        let manifest_cutoff_text = encode_ts(manifest_cutoff);
        let window_cutoff = encode_ts(unenroll_window_cutoff);
        let mut tx = begin_tx(&self.pool, OP).await?;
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
        .bind(&manifest_cutoff_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();

        let due: Vec<(String, String)> = mttx_sql::query_as(
            "SELECT tenant_id, id FROM devices
             WHERE platform = 'android' AND state = 'unenrolling'
               AND EXISTS (
                   SELECT 1 FROM device_actions a
                   WHERE a.tenant_id = devices.tenant_id AND a.device_id = devices.id
                     AND a.action_type IN ('unenroll', 'wipe')
                     AND a.cancelled_at IS NULL AND a.failed_at IS NULL
                     AND a.completed_at IS NULL
                     AND COALESCE(a.acknowledged_at, a.delivered_at, a.requested_at) < ?
               )",
        )
        .bind(&window_cutoff)
        .fetch_all(&mut *tx)
        .await
        .db(OP)?;
        for (tenant_text, device_text) in due {
            let tenant = TenantId::parse(&tenant_text).db(OP)?;
            let device_id = DeviceId::new(device_text);
            let Some(mut device) = load_device(&mut *tx, &tenant, &device_id, OP).await? else {
                continue;
            };
            let expected_version = device.version;
            if step_android_device_state(
                &mut device,
                mttx_depot::machines::device::Event::UnenrollUnconfirmed,
                now,
                OP,
            )? {
                write_device_mutable(&mut *tx, &device, expected_version, OP).await?;
            }
        }

        tx.commit().await.db(OP)?;
        Ok(CleanupCounts { manifests })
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

        async fn apple_device_list(
        &self,
        tenant: &TenantId,
        filter: AppleDeviceFilter,
    ) -> Result<AppleDevicePage, Error> {
        const OP: &str = "list Apple devices";
        let limit = i64::from(filter.limit.clamp(1, 100));
        let mut sql = format!(
            "SELECT {APPLE_DEVICE_COLUMNS} FROM devices
             WHERE tenant_id = ? AND platform = 'apple'"
        );
        if filter.state.is_some() {
            sql.push_str(" AND state = ?");
        }
        if filter.search.is_some() {
            sql.push_str(
                " AND (INSTR(LOWER(id), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(hardware_id, '')), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(serial_number, '')), LOWER(?)) > 0
                    OR INSTR(LOWER(COALESCE(name, '')), LOWER(?)) > 0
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
            "SELECT COUNT(*) FROM devices
             WHERE tenant_id = ? AND platform = 'apple' AND state IN ('enrolling', 'enrolled')",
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
    ) -> Result<AppleAuthenticateOutcome, Error> {
        const OP: &str = "authenticate Apple device";
        let lock = row_lock_clause();
        let mut tx = begin_tx(&self.pool, OP).await?;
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
        let already_active = existing.as_ref().is_some_and(|device| device.state.is_active());
        if input.tenant_max_devices.is_some() {
            let counted = count_tenant_devices(&mut *tx, &input.tenant_id, OP).await?;
            if !mttx_depot::admit(already_active, decode_u32(counted, OP)?, input.tenant_max_devices) {
                tx.rollback().await.db(OP)?;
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
            let cx = mttx_depot::machines::machine_cx(input.now);
            let transition = mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
                Some(&machine_state),
                mttx_depot::machines::device::Event::AuthenticateApple { apple },
                &cx,
            )
            .map_err(|_| data_error(OP, "Apple re-authentication was refused".to_owned()))?;
            let next = transition
                .to()
                .ok_or_else(|| data_error(OP, "re-authentication produced no state".to_owned()))?;
            apply_apple_machine_state(&mut record, next)?;
            let changed = write_apple_device_cas(&mut *tx, &record, previous_version, OP).await?;
            if changed == 0 {
                tx.rollback().await.db(OP)?;
                return Err(data_error(OP, "Apple device changed concurrently".to_owned()));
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
            let cx = mttx_depot::machines::machine_cx(input.now);
            let transition = mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
                None,
                mttx_depot::machines::device::Event::AuthenticateApple {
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
            insert_apple_device(&mut *tx, &record, OP).await?;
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let was_enrolling = record.state == AppleDeviceState::Enrolling;
        let cx = mttx_depot::machines::machine_cx(input.now);
        let event = mttx_depot::machines::device::Event::TokenUpdate {
            at: input.now,
            topic: input.topic,
            token: input.token,
            push_magic: input.push_magic,
            unlock_token: input.unlock_token,
        };
        let transition = match mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
            Some(&machine_state),
            event,
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                tx.rollback().await.db(OP)?;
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
        let changed = write_apple_device_cas(&mut *tx, &record, previous_version, OP).await?;
        if changed == 0 {
            tx.rollback().await.db(OP)?;
            return Err(data_error(OP, "Apple device changed concurrently".to_owned()));
        }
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(None);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let cx = mttx_depot::machines::machine_cx(now);
        let transition = match mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
            Some(&machine_state),
            mttx_depot::machines::device::Event::Checkout { at: now },
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                tx.rollback().await.db(OP)?;
                return Ok(None);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "checkout produced no state".to_owned()))?;
        apply_apple_machine_state(&mut record, next)?;
        record.last_check_in_at = Some(now);
        let changed = write_apple_device_cas(&mut *tx, &record, previous_version, OP).await?;
        if changed == 0 {
            tx.rollback().await.db(OP)?;
            return Err(data_error(OP, "Apple device changed concurrently".to_owned()));
        }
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let cx = mttx_depot::machines::machine_cx(now);
        let transition = match mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
            Some(&machine_state),
            mttx_depot::machines::device::Event::SetBootstrapToken { token },
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                tx.rollback().await.db(OP)?;
                return Ok(false);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "bootstrap token update produced no state".to_owned()))?;
        apply_apple_machine_state(&mut record, next)?;
        record.last_check_in_at = Some(now);
        let changed = write_apple_device_cas(&mut *tx, &record, previous_version, OP).await?;
        if changed == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        tx.commit().await.db(OP)?;
        Ok(true)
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
        let incoming: serde_json::Value = serde_json::from_str(facts).db(OP)?;
        if !incoming.is_object() {
            return Err(data_error(OP, "Apple device facts must be a JSON object".to_owned()));
        }
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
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
        write_apple_device(&mut *tx, &record, true, None, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

        async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device manifest";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        record.manifest_token = Some(manifest_token.clone());
        record.last_check_in_at = Some(now);
        write_apple_device(&mut *tx, &record, false, None, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

        async fn apple_device_touch(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "touch Apple device";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        record.last_check_in_at = Some(now);
        write_apple_device(&mut *tx, &record, false, None, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

        async fn apple_device_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<bool, Error> {
        const OP: &str = "clear Apple device push";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        let previous_version = record.version;
        let machine_state = apple_device_machine_state(&record)?;
        let cx = mttx_depot::machines::machine_cx(record.last_check_in_at.unwrap_or(record.created_at));
        let transition = match mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
            Some(&machine_state),
            mttx_depot::machines::device::Event::ClearPush,
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                tx.rollback().await.db(OP)?;
                return Ok(false);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "clearing push produced no state".to_owned()))?;
        apply_apple_machine_state(&mut record, next)?;
        let changed = write_apple_device_cas(&mut *tx, &record, previous_version, OP).await?;
        if changed == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        tx.commit().await.db(OP)?;
        Ok(true)
    }

        async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "set Apple device supervised";
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        record.supervised = Some(supervised);
        record.last_check_in_at = Some(now);
        write_apple_device(&mut *tx, &record, true, None, OP).await?;
        tx.commit().await.db(OP)?;
        Ok(true)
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
        let Some(mut existing) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(AppleDeviceStateUpdate::NotFound);
        };
        if existing.state == state && state == AppleDeviceState::Enrolling {
            tx.rollback().await.db(OP)?;
            return Ok(AppleDeviceStateUpdate::Updated(existing));
        }
        let event = match state {
            AppleDeviceState::Enrolling => {
                tx.rollback().await.db(OP)?;
                return Ok(AppleDeviceStateUpdate::InvalidTransition(existing));
            }
            AppleDeviceState::Unenrolling => mttx_depot::machines::device::Event::StartUnenroll,
            AppleDeviceState::Enrolled => mttx_depot::machines::device::Event::MarkEnrolled,
            AppleDeviceState::Unenrolled => mttx_depot::machines::device::Event::UnenrollCompleted,
            AppleDeviceState::Revoked => mttx_depot::machines::device::Event::Revoke,
        };
        let previous_version = existing.version;
        let machine_state = apple_device_machine_state(&existing)?;
        let cx = mttx_depot::machines::machine_cx(now);
        let transition = match mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
            Some(&machine_state),
            event,
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                tx.rollback().await.db(OP)?;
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
        let updated = write_apple_device_cas(&mut *tx, &existing, previous_version, OP).await?;
        if updated == 0 {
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

        async fn apple_device_mark_woken(
            &self,
            tenant: &TenantId,
            device_id: &str,
            now: Timestamp,
        ) -> Result<Option<AppleDeviceRecord>, Error> {
            const OP: &str = "mark Apple device woken";
            let mut tx = begin_tx(&self.pool, OP).await?;
            let Some(mut record) = load_apple_device(&mut *tx, tenant, device_id, OP).await? else {
                tx.rollback().await.db(OP)?;
                return Ok(None);
            };
            let previous_version = record.version;
            let machine_state = apple_device_machine_state(&record)?;
            let cx = mttx_depot::machines::machine_cx(now);
            let transition = match mttx_depot::machines::machine_run::<mttx_depot::machines::device::Device>(
                Some(&machine_state),
                mttx_depot::machines::device::Event::Woken { at: now },
                &cx,
            ) {
                Ok(transition) => transition,
                Err(_) => {
                    tx.rollback().await.db(OP)?;
                    return Ok(Some(record));
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| data_error(OP, "marking woken produced no state".to_owned()))?;
            apply_apple_machine_state(&mut record, next)?;
            let changed = write_apple_device_cas(&mut *tx, &record, previous_version, OP).await?;
            if changed == 0 {
                tx.rollback().await.db(OP)?;
                return Err(data_error(OP, "Apple device changed concurrently".to_owned()));
            }
            let record = load_apple_device(&mut *tx, tenant, device_id, OP).await?;
            tx.commit().await.db(OP)?;
            Ok(record)
        }

        async fn apple_push_due(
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
                 issued_at, expires_at, revoked_at, udid, serial_number, enrolled_user)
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
        .bind(record.binding.udid.as_str())
        .bind(record.binding.serial_number.as_str())
        .bind(encode_enrolled_user(record.binding.enrolled_user.as_ref(), OP)?.as_deref())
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
        let cx = mttx_depot::machines::machine_cx(command.created_at);
        let created = mttx_depot::machines::machine_run::<mttx_depot::machines::apple_command::AppleCommand>(
            None,
            mttx_depot::machines::apple_command::Event::Create,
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
        let mut tx = begin_tx(&self.pool, OP).await?;
        let Some(command) = load_apple_command(&mut *tx, tenant, command_id, OP).await? else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        let state = apple_command_machine_state(&command)?;
        let acknowledged = status.eq_ignore_ascii_case("acknowledged");
        let not_now = status.eq_ignore_ascii_case("notnow");
        let event = mttx_depot::machines::apple_command::Event::Complete {
            status: status.to_owned(),
            result: result.map(str::to_owned),
            acknowledged,
            not_now,
            at: now,
        };
        let cx = mttx_depot::machines::machine_cx(now);
        let transition = match mttx_depot::machines::machine_run::<mttx_depot::machines::apple_command::AppleCommand>(
            Some(&state),
            event,
            &cx,
        ) {
            Ok(transition) => transition,
            Err(_) => {
                tx.rollback().await.db(OP)?;
                return Ok(false);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "Apple command completion produced no state".to_owned()))?
            .clone();
        write_apple_command_state(&mut *tx, &command, &next, OP).await?;
        if !not_now {
            let action_id = command
                .device_action_id
                .as_deref()
                .unwrap_or(command.id.as_str());
            if let Some(action) =
                load_device_action(&mut *tx, tenant, &command.device_id, action_id, OP).await?
            {
                let action_event = if acknowledged {
                    mttx_depot::machines::device_action::Event::Acknowledged {
                        outcome: CommandOutcome::Completed,
                        detail: None,
                        at: now,
                    }
                } else {
                    mttx_depot::machines::device_action::Event::Acknowledged {
                        outcome: CommandOutcome::Failed,
                        detail: Some(result.unwrap_or(status).to_owned()),
                        at: now,
                    }
                };
                if let Some(action_transition) = step_device_action(&action, action_event, now)? {
                    let action_next = action_transition
                        .to()
                        .ok_or_else(|| data_error(OP, "Apple action completion produced no state".to_owned()))?
                        .clone();
                    write_device_action_state(&mut *tx, &action, &action_next, OP).await?;
                }
            }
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

}

    };
}
