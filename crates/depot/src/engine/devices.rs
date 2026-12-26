use super::*;

pub(super) struct DeviceRowParts {
    pub(super) id: String,
    pub(super) tenant_id: TenantId,
    pub(super) platform: String,
    pub(super) state: String,
    pub(super) version: u64,
    pub(super) request_sequence: Option<u64>,
    pub(super) manifest_token: Option<Sha256>,
    pub(super) approval_id: Option<String>,
    pub(super) mode: Option<ManagementMode>,
    pub(super) hardware_id: Option<String>,
    pub(super) public_key_spki: Option<Vec<u8>>,
    pub(super) serial_number: Option<String>,
    pub(super) name: Option<String>,
    pub(super) model: Option<String>,
    pub(super) certificate_id: Option<String>,
    pub(super) enrolled_user: Option<EnrolledUser>,
    pub(super) enrolled_at: Timestamp,
    pub(super) last_check_in_at: Option<Timestamp>,
    pub(super) facts: String,
    pub(super) platform_state: String,
}

pub(super) fn device_row_parts(row: &mttx_sql::Row) -> Result<DeviceRowParts, Error> {
    let tenant_id = row_text(row, 0)?;
    let id = row_text(row, 1)?.to_owned();
    let platform = row_text(row, 2)?.to_owned();
    let state = row_text(row, 3)?.to_owned();
    let version: i64 = row.get(4)?;
    let request_sequence: Option<i64> = row.get(5)?;
    let manifest_token = row_opt_text(row, 6)?;
    let approval_id = row_opt_text(row, 7)?;
    let mode = row_opt_text(row, 8)?;
    let hardware_id = row_opt_text(row, 9)?;
    let public_key_spki: Option<Vec<u8>> = row.get(10)?;
    let serial_number = row_opt_text(row, 11)?;
    let name = row_opt_text(row, 12)?;
    let model = row_opt_text(row, 13)?;
    let certificate_id = row_opt_text(row, 14)?;
    let enrolled_user = row_opt_text(row, 15)?;
    let enrolled_at = row_text(row, 16)?;
    let last_check_in_at = row_opt_text(row, 17)?;
    let facts = row_text(row, 18)?.to_owned();
    let platform_state = row_text(row, 19)?.to_owned();
    Ok(DeviceRowParts {
        id,
        tenant_id: TenantId::parse(tenant_id)?,
        platform,
        state,
        version: u64::try_from(version)
            .map_err(|_| Error::data(format!("invalid device version {version}")))?,
        request_sequence: request_sequence
            .map(|value| {
                u64::try_from(value)
                    .map_err(|_| Error::data(format!("invalid request sequence {value}")))
            })
            .transpose()?,
        manifest_token: manifest_token.map(decode_sha256).transpose()?,
        approval_id: approval_id.map(str::to_owned),
        mode: decode_optional_mode(mode)?,
        hardware_id: hardware_id.map(str::to_owned),
        public_key_spki,
        serial_number: serial_number.map(str::to_owned),
        name: name.map(str::to_owned),
        model: model.map(str::to_owned),
        certificate_id: certificate_id.map(str::to_owned),
        enrolled_user: decode_enrolled_user(enrolled_user)?,
        enrolled_at: decode_ts(enrolled_at)?,
        last_check_in_at: opt_ts(last_check_in_at)?,
        facts,
        platform_state,
    })
}

