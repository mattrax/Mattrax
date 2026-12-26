use super::*;

sql_row! {
    pub(super) struct DeviceActionRow {
        id: String,
        tenant_id: TenantId,
        device_id: String,
        #[sql = "(SELECT d.platform FROM devices d WHERE d.tenant_id = device_actions.tenant_id AND d.id = device_actions.device_id)"]
        platform: DevicePlatform,
        action_type: String,
        parameters: String,
        encrypted_secret: Option<String>,
        requested_at: Timestamp,
        requested_by: Json<Actor>,
        delivered_at: Option<Timestamp>,
        acknowledged_at: Option<Timestamp>,
        completed_at: Option<Timestamp>,
        cancelled_at: Option<Timestamp>,
        failed_at: Option<Timestamp>,
        error: Option<String>,
        state: CommandState,
        state_data: String,
        version: u64,
    }
}

impl From<DeviceActionRow> for DeviceActionRecord {
    fn from(row: DeviceActionRow) -> Self {
        Self {
            id: row.id,
            tenant_id: row.tenant_id,
            device_id: row.device_id,
            platform: row.platform,
            action_type: row.action_type,
            parameters: row.parameters,
            encrypted_secret: row.encrypted_secret,
            requested_at: row.requested_at,
            requested_by: row.requested_by.0,
            delivered_at: row.delivered_at,
            acknowledged_at: row.acknowledged_at,
            completed_at: row.completed_at,
            cancelled_at: row.cancelled_at,
            failed_at: row.failed_at,
            error: row.error,
            state: row.state,
            state_data: row.state_data,
            version: row.version,
        }
    }
}

pub(super) async fn load_device_action<E>(
    executor: E,
    tenant: &TenantId,
    device_id: &str,
    id: &str,
) -> Result<Option<DeviceActionRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let row = mttx_sql::query_as::<DeviceActionRow>(format!(
        "SELECT {} FROM device_actions WHERE tenant_id = ? AND device_id = ? AND id = ?",
        DeviceActionRow::COLUMNS
    ))
    .bind(tenant)
    .bind(device_id)
    .bind(id)
    .fetch_optional(executor)
    .await?;
    Ok(row.map(DeviceActionRecord::from))
}

