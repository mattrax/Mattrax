use super::*;
use crate::machines::device::Device;
use crate::machines::device_action::DeviceAction;
use crate::machines::{Stored, step};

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

impl Stored<AppleDeviceRecord> for Device {
    fn load(record: &AppleDeviceRecord) -> Result<crate::machines::device::State, Error> {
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

    fn store(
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
            State::Unenrolled(channel) if channel.as_apple().is_some() => {
                AppleDeviceState::Unenrolled
            }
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
    .bind(state_data)
    .bind(delivered)
    .bind(acknowledged)
    .bind(result)
    .bind(&record.tenant_id)
    .bind(&record.id)
    .bind(record.version)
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

pub(super) async fn write_apple_device_cas<E>(
    executor: E,
    record: &mut AppleDeviceRecord,
) -> Result<bool, Error>
where
    E: mttx_sql::Executor,
{
    record.facts = apple_facts_with_metadata(record)?;
    record.enrolled_at = Some(record.enrolled_at.unwrap_or(record.created_at));
    let expected_version = record.version;
    let platform_state = encode_apple_platform_state(record)?;
    let result = mttx_sql::query(
        "UPDATE devices SET
            state = ?, version = version + 1, manifest_token = ?, hardware_id = ?,
            serial_number = ?, name = ?, model = ?, certificate_id = ?, enrolled_user = ?,
            enrolled_at = ?, last_check_in_at = ?, facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'apple' AND version = ?",
    )
    .bind(record.state)
    .bind(record.manifest_token.clone())
    .bind(&record.udid)
    .bind(record.serial_number.as_deref())
    .bind(record.device_name.as_deref())
    .bind(record.model.as_deref())
    .bind(record.certificate_id.as_deref())
    .bind(record.enrolled_user.clone().map(Json))
    .bind(record.enrolled_at.unwrap_or(record.created_at))
    .bind(record.last_check_in_at)
    .bind(record.facts.as_str())
    .bind(platform_state)
    .bind(&record.tenant_id)
    .bind(&record.id)
    .bind(expected_version)
    .execute(executor)
    .await?
    .rows_affected();
    if result == 0 {
        return Ok(false);
    }
    record.version = expected_version + 1;
    Ok(true)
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
        .bind(record.state)
        .bind(bump)
        .bind(record.manifest_token.clone())
        .bind(&record.udid)
        .bind(record.serial_number.as_deref())
        .bind(record.device_name.as_deref())
        .bind(record.model.as_deref())
        .bind(record.certificate_id.as_deref())
        .bind(record.enrolled_user.clone().map(Json))
        .bind(record.enrolled_at.unwrap_or(record.created_at))
        .bind(record.last_check_in_at)
        .bind(facts)
        .bind(platform_state)
        .bind(&record.tenant_id)
        .bind(&record.id);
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
    mttx_sql::query(
        "INSERT INTO devices
            (tenant_id, id, platform, state, version, request_sequence, manifest_token,
             approval_id, mode, hardware_id, public_key_spki, serial_number, name, model,
             certificate_id, enrolled_user, enrolled_at, last_check_in_at, facts, platform_state)
         VALUES (?, ?, 'apple', ?, 0, NULL, ?, NULL, NULL, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&record.tenant_id)
    .bind(&record.id)
    .bind(record.state)
    .bind(record.manifest_token.clone())
    .bind(&record.udid)
    .bind(record.serial_number.as_deref())
    .bind(record.device_name.as_deref())
    .bind(record.model.as_deref())
    .bind(record.certificate_id.as_deref())
    .bind(record.enrolled_user.clone().map(Json))
    .bind(record.enrolled_at.unwrap_or(record.created_at))
    .bind(record.last_check_in_at)
    .bind(facts)
    .bind(platform_state)
    .execute(executor)
    .await?;
    Ok(())
}

sql_row! {
    struct AppleCertificateRow {
        id: String,
        tenant_id: TenantId,
        device_id: Option<String>,
        serial: String,
        issuer_id: String,
        certificate_chain_pem: String,
        issued_at: Timestamp,
        expires_at: Timestamp,
        revoked_at: Option<Timestamp>,
        udid: String,
        serial_number: String,
        enrolled_user: Option<Json<EnrolledUser>>,
    }
}

impl From<AppleCertificateRow> for AppleIssuedCertificateRecord {
    fn from(row: AppleCertificateRow) -> Self {
        Self {
            id: row.id,
            tenant_id: row.tenant_id,
            device_id: row.device_id,
            serial: row.serial,
            issuer_id: row.issuer_id,
            certificate_chain_pem: row.certificate_chain_pem,
            issued_at: row.issued_at,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
            binding: AppleCertificateBinding {
                enrolled_user: row.enrolled_user.map(|Json(user)| user),
                udid: row.udid,
                serial_number: row.serial_number,
            },
        }
    }
}

sql_row! {
    struct AppleApnsRow {
        id: String,
        tenant_id: TenantId,
        apple_id: String,
        encrypted_key: String,
        state: String,
        csr_der: Option<Vec<u8>>,
        plist: Option<Vec<u8>>,
        certificate_pem: Option<String>,
        topic: Option<String>,
        fingerprint: Option<String>,
        not_before: Option<Timestamp>,
        not_after: Option<Timestamp>,
        imported_by: Option<Json<Actor>>,
        imported_at: Option<Timestamp>,
        created_by: Json<Actor>,
        created_at: Timestamp,
    }
}

impl TryFrom<AppleApnsRow> for AppleApnsRecord {
    type Error = Error;

    fn try_from(row: AppleApnsRow) -> Result<Self, Error> {
        let state = match row.state.as_str() {
            "signed" => ApnsState::Signed {
                csr_der: row
                    .csr_der
                    .ok_or_else(|| Error::data("signed APNs request has no CSR"))?,
                plist: row
                    .plist
                    .ok_or_else(|| Error::data("signed APNs request has no plist"))?,
            },
            "imported" => ApnsState::Imported(ApnsCertificate {
                certificate_pem: row
                    .certificate_pem
                    .ok_or_else(|| Error::data("imported APNs certificate has no PEM"))?,
                topic: row
                    .topic
                    .ok_or_else(|| Error::data("imported APNs certificate has no topic"))?,
                fingerprint: row
                    .fingerprint
                    .ok_or_else(|| Error::data("imported APNs certificate has no fingerprint"))?,
                not_before: row
                    .not_before
                    .ok_or_else(|| Error::data("imported APNs certificate has no start"))?,
                not_after: row
                    .not_after
                    .ok_or_else(|| Error::data("imported APNs certificate has no expiry"))?,
                imported_by: row
                    .imported_by
                    .ok_or_else(|| Error::data("imported APNs certificate has no importer"))?
                    .0,
                imported_at: row
                    .imported_at
                    .ok_or_else(|| Error::data("imported APNs certificate has no import time"))?,
            }),
            other => return Err(Error::data(format!("invalid APNs state '{other}'"))),
        };
        Ok(Self {
            id: row.id,
            tenant_id: row.tenant_id,
            apple_id: row.apple_id,
            encrypted_key: row.encrypted_key,
            created_by: row.created_by.0,
            created_at: row.created_at,
            state,
        })
    }
}

pub(super) async fn load_apple_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
) -> Result<Option<AppleDeviceRecord>, Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(format!(
        "SELECT {} FROM devices WHERE tenant_id = ? AND id = ? AND platform = 'apple'",
        DeviceRow::COLUMNS
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional::<DeviceRow>(executor)
    .await?
    .map(AppleDeviceRecord::try_from)
    .transpose()
}

pub(super) async fn load_apple_device_by_udid<E>(
    executor: E,
    tenant: &TenantId,
    udid: &str,
) -> Result<Option<AppleDeviceRecord>, Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(format!(
        "SELECT {} FROM devices WHERE tenant_id = ? AND hardware_id = ? AND platform = 'apple'",
        DeviceRow::COLUMNS
    ))
    .bind(tenant)
    .bind(udid)
    .fetch_optional::<DeviceRow>(executor)
    .await?
    .map(AppleDeviceRecord::try_from)
    .transpose()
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
    mttx_sql::query(format!(
        "SELECT {} FROM apple_user_channels WHERE tenant_id = ? AND device_id = ? AND user_id = ?",
        AppleUserChannelRecord::COLUMNS
    ))
    .bind(tenant)
    .bind(device_id)
    .bind(user_id)
    .fetch_optional(executor)
    .await
    .map_err(Error::from)
}

pub(super) async fn load_apple_certificate<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
) -> Result<Option<AppleIssuedCertificateRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let row = mttx_sql::query(format!(
        "SELECT {} FROM apple_issued_certificates WHERE tenant_id = ? AND id = ?",
        AppleCertificateRow::COLUMNS
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional::<AppleCertificateRow>(executor)
    .await?;
    Ok(row.map(AppleIssuedCertificateRecord::from))
}

pub(super) async fn load_apple_command<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
) -> Result<Option<AppleCommandRecord>, Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(format!(
        "SELECT {} FROM apple_commands WHERE tenant_id = ? AND id = ?",
        AppleCommandRecord::COLUMNS
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional(executor)
    .await
    .map_err(Error::from)
}

pub(super) async fn load_apple_apns_request<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
) -> Result<Option<AppleApnsRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let row = mttx_sql::query(format!(
        "SELECT {} FROM apple_apns_requests WHERE tenant_id = ? AND id = ?",
        AppleApnsRow::COLUMNS
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional::<AppleApnsRow>(executor)
    .await?;
    row.map(AppleApnsRecord::try_from).transpose()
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
                "SELECT {columns} FROM devices
         WHERE platform = 'apple' AND certificate_id = ? LIMIT 1",
                columns = DeviceRow::COLUMNS
            );
            let row = mttx_sql::query(sql.as_str())
                .bind(certificate_id)
                .fetch_optional::<DeviceRow>(&self.pool)
                .await?;
            row.map(AppleDeviceRecord::try_from).transpose()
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
            mttx_sql::query(tenant_sql.as_str())
                .bind(&input.tenant_id)
                .fetch_optional::<(i64,)>(&mut tx)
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
                if !crate::admit(already_active, counted, input.tenant_max_devices) {
                    return Ok(AppleAuthenticateOutcome::DeviceLimitReached);
                }
            }
            let device_id = if let Some(mut record) = existing {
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
                let event = crate::machines::device::Event::AuthenticateApple { apple };
                let mut next = step::<Device, _>(&record, event, input.now)?
                    .ok_or_else(|| Error::data("Apple re-authentication was refused"))?;
                if !write_apple_device_cas(&mut tx, &mut next).await? {
                    return Err(Error::data("Apple device changed concurrently"));
                }
                next.id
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
                let transition = crate::machines::machine_run::<Device>(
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
                <Device as Stored<AppleDeviceRecord>>::store(&mut record, next)?;
                insert_apple_device(&mut tx, &record).await?;
                input.new_device_id.clone()
            };
            mttx_sql::query(
                "UPDATE apple_issued_certificates SET device_id = ?
         WHERE tenant_id = ? AND id = ?",
            )
            .bind(&device_id)
            .bind(&input.tenant_id)
            .bind(input.certificate_id)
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
            let Some(record) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(None);
            };
            let was_enrolling = record.state == AppleDeviceState::Enrolling;
            let event = crate::machines::device::Event::TokenUpdate {
                at: input.now,
                topic: input.topic,
                token: input.token,
                push_magic: input.push_magic,
                unlock_token: input.unlock_token,
            };
            let Some(mut next) = step::<Device, _>(&record, event, input.now)? else {
                return Ok(None);
            };
            if was_enrolling {
                next.enrolled_at = Some(input.now);
            }
            next.last_check_in_at = Some(input.now);
            if !write_apple_device_cas(&mut tx, &mut next).await? {
                return Err(Error::data("Apple device changed concurrently"));
            }
            tx.commit().await?;
            Ok(Some(next))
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
            let Some(record) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(None);
            };
            let event = crate::machines::device::Event::Checkout { at: now };
            let Some(mut next) = step::<Device, _>(&record, event, now)? else {
                return Ok(None);
            };
            next.last_check_in_at = Some(now);
            if !write_apple_device_cas(&mut tx, &mut next).await? {
                return Err(Error::data("Apple device changed concurrently"));
            }
            tx.commit().await?;
            Ok(Some(next))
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
            let Some(record) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(false);
            };
            let event = crate::machines::device::Event::SetBootstrapToken { token };
            let Some(mut next) = step::<Device, _>(&record, event, now)? else {
                return Ok(false);
            };
            next.last_check_in_at = Some(now);
            if !write_apple_device_cas(&mut tx, &mut next).await? {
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
            let Some(record) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(false);
            };
            let at = record.last_check_in_at.unwrap_or(record.created_at);
            let event = crate::machines::device::Event::ClearPush;
            let Some(mut next) = step::<Device, _>(&record, event, at)? else {
                return Ok(false);
            };
            if !write_apple_device_cas(&mut tx, &mut next).await? {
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
            let Some(existing) = load_apple_device(&mut tx, tenant, device_id).await? else {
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
            let Some(mut updated) = step::<Device, _>(&existing, event, now)? else {
                return Ok(AppleDeviceStateUpdate::InvalidTransition(existing));
            };
            if state == AppleDeviceState::Unenrolled {
                updated.unenrolled_at = Some(now);
            }
            if !write_apple_device_cas(&mut tx, &mut updated).await? {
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
            tx.commit().await?;
            Ok(AppleDeviceStateUpdate::Updated(updated))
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
            let Some(record) = load_apple_device(&mut tx, tenant, device_id).await? else {
                return Ok(None);
            };
            let event = crate::machines::device::Event::Woken { at: now };
            let Some(mut next) = step::<Device, _>(&record, event, now)? else {
                return Ok(Some(record));
            };
            if !write_apple_device_cas(&mut tx, &mut next).await? {
                return Err(Error::data("Apple device changed concurrently"));
            }
            tx.commit().await?;
            Ok(Some(next))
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
                "SELECT {columns} FROM devices d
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
             ORDER BY d.tenant_id, d.id",
                columns = DeviceRow::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .fetch_all::<DeviceRow>(&self.pool)
                .await?;
            let mut due = Vec::new();
            for row in rows {
                let device = AppleDeviceRecord::try_from(row)?;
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
                "SELECT {columns} FROM apple_user_channels
         WHERE tenant_id = ? AND device_id = ? ORDER BY user_id ASC",
                columns = AppleUserChannelRecord::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .bind(device_id)
                .fetch_all::<AppleUserChannelRecord>(&self.pool)
                .await?;
            Ok(rows)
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
            .bind(tenant)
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
                "SELECT {columns} FROM apple_ca
         WHERE tenant_id = ? AND is_current = 1
         ORDER BY generation DESC LIMIT 1",
                columns = AppleCaRecord::COLUMNS
            );
            let row = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .fetch_optional::<AppleCaRecord>(&self.pool)
                .await?;
            Ok(row)
        })
        .await
    }

    pub async fn apple_ca_history(&self, tenant: &TenantId) -> Result<Vec<AppleCaRecord>, Error> {
        op("list Apple CA history", async {
            let sql = format!(
                "SELECT {columns} FROM apple_ca
         WHERE tenant_id = ? ORDER BY generation DESC, issuer_id ASC",
                columns = AppleCaRecord::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .fetch_all::<AppleCaRecord>(&self.pool)
                .await?;
            Ok(rows)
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
            .bind(ca.created_at)
            .bind(&ca.tenant_id)
            .execute(&mut tx)
            .await?;
            mttx_sql::query(
                "INSERT INTO apple_ca
            (tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at,
             not_after, retired_at, is_current)
         VALUES (?, ?, ?, ?, ?, ?, ?, NULL, 1)",
            )
            .bind(&ca.tenant_id)
            .bind(&ca.issuer_id)
            .bind(ca.generation)
            .bind(&ca.cert_pem)
            .bind(&ca.key_storage_key)
            .bind(ca.created_at)
            .bind(ca.not_after)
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
            .bind(&record.id)
            .bind(&record.tenant_id)
            .bind(record.device_id.as_deref())
            .bind(&record.serial)
            .bind(&record.issuer_id)
            .bind(&record.certificate_chain_pem)
            .bind(record.issued_at)
            .bind(record.expires_at)
            .bind(&record.binding.udid)
            .bind(&record.binding.serial_number)
            .bind(record.binding.enrolled_user.clone().map(Json))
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
                "SELECT {columns} FROM apple_issued_certificates WHERE serial = ?",
                columns = AppleCertificateRow::COLUMNS
            );
            let row = mttx_sql::query(sql.as_str())
                .bind(serial)
                .fetch_optional::<AppleCertificateRow>(&self.pool)
                .await?;
            Ok(row.map(AppleIssuedCertificateRecord::from))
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
            .bind(now)
            .bind(tenant)
            .bind(device_id)
            .execute(&self.pool)
            .await?;
            u32::try_from(result.rows_affected()).map_err(|_| Error::data("too many rows changed"))
        })
        .await
    }

    pub async fn apple_command_queue(
        &self,
        command: NewAppleCommand,
    ) -> Result<AppleCommandRecord, Error> {
        op("queue Apple command", async {
            let linked: Option<(i64,)> = mttx_sql::query(
                "SELECT 1 FROM device_actions WHERE tenant_id = ? AND device_id = ? AND id = ?",
            )
            .bind(&command.tenant_id)
            .bind(&command.device_id)
            .bind(&command.id)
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
            .bind(&record.id)
            .bind(&record.tenant_id)
            .bind(record.device_id.as_str())
            .bind(record.user_id.as_deref())
            .bind(record.command_type.as_str())
            .bind(record.payload.as_str())
            .bind(record.state)
            .bind(record.state_data.as_str())
            .bind(record.version)
            .bind(record.device_action_id.as_deref())
            .bind(record.created_at)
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
                    if let Some(mut action_next) =
                        step::<DeviceAction, _>(&action, action_event, now)?
                    {
                        write_device_action_state(&mut tx, &mut action_next).await?;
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
                "SELECT {columns} FROM apple_commands
         WHERE tenant_id = ? AND device_id = ?
         ORDER BY created_at ASC, id ASC",
                columns = AppleCommandRecord::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .bind(device_id)
                .fetch_all::<AppleCommandRecord>(&self.pool)
                .await?;
            Ok(rows)
        })
        .await
    }

    pub async fn apple_apns_request_create(
        &self,
        request: NewAppleApnsRequest,
    ) -> Result<AppleApnsRecord, Error> {
        op("create Apple APNs request", async {
            mttx_sql::query(
                "INSERT INTO apple_apns_requests
                    (id, tenant_id, apple_id, encrypted_key, state, csr_der, plist, created_by, created_at)
                 VALUES (?, ?, ?, ?, 'signed', ?, ?, ?, ?)",
            )
            .bind(&request.id)
            .bind(&request.tenant_id)
            .bind(request.apple_id.as_str())
            .bind(request.encrypted_key.as_str())
            .bind(request.csr_der.as_slice())
            .bind(request.plist.as_slice())
            .bind(Json(&request.created_by))
            .bind(request.created_at)
            .execute(&self.pool)
            .await?;
            Ok(AppleApnsRecord {
                id: request.id,
                tenant_id: request.tenant_id,
                apple_id: request.apple_id,
                encrypted_key: request.encrypted_key,
                created_by: request.created_by,
                created_at: request.created_at,
                state: ApnsState::Signed {
                    csr_der: request.csr_der,
                    plist: request.plist,
                },
            })
        })
        .await
    }

    pub async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<AppleApnsRecord>, Error> {
        op("list Apple APNs requests", async {
            let sql = format!(
                "SELECT {columns} FROM apple_apns_requests
                 WHERE tenant_id = ? ORDER BY created_at DESC, id DESC",
                columns = AppleApnsRow::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .fetch_all::<AppleApnsRow>(&self.pool)
                .await?;
            rows.into_iter().map(AppleApnsRecord::try_from).collect()
        })
        .await
    }

    /// Imports a certificate in one transaction. Returns `None` when `Pending` names no
    /// signed request of the tenant, in which case nothing is written.
    pub async fn apple_apns_import(
        &self,
        tenant: &TenantId,
        source: ApnsImportSource,
        certificate: ApnsCertificate,
    ) -> Result<Option<AppleApnsRecord>, Error> {
        op("import Apple APNs certificate", async {
            let mut tx = self.pool.begin().await?;
            let id = match source {
                ApnsImportSource::Pending { id } => {
                    let result = mttx_sql::query(
                        "UPDATE apple_apns_requests SET
                            state = 'imported', csr_der = NULL, plist = NULL,
                            certificate_pem = ?, topic = ?, fingerprint = ?, not_before = ?,
                            not_after = ?, imported_by = ?, imported_at = ?
                         WHERE tenant_id = ? AND id = ? AND state = 'signed'",
                    )
                    .bind(certificate.certificate_pem.as_str())
                    .bind(certificate.topic.as_str())
                    .bind(certificate.fingerprint.as_str())
                    .bind(certificate.not_before)
                    .bind(certificate.not_after)
                    .bind(Json(&certificate.imported_by))
                    .bind(certificate.imported_at)
                    .bind(tenant)
                    .bind(id.as_str())
                    .execute(&mut tx)
                    .await?;
                    if result.rows_affected() == 0 {
                        return Ok(None);
                    }
                    id
                }
                ApnsImportSource::OwnKey {
                    id,
                    apple_id,
                    encrypted_key,
                    created_by,
                    created_at,
                } => {
                    mttx_sql::query(
                        "INSERT INTO apple_apns_requests
                            (id, tenant_id, apple_id, encrypted_key, state, certificate_pem, topic,
                             fingerprint, not_before, not_after, imported_by, imported_at,
                             created_by, created_at)
                         VALUES (?, ?, ?, ?, 'imported', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(id.as_str())
                    .bind(tenant)
                    .bind(apple_id.as_str())
                    .bind(encrypted_key.as_str())
                    .bind(certificate.certificate_pem.as_str())
                    .bind(certificate.topic.as_str())
                    .bind(certificate.fingerprint.as_str())
                    .bind(certificate.not_before)
                    .bind(certificate.not_after)
                    .bind(Json(&certificate.imported_by))
                    .bind(certificate.imported_at)
                    .bind(Json(&created_by))
                    .bind(created_at)
                    .execute(&mut tx)
                    .await?;
                    id
                }
            };
            let record = load_apple_apns_request(&mut tx, tenant, &id).await?;
            tx.commit().await?;
            Ok(record)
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
            "SELECT {columns} FROM apple_commands
         WHERE tenant_id = ? AND device_id = ? AND user_id IS NULL AND state = 'queued'
         ORDER BY created_at ASC, id ASC LIMIT 1{}",
            pool.dialect().lock(),
            columns = AppleCommandRecord::COLUMNS
        );
        let row = mttx_sql::query(sql.as_str())
            .bind(tenant)
            .bind(device_id)
            .fetch_optional::<AppleCommandRecord>(&mut tx)
            .await?;
        let Some(command) = row else {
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
            if let Some(mut action_next) = step::<DeviceAction, _>(&action, event, now)? {
                write_device_action_state(&mut tx, &mut action_next).await?;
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
            .bind(&channel.tenant_id)
            .bind(&channel.device_id)
            .bind(&channel.user_id)
            .bind(channel.user_short_name.as_deref())
            .bind(channel.user_long_name.as_deref())
            .bind(channel.topic.as_deref())
            .bind(channel.push_token.as_deref())
            .bind(channel.push_magic.as_deref())
            .bind(channel.configured)
            .bind(channel.now)
            .bind(channel.now)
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