pub(super) fn stored_device_from_row(row: &mttx_sql::Row) -> Result<StoredDevice, Error> {
    let parts = device_row_parts(row)?;
    match decode_device_platform(&parts.platform)? {
        DevicePlatform::Android => {
            let mode = parts
                .mode
                .ok_or_else(|| Error::data("Android device has no management mode"))?;
            let state = decode_device_state(&parts.state)?;
            let facts = serde_json::from_str(&parts.facts)?;
            let platform_state = AndroidPlatformState::decode(&parts.platform_state)?;
            let public_key_spki = parts
                .public_key_spki
                .ok_or_else(|| Error::data("Android device has no public key"))?;
            let public_key_spki = String::from_utf8(public_key_spki)
                .map_err(|_| Error::data("Android device public key is not UTF-8"))?;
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
            let facts_value: serde_json::Value = serde_json::from_str(&parts.facts)?;
            if !facts_value.is_object() {
                return Err(Error::data(
                    "Apple device facts must be a JSON object".to_owned(),
                ));
            }
            let state_text = parts.state.as_str();
            let state = decode_apple_device_state(state_text)?;
            let platform_state = ApplePlatformState::decode(&parts.platform_state)?;
            let udid = parts
                .hardware_id
                .ok_or_else(|| Error::data("Apple device has no UDID"))?;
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

pub(super) fn device_from_row(row: &mttx_sql::Row) -> Result<DeviceRecord, Error> {
    match stored_device_from_row(row)? {
        StoredDevice::Android(device) => Ok(device),
        StoredDevice::Apple(_) => Err(Error::data("expected an Android device row")),
    }
}

pub(super) async fn insert_device<E>(executor: E, device: &DeviceRecord) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let facts = serde_json::to_string(&device.facts)?;
    let platform_state = encode_android_platform_state(device)?;
    let enrolled_user = encode_enrolled_user(device.enrolled_user.as_ref())?;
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
    .bind(device.enrolled_at.to_sql_text())
    .bind(device.last_check_in_at.map(Timestamp::to_sql_text))
    .bind(facts.as_str())
    .bind(platform_state.as_str())
    .execute(executor)
    .await
    ?;
    Ok(())
}

pub(super) async fn write_device_mutable<E>(
    executor: E,
    device: &DeviceRecord,
    expected_version: u64,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let facts = serde_json::to_string(&device.facts)?;
    let platform_state = encode_android_platform_state(device)?;
    let result = mttx_sql::query(
        "UPDATE devices SET
            state = ?, version = version + 1, manifest_token = ?, enrolled_at = ?,
            last_check_in_at = ?, facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'android' AND version = ?",
    )
    .bind(device.state.as_str())
    .bind(device.manifest_token.as_ref().map(|token| token.as_hex()))
    .bind(device.enrolled_at.to_sql_text())
    .bind(device.last_check_in_at.map(Timestamp::to_sql_text))
    .bind(facts.as_str())
    .bind(platform_state.as_str())
    .bind(device.tenant_id.as_str())
    .bind(device.id.as_str())
    .bind(expected_version as i64)
    .execute(executor)
    .await?;
    if result.rows_affected() == 0 {
        return Err(Error::data(
            "Android device changed concurrently".to_owned(),
        ));
    }
    Ok(())
}

pub(super) async fn count_tenant_devices<E>(executor: E, tenant: &TenantId) -> Result<i64, Error>
where
    E: mttx_sql::Executor,
{
    Ok(mttx_sql::query_scalar(
        "SELECT COUNT(*) FROM devices
         WHERE tenant_id = ?
           AND ((platform = 'android' AND state IN ('enrolled', 'unenrolling'))
             OR (platform = 'apple' AND state IN ('enrolling', 'enrolled')))",
    )
    .bind(tenant.as_str())
    .fetch_one(executor)
    .await?)
}

pub(super) fn classify_existing_device(
    device: DeviceRecord,
    approval_id: &str,
) -> DeviceEnrollOutcome {
    if device.state == DeviceState::Enrolled && device.approval_id == approval_id {
        DeviceEnrollOutcome::Existing(device)
    } else {
        DeviceEnrollOutcome::Retired(device)
    }
}

pub(super) async fn load_device_by_key<E>(
    executor: E,
    tenant: &TenantId,
    public_key_spki: &str,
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
        .await?;
    row.as_ref().map(device_from_row).transpose()
}

pub(super) async fn load_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &DeviceId,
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
        .await?;
    row.as_ref().map(device_from_row).transpose()
}

pub(super) async fn load_any_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &str,
) -> Result<Option<StoredDevice>, Error>
where
    E: mttx_sql::Executor,
{
    let sql = format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE tenant_id = ? AND id = ?");
    let row = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(id)
        .fetch_optional(executor)
        .await?;
    row.as_ref().map(stored_device_from_row).transpose()
}

impl Depot {
    /// Devices that count against the tenant's limits: Android devices that are
    /// enrolled or unenrolling, and Apple devices that are enrolling or enrolled.
    pub async fn tenant_enrolled_device_count(&self, id: &TenantId) -> Result<u32, Error> {
        op("count enrolled tenant devices", async {
            let count = count_tenant_devices(&self.pool, id).await?;
            decode_u32(count)
        })
        .await
    }

    /// Any device on either platform from the merged devices table.
    pub async fn device_get_any(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
    ) -> Result<Option<StoredDevice>, Error> {
        op("get device", async {
            load_any_device(&self.pool, tenant, id.as_str()).await
        })
        .await
    }

    /// The device that holds this public key in the tenant, if any.
    pub async fn device_by_key(
        &self,
        tenant: &TenantId,
        public_key_spki: &str,
    ) -> Result<Option<DeviceRecord>, Error> {
        op("get device by key", async {
            load_device_by_key(&self.pool, tenant, public_key_spki).await
        })
        .await
    }