pub(super) fn device_action_machine_state(
    record: &DeviceActionRecord,
) -> Result<crate::machines::device_action::State, Error> {
    use crate::machines::device_action::State;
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
                .and_then(|value| {
                    value
                        .get("error")
                        .and_then(|error| error.as_str())
                        .map(str::to_owned)
                });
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

pub(super) fn step_device_action(
    record: &DeviceActionRecord,
    event: crate::machines::device_action::Event,
    now: Timestamp,
) -> Result<
    Option<crate::machines::MachineTransition<crate::machines::device_action::DeviceAction>>,
    Error,
> {
    let state = device_action_machine_state(record)?;
    let cx = crate::machines::machine_cx(now);
    match crate::machines::machine_run::<crate::machines::device_action::DeviceAction>(
        Some(&state),
        event,
        &cx,
    ) {
        Ok(transition) => Ok(Some(transition)),
        Err(_) => Ok(None),
    }
}

pub(super) async fn write_device_action_state<E>(
    executor: E,
    record: &DeviceActionRecord,
    state: &crate::machines::device_action::State,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    use crate::machines::device_action::State;
    let (delivered, acknowledged, completed, cancelled, failed, error) = match state {
        State::Queued => (None, None, None, None, None, None),
        State::Delivered { at } => (Some(*at), None, None, None, None, None),
        State::Acknowledged { delivered_at, at } => {
            (*delivered_at, Some(*at), None, None, None, None)
        }
        State::Completed {
            delivered_at,
            acknowledged_at,
            at,
        } => (*delivered_at, *acknowledged_at, Some(*at), None, None, None),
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
    .bind(delivered)
    .bind(acknowledged)
    .bind(completed)
    .bind(cancelled)
    .bind(failed)
    .bind(error)
    .bind(&record.tenant_id)
    .bind(record.device_id.as_str())
    .bind(record.id.as_str())
    .bind(record.version)
    .execute(executor)
    .await?;
    if result.rows_affected() == 0 {
        return Err(Error::data(format!(
            "device action {} changed concurrently",
            record.id
        )));
    }
    Ok(())
}

impl Depot {
    /// Create a device action, or return the pending one of the same type.
    pub async fn device_action_create(
        &self,
        action: NewDeviceAction,
    ) -> Result<DeviceActionCreateOutcome, Error> {
        op("create device action", async {
            let NewDeviceAction {
                id,
                tenant_id,
                device_id,
                action_type,
                parameters,
                encrypted_secret,
                requested_at,
                requested_by,
            } = action;
            let mut tx = begin_tx(&self.pool).await?;
            let lock = self.pool.dialect().lock();
            let exists_sql =
                format!("SELECT platform FROM devices WHERE tenant_id = ? AND id = ?{lock}");
            let device_platform: Option<DevicePlatform> =
                mttx_sql::query_scalar(exists_sql.as_str())
                    .bind(&tenant_id)
                    .bind(device_id.as_str())
                    .fetch_optional(&mut tx)
                    .await?;
            let Some(device_platform) = device_platform else {
                return Ok(DeviceActionCreateOutcome::DeviceNotFound);
            };
            let pending = mttx_sql::query_as::<DeviceActionRow>(format!(
                "SELECT {} FROM device_actions
         WHERE tenant_id = ? AND device_id = ? AND action_type = ?
           AND state NOT IN ('completed', 'failed', 'cancelled')
         ORDER BY requested_at, id LIMIT 1",
                DeviceActionRow::COLUMNS
            ))
            .bind(&tenant_id)
            .bind(device_id.as_str())
            .bind(action_type.as_str())
            .fetch_optional(&mut tx)
            .await?;
            if let Some(row) = pending {
                return Ok(DeviceActionCreateOutcome::AlreadyPending(row.into()));
            }
            let cx = crate::machines::machine_cx(requested_at);
            let created = crate::machines::machine_run::<
                crate::machines::device_action::DeviceAction,
            >(None, crate::machines::device_action::Event::Create, &cx)
            .map_err(|_| Error::data("device action creation was refused"))?;
            let created_state = created
                .to()
                .ok_or_else(|| Error::data("device action creation produced no state"))?;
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
            .bind(&tenant_id)
            .bind(device_id.as_str())
            .bind(action_type.as_str())
            .bind(parameters.as_str())
            .bind(encrypted_secret.as_deref())
            .bind(requested_at)
            .bind(Json(&requested_by))
            .bind(created_status)
            .bind(created_data.as_str())
            .execute(&mut tx)
            .await?;
            if device_platform == DevicePlatform::Android {
                insert_wake_row(
                    &mut tx,
                    &tenant_id,
                    &DeviceId::new(device_id.as_str()),
                    WakeReason::CommandQueued,
                    requested_at,
                )
                .await?;
            }
            let record = load_device_action(&mut tx, &tenant_id, &device_id, &id)
                .await?
                .ok_or_else(|| Error::data("created device action is missing"))?;
            tx.commit().await?;
            Ok(DeviceActionCreateOutcome::Created(record))
        })
        .await
    }

    pub async fn device_action_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        op("get device action", async {
            load_device_action(&self.pool, tenant, device_id, id).await
        })
        .await
    }

    pub async fn device_action_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        op("list device actions", async {
            let rows = mttx_sql::query_as::<DeviceActionRow>(format!(
                "SELECT {} FROM device_actions
         WHERE tenant_id = ? AND device_id = ?
         ORDER BY requested_at ASC, id ASC",
                DeviceActionRow::COLUMNS
            ))
            .bind(tenant)
            .bind(device_id)
            .fetch_all(&self.pool)
            .await?;
            Ok(rows.into_iter().map(DeviceActionRecord::from).collect())
        })
        .await
    }

    pub async fn device_action_page(
        &self,
        tenant: &TenantId,
        device_id: &str,
        filter: DeviceActionListFilter,
    ) -> Result<DeviceActionPage, Error> {
        op("list device action page", async {
            let limit = i64::from(filter.limit.clamp(1, 100));
            let mut sql = format!(
                "SELECT {} FROM device_actions WHERE tenant_id = ? AND device_id = ?",
                DeviceActionRow::COLUMNS
            );
            if filter.state.is_some() {
                sql.push_str(" AND state = ?");
            }
            if filter.cursor.is_some() {
                sql.push_str(" AND (requested_at < ? OR (requested_at = ? AND id < ?))");
            }
            sql.push_str(" ORDER BY requested_at DESC, id DESC LIMIT ?");
            let mut query = mttx_sql::query_as::<DeviceActionRow>(sql.as_str())
                .bind(tenant)
                .bind(device_id);
            if let Some(state) = filter.state {
                query = query.bind(state);
            }
            if let Some(cursor) = &filter.cursor {
                query = query
                    .bind(cursor.requested_at)
                    .bind(cursor.requested_at)
                    .bind(cursor.id.as_str());
            }
            let rows = query.bind(limit + 1).fetch_all(&self.pool).await?;
            let mut items: Vec<DeviceActionRecord> = Vec::new();
            let mut has_more = false;
            for row in rows {
                if items.len() == limit as usize {
                    has_more = true;
                    break;
                }
                items.push(row.into());
            }
            let next_cursor = if has_more {
                items.last().map(|record| record.id.clone())
            } else {
                None
            };
            Ok(DeviceActionPage { items, next_cursor })
        })
        .await
    }

    /// Count the actions of each device that have not reached a final state. Devices with none are absent.
    pub async fn device_action_pending_counts(
        &self,
        tenant: &TenantId,
        device_ids: &[String],
    ) -> Result<std::collections::BTreeMap<String, u32>, Error> {
        op("count pending device actions", async {
            if device_ids.is_empty() {
                return Ok(std::collections::BTreeMap::new());
            }
            let sql = format!(
                "SELECT device_id, COUNT(*) FROM device_actions
         WHERE tenant_id = ? AND device_id IN ({})
           AND state IN ('queued', 'delivered', 'acknowledged')
         GROUP BY device_id",
                placeholders(device_ids.len())
            );
            let mut query = mttx_sql::query_as::<(String, i64)>(sql.as_str()).bind(tenant);
            for device_id in device_ids {
                query = query.bind(device_id.as_str());
            }
            let mut counts = std::collections::BTreeMap::new();
            for (device_id, count) in query.fetch_all(&self.pool).await? {
                let count = u32::try_from(count)
                    .map_err(|_| Error::data(format!("invalid pending action count {count}")))?;
                counts.insert(device_id, count);
            }
            Ok(counts)
        })
        .await
    }

    pub async fn device_action_cancel(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> Result<DeviceActionCancelOutcome, Error> {
        op("cancel device action", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(record) = load_device_action(&mut tx, tenant, device_id, id).await? else {
                return Ok(DeviceActionCancelOutcome::NotFound);
            };
            let event = crate::machines::device_action::Event::Cancel { at: now };
            let Some(transition) = step_device_action(&record, event, now)? else {
                return Ok(DeviceActionCancelOutcome::InvalidState(record));
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("cancel produced no state"))?
                .clone();
            write_device_action_state(&mut tx, &record, &next).await?;
            if record.platform == DevicePlatform::Apple {
                let commands = mttx_sql::query_as::<AppleCommandRecord>(format!(
                    "SELECT {} FROM apple_commands
             WHERE tenant_id = ? AND state = 'queued'
               AND (device_action_id = ? OR id = ?)",
                    AppleCommandRecord::COLUMNS
                ))
                .bind(tenant)
                .bind(id)
                .bind(id)
                .fetch_all(&mut tx)
                .await?;
                for command in commands {
                    let state = apple_command_machine_state(&command)?;
                    let cx = crate::machines::machine_cx(now);
                    match crate::machines::machine_run::<crate::machines::apple_command::AppleCommand>(
                        Some(&state),
                        crate::machines::apple_command::Event::Cancel,
                        &cx,
                    ) {
                        Ok(transition) if transition.to().is_none() => {
                            let deleted = mttx_sql::query(
                                "DELETE FROM apple_commands WHERE tenant_id = ? AND id = ? AND version = ?",
                            )
                            .bind(tenant)
                            .bind(command.id.as_str())
                            .bind(command.version)
                            .execute(&mut tx)
                            .await?;
                            if deleted.rows_affected() == 0 {
                                return Err(Error::data("Apple command changed concurrently"));
                            }
                        }
                        _ => {}
                    }
                }
            }
            let updated = load_device_action(&mut tx, tenant, device_id, id)
                .await?
                .ok_or_else(|| Error::data("cancelled device action disappeared"))?;
            tx.commit().await?;
            Ok(DeviceActionCancelOutcome::Cancelled(updated))
        })
        .await
    }

    /// Complete pending actions of one type when the device checks in.
    pub async fn device_action_complete_pending(
        &self,
        tenant: &TenantId,
        device_id: &str,
        action_type: &str,
        now: Timestamp,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        op("complete pending device actions", async {
            let mut tx = begin_tx(&self.pool).await?;
            let records: Vec<DeviceActionRecord> = mttx_sql::query_as::<DeviceActionRow>(format!(
                "SELECT {} FROM device_actions
         WHERE tenant_id = ? AND device_id = ? AND action_type = ?
           AND state NOT IN ('completed', 'failed', 'cancelled')
         ORDER BY requested_at ASC, id ASC{}",
                DeviceActionRow::COLUMNS,
                self.pool.dialect().lock()
            ))
            .bind(tenant)
            .bind(device_id)
            .bind(action_type)
            .fetch_all(&mut tx)
            .await?
            .into_iter()
            .map(DeviceActionRecord::from)
            .collect();
            let mut ids = Vec::with_capacity(records.len());
            for record in &records {
                let event = crate::machines::device_action::Event::CheckedIn { at: now };
                if let Some(transition) = step_device_action(record, event, now)? {
                    let next = transition
                        .to()
                        .ok_or_else(|| Error::data("check-in produced no state"))?
                        .clone();
                    write_device_action_state(&mut tx, record, &next).await?;
                }
                ids.push(record.id.clone());
            }
            let mut updated = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(record) = load_device_action(&mut tx, tenant, device_id, &id).await? {
                    updated.push(record);
                }
            }
            tx.commit().await?;
            Ok(updated)
        })
        .await
    }

    /// Record that a wake for a pending action reached the push service or device.
    pub async fn device_action_mark_delivered(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        op("mark device action delivered", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(record) = load_device_action(&mut tx, tenant, device_id, id).await? else {
                return Ok(None);
            };
            let event = crate::machines::device_action::Event::Delivered { at: now };
            if let Some(transition) = step_device_action(&record, event, now)? {
                let next = transition
                    .to()
                    .ok_or_else(|| Error::data("delivery produced no state"))?
                    .clone();
                write_device_action_state(&mut tx, &record, &next).await?;
            }
            let updated = load_device_action(&mut tx, tenant, device_id, id).await?;
            tx.commit().await?;
            Ok(updated)
        })
        .await
    }

    /// Fail a pending action that can no longer be delivered.
    pub async fn device_action_fail(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        error: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        op("fail device action", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(record) = load_device_action(&mut tx, tenant, device_id, id).await? else {
                return Ok(None);
            };
            let event = crate::machines::device_action::Event::Failed {
                code: error.to_owned(),
                at: now,
            };
            if let Some(transition) = step_device_action(&record, event, now)? {
                let next = transition
                    .to()
                    .ok_or_else(|| Error::data("failure produced no state"))?
                    .clone();
                write_device_action_state(&mut tx, &record, &next).await?;
            }
            let updated = load_device_action(&mut tx, tenant, device_id, id).await?;
            tx.commit().await?;
            Ok(updated)
        })
        .await
    }
}