    /// Creates the device for an approved enrollment. Reads the tenant's device
    /// count under the tenant's row lock, so `max_devices` is never exceeded.
    pub async fn device_enroll(
        &self,
        enrollment: NewDeviceEnrollment,
    ) -> Result<DeviceEnrollOutcome, Error> {
        op("enroll device", async {
            let mut tx = begin_tx(&self.pool).await?;
            let tenant_sql = format!(
                "SELECT 1 FROM tenants WHERE id = ?{}",
                self.pool.dialect().lock()
            );
            mttx_sql::query_as::<(i64,)>(tenant_sql.as_str())
                .bind(enrollment.tenant_id.as_str())
                .fetch_optional(&mut tx)
                .await?;
            if let Some(existing) = load_device_by_key(
                &mut tx,
                &enrollment.tenant_id,
                &enrollment.device_public_key_spki,
            )
            .await?
            {
                return Ok(classify_existing_device(existing, &enrollment.approval_id));
            }
            if enrollment.max_devices.is_some() {
                let counted = count_tenant_devices(&mut tx, &enrollment.tenant_id).await?;
                if !crate::admit(false, decode_u32(counted)?, enrollment.max_devices) {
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
            let cx = crate::machines::machine_cx(enrollment.now);
            let transition = crate::machines::machine_run::<crate::machines::device::Device>(
                None,
                crate::machines::device::Event::EnrollAndroid {
                    data: AndroidPlatformState {
                        created_at: Some(enrollment.now),
                        ..AndroidPlatformState::default()
                    },
                },
                &cx,
            )
            .map_err(|_| Error::data("Android enrollment was refused"))?;
            if let Some(state) = transition.to() {
                apply_android_machine_state(&mut device, state)?;
            }
            insert_device(&mut tx, &device).await?;
            tx.commit().await?;
            Ok(DeviceEnrollOutcome::Enrolled(device))
        })
        .await
    }

    pub async fn device_get(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
    ) -> Result<Option<DeviceRecord>, Error> {
        op("get Android device", async {
            load_device(&self.pool, tenant, id).await
        })
        .await
    }

    /// One page across both platforms from the merged devices table.
    pub async fn device_list_all(
        &self,
        tenant: &TenantId,
        filter: DeviceListFilter,
    ) -> Result<DeviceListPage, Error> {
        op("list devices", async {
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
            let rows = query.fetch_all(&self.pool).await?;
            let mut items = Vec::new();
            let mut has_more = false;
            for (index, row) in rows.iter().enumerate() {
                if index == limit as usize {
                    has_more = true;
                    break;
                }
                items.push(stored_device_from_row(row)?);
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
        })
        .await
    }

    pub async fn device_sync(
        &self,
        update: DeviceSyncUpdate,
    ) -> Result<Option<DeviceSyncOutcome>, Error> {
        op("sync Android device", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) =
                load_device(&mut tx, &update.tenant_id, &update.device_id).await?
            else {
                return Ok(None);
            };
            let expected_version = device.version;

            for ack in &update.command_acks {
                let Some(record) = load_device_action(
                    &mut tx,
                    &update.tenant_id,
                    update.device_id.as_str(),
                    ack.id.as_str(),
                )
                .await?
                else {
                    continue;
                };
                if record.state.is_terminal() {
                    continue;
                }
                let event = crate::machines::device_action::Event::Acknowledged {
                    outcome: ack.outcome,
                    detail: ack.detail.clone(),
                    at: update.now,
                };
                let Some(transition) = step_device_action(&record, event, update.now)? else {
                    continue;
                };
                let next = transition
                    .to()
                    .ok_or_else(|| Error::data("acknowledgement produced no state"))?
                    .clone();
                write_device_action_state(&mut tx, &record, &next).await?;
                if matches!(record.action_type.as_str(), "unenroll" | "wipe") {
                    match ack.outcome {
                        CommandOutcome::Received => {
                            if device.state == DeviceState::Enrolled {
                                let _ = step_android_device_state(
                                    &mut device,
                                    crate::machines::device::Event::StartUnenroll,
                                    update.now,
                                )?;
                            }
                        }
                        CommandOutcome::Completed => {
                            let _ = step_android_device_state(
                                &mut device,
                                crate::machines::device::Event::UnenrollCompleted,
                                update.now,
                            )?;
                        }
                        CommandOutcome::Failed | CommandOutcome::Unsupported => {
                            if device.state == DeviceState::Unenrolling {
                                let _ = step_android_device_state(
                                    &mut device,
                                    crate::machines::device::Event::UnenrollReverted,
                                    update.now,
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
                .fetch_all(&mut tx)
                .await?;
            let command_records = command_rows
                .iter()
                .map(device_action_from_row)
                .collect::<Result<Vec<_>, _>>()?;
            let mut commands = Vec::with_capacity(command_records.len());
            for record in &command_records {
                if record.state == CommandState::Queued {
                    let event = crate::machines::device_action::Event::Delivered { at: update.now };
                    if let Some(transition) = step_device_action(record, event, update.now)? {
                        let next = transition
                            .to()
                            .ok_or_else(|| Error::data("delivery produced no state"))?
                            .clone();
                        write_device_action_state(&mut tx, record, &next).await?;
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
            write_device_mutable(&mut tx, &device, expected_version).await?;
            tx.commit().await?;
            Ok(Some(DeviceSyncOutcome {
                device,
                commands,
                stored_status_token,
            }))
        })
        .await
    }

    /// Remove a device that is no longer managed and its dependent rows.
    pub async fn device_delete(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<DeviceDeleteOutcome, Error> {
        op("delete device", async {
            let mut tx = begin_tx(&self.pool).await?;
            let row: Option<(String, String)> = mttx_sql::query_as(
                "SELECT platform, state FROM devices WHERE tenant_id = ? AND id = ?",
            )
            .bind(tenant.as_str())
            .bind(device_id)
            .fetch_optional(&mut tx)
            .await?;
            let Some((row_platform, state)) = row else {
                return Ok(DeviceDeleteOutcome::NotFound);
            };
            let actual_platform = decode_device_platform(row_platform.as_str())?;
            let still_managed = match actual_platform {
                DevicePlatform::Android => {
                    let state = decode_device_state(state.as_str())?;
                    !matches!(
                        state,
                        DeviceState::Unenrolled
                            | DeviceState::UnenrollUnconfirmed
                            | DeviceState::Revoked
                    )
                }
                DevicePlatform::Apple => {
                    let state = decode_apple_device_state(state.as_str())?;
                    matches!(
                        state,
                        AppleDeviceState::Enrolled | AppleDeviceState::Unenrolling
                    )
                }
            };
            if still_managed {
                return Ok(DeviceDeleteOutcome::StillManaged);
            }
            mttx_sql::query("DELETE FROM apple_commands WHERE tenant_id = ? AND device_id = ?")
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut tx)
                .await?;
            mttx_sql::query("DELETE FROM device_actions WHERE tenant_id = ? AND device_id = ?")
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut tx)
                .await?;
            mttx_sql::query(
                "DELETE FROM apple_user_channels WHERE tenant_id = ? AND device_id = ?",
            )
            .bind(tenant.as_str())
            .bind(device_id)
            .execute(&mut tx)
            .await?;
            mttx_sql::query(
                "DELETE FROM apple_issued_certificates WHERE tenant_id = ? AND device_id = ?",
            )
            .bind(tenant.as_str())
            .bind(device_id)
            .execute(&mut tx)
            .await?;
            mttx_sql::query("DELETE FROM wake_rows WHERE tenant_id = ? AND device_id = ?")
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut tx)
                .await?;
            let result = mttx_sql::query("DELETE FROM devices WHERE tenant_id = ? AND id = ?")
                .bind(tenant.as_str())
                .bind(device_id)
                .execute(&mut tx)
                .await?;
            if result.rows_affected() == 0 {
                return Ok(DeviceDeleteOutcome::NotFound);
            }
            tx.commit().await?;
            Ok(DeviceDeleteOutcome::Deleted)
        })
        .await
    }

    /// Record that a device has left management, completing its pending unenroll and wipe actions.
    pub async fn device_unenrolled(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        now: Timestamp,
    ) -> Result<Option<DeviceRecord>, Error> {
        op("record device unenrolled", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, id).await? else {
                return Ok(None);
            };
            let expected_version = device.version;
            if !step_android_device_state(
                &mut device,
                crate::machines::device::Event::UnenrollCompleted,
                now,
            )? {
                let current = load_device(&mut tx, tenant, id).await?;
                tx.commit().await?;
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
                .fetch_all(&mut tx)
                .await?;
            let actions = rows
                .iter()
                .map(device_action_from_row)
                .collect::<Result<Vec<_>, _>>()?;
            for action in &actions {
                let event = crate::machines::device_action::Event::CheckedIn { at: now };
                if let Some(transition) = step_device_action(action, event, now)? {
                    let next = transition
                        .to()
                        .ok_or_else(|| Error::data("check-in produced no state"))?
                        .clone();
                    write_device_action_state(&mut tx, action, &next).await?;
                }
            }
            write_device_mutable(&mut tx, &device, expected_version).await?;
            let updated = load_device(&mut tx, tenant, id).await?;
            tx.commit().await?;
            Ok(updated)
        })
        .await
    }

    /// Atomically advance a device's last accepted request sequence.
    ///
    /// Returns `true` when `sequence` is greater than the stored sequence.
    pub async fn device_advance_request_sequence(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        sequence: u64,
    ) -> Result<bool, Error> {
        op("advance device request sequence", async {
            let result = mttx_sql::query(
                "UPDATE devices SET request_sequence = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'android' AND request_sequence < ?",
            )
            .bind(sequence as i64)
            .bind(tenant.as_str())
            .bind(id.as_str())
            .bind(sequence as i64)
            .execute(&self.pool)
            .await?;
            Ok(result.rows_affected() > 0)
        })
        .await
    }
}
