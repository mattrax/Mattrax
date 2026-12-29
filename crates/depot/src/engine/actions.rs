use android_dm_protocol::{CommandId, CommandOutcome, DeviceId};
use mttx_authz::{DevicesManage, DevicesRead, Grant, Granted, On, Requirement, Tenant};
use mttx_domain::audit::{AuditData, Outcome};
use mttx_domain::{CommandKind, DeviceActionKind, DeviceActionState, DevicePlatform};

use super::devices::leaves_management;
use super::*;
use crate::AppleStatus;
use crate::actions::{DeviceActionRequest, NewDeviceCommand};
use crate::apple::{AppleCommandReport, apple_request_type, command_status, fact_changes};
use crate::device::{Device, DeviceChange, DeviceGrant};
use crate::machines::device as machine;
use crate::machines::device_action::{DeviceAction, Event};
use crate::machines::{Stored, step};
use crate::sql::Text;

sql_row! {
    pub(super) struct DeviceActionRow {
        id: CommandId,
        tenant_id: TenantId,
        device_id: DeviceId,
        action_type: Text<CommandKind>,
        parameters: String,
        encrypted_secret: Option<String>,
        requested_at: Timestamp,
        requested_by: Option<Json<Actor>>,
        delivered_at: Option<Timestamp>,
        acknowledged_at: Option<Timestamp>,
        completed_at: Option<Timestamp>,
        cancelled_at: Option<Timestamp>,
        failed_at: Option<Timestamp>,
        error: Option<String>,
        result: Option<String>,
        state: CommandState,
        version: u64,
    }
}

impl From<DeviceActionRow> for DeviceActionRecord {
    fn from(row: DeviceActionRow) -> Self {
        Self {
            id: row.id,
            tenant_id: row.tenant_id,
            device_id: row.device_id,
            action_type: row.action_type.0,
            parameters: row.parameters,
            encrypted_secret: row.encrypted_secret,
            requested_at: row.requested_at,
            requested_by: row.requested_by.map(|actor| actor.0),
            delivered_at: row.delivered_at,
            acknowledged_at: row.acknowledged_at,
            completed_at: row.completed_at,
            cancelled_at: row.cancelled_at,
            failed_at: row.failed_at,
            error: row.error,
            result: row.result,
            state: row.state,
            version: row.version,
        }
    }
}

pub(super) async fn load_device_action<E>(
    executor: E,
    tenant: &TenantId,
    device_id: &DeviceId,
    id: &CommandId,
) -> Result<Option<DeviceActionRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let row = mttx_sql::query(format!(
        "SELECT {} FROM device_actions WHERE tenant_id = ? AND device_id = ? AND id = ?",
        DeviceActionRow::COLUMNS
    ))
    .bind(tenant)
    .bind(Text(device_id.clone()))
    .bind(Text(id.clone()))
    .fetch_optional::<DeviceActionRow>(executor)
    .await?;
    Ok(row.map(DeviceActionRecord::from))
}

impl Stored<DeviceActionRecord> for DeviceAction {
    fn load(record: &DeviceActionRecord) -> Result<crate::machines::device_action::State, Error> {
        use crate::machines::device_action::State;
        match record.state {
            CommandState::Queued => Ok(State::Queued),
            CommandState::Delivered => Ok(State::Delivered {
                at: record.delivered_at.unwrap_or(record.requested_at),
            }),
            CommandState::Deferred => Ok(State::Deferred {
                delivered_at: record.delivered_at.unwrap_or(record.requested_at),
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
            CommandState::Failed => Ok(State::Failed {
                code: record.error.clone().unwrap_or_default(),
                at: record.failed_at.unwrap_or(record.requested_at),
            }),
            CommandState::Cancelled => Ok(State::Cancelled {
                delivered_at: record.delivered_at,
                at: record.cancelled_at.unwrap_or(record.requested_at),
            }),
        }
    }

    fn store(
        record: &mut DeviceActionRecord,
        state: &crate::machines::device_action::State,
    ) -> Result<(), Error> {
        use crate::machines::device_action::State;
        let (delivered, acknowledged, completed, cancelled, failed, error) = match state {
            State::Queued => (None, None, None, None, None, None),
            State::Delivered { at } => (Some(*at), None, None, None, None, None),
            State::Deferred { delivered_at } => (Some(*delivered_at), None, None, None, None, None),
            State::Acknowledged { delivered_at, at } => {
                (*delivered_at, Some(*at), None, None, None, None)
            }
            State::Completed {
                delivered_at,
                acknowledged_at,
                at,
            } => (*delivered_at, *acknowledged_at, Some(*at), None, None, None),
            State::Failed { code, at } => (None, None, None, None, Some(*at), Some(code.as_str())),
            State::Cancelled { delivered_at, at } => {
                (*delivered_at, None, None, Some(*at), None, None)
            }
        };
        record.state = state.status();
        if !matches!(state, State::Failed { .. }) {
            record.delivered_at = delivered;
        }
        record.acknowledged_at = acknowledged;
        record.completed_at = completed;
        record.cancelled_at = cancelled.or(record
            .cancelled_at
            .filter(|_| matches!(state, State::Completed { .. })));
        record.failed_at = failed;
        record.error = error.map(str::to_owned);
        Ok(())
    }
}

pub(super) async fn write_device_action_state<E>(
    executor: E,
    record: &mut DeviceActionRecord,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let result = mttx_sql::query(
        "UPDATE device_actions SET
            state = ?, version = version + 1,
            delivered_at = ?, acknowledged_at = ?, completed_at = ?,
            cancelled_at = ?, failed_at = ?, error = ?, result = ?
         WHERE tenant_id = ? AND device_id = ? AND id = ? AND version = ?",
    )
    .bind(record.state.as_str())
    .bind(record.delivered_at)
    .bind(record.acknowledged_at)
    .bind(record.completed_at)
    .bind(record.cancelled_at)
    .bind(record.failed_at)
    .bind(record.error.as_deref())
    .bind(record.result.as_deref())
    .bind(&record.tenant_id)
    .bind(Text(record.device_id.clone()))
    .bind(Text(record.id.clone()))
    .bind(record.version)
    .execute(executor)
    .await?;
    if result.rows_affected() == 0 {
        return Err(Error::data(format!(
            "device action {} changed concurrently",
            record.id
        )));
    }
    record.version += 1;
    Ok(())
}

/// The commands an Apple device is sent: every action with an Apple command, and the internal query.
fn apple_commands() -> Vec<CommandKind> {
    DeviceActionKind::APPLE
        .iter()
        .copied()
        .map(CommandKind::Action)
        .chain([CommandKind::DeviceInformation])
        .collect()
}

/// Applies an Apple device's answer to a command it was sent, in the caller's transaction. Returns
/// the answered command, or `None` unless the device was sent it and it is still awaiting an answer.
pub(super) async fn answer_command(
    tx: &mut Transaction,
    tenant: &TenantId,
    device_id: &DeviceId,
    record: DeviceActionRecord,
    status: AppleStatus,
    result: Option<String>,
    now: Timestamp,
) -> Result<Option<DeviceActionRecord>, Error> {
    if record.delivered_at.is_none() {
        return Ok(None);
    }
    let (event, point) = match status {
        AppleStatus::NotNow => (Event::NotNow { at: now }, None),
        AppleStatus::Acknowledged => (
            Event::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at: now,
            },
            Some(machine::ActionPoint::Completed),
        ),
        AppleStatus::Error | AppleStatus::CommandFormatError | AppleStatus::Idle => (
            Event::Acknowledged {
                outcome: CommandOutcome::Failed,
                detail: Some(result.clone().unwrap_or_else(|| status.as_str().to_owned())),
                at: now,
            },
            Some(machine::ActionPoint::Failed),
        ),
    };
    let Some(mut next) = step::<DeviceAction, _>(&record, event, now)? else {
        return Ok(None);
    };
    if status != AppleStatus::NotNow {
        next.result = result;
    }
    write_device_action_state(&mut *tx, &mut next).await?;
    if let Some(point) = point {
        move_for_action(&mut *tx, tenant, device_id, next.action_type, point, now).await?;
    }
    Ok(Some(next))
}

impl Depot {
    /// Inserts a device action into the caller's transaction. Returns the pending
    /// action of the same type instead when there is one, and writes nothing then.
    async fn create_action_in(
        &self,
        tx: &mut Transaction,
        action: NewDeviceAction,
    ) -> Result<DeviceActionCreateOutcome, Error> {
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
        let lock = self.pool.dialect().lock();
        let device_sql = format!(
            "SELECT {} FROM devices WHERE tenant_id = ? AND id = ?{lock}",
            DeviceRow::COLUMNS
        );
        let Some(mut device) = mttx_sql::query(device_sql.as_str())
            .bind(&tenant_id)
            .bind(Text(device_id.clone()))
            .fetch_optional::<DeviceRow>(&mut *tx)
            .await?
            .map(Device::try_from)
            .transpose()?
        else {
            return Ok(DeviceActionCreateOutcome::DeviceNotFound);
        };
        let pending = mttx_sql::query(format!(
            "SELECT {} FROM device_actions
         WHERE tenant_id = ? AND device_id = ? AND action_type = ?
           AND state NOT IN ({terminal})
         ORDER BY requested_at, id LIMIT 1",
            DeviceActionRow::COLUMNS,
            terminal = sql_list(CommandState::TERMINAL, CommandState::as_str),
        ))
        .bind(&tenant_id)
        .bind(Text(device_id.clone()))
        .bind(Text(action_type))
        .fetch_optional::<DeviceActionRow>(&mut *tx)
        .await?;
        if let Some(row) = pending {
            return Ok(DeviceActionCreateOutcome::AlreadyPending(row.into()));
        }
        let cx = crate::machines::machine_cx(requested_at);
        let created = crate::machines::machine_run::<DeviceAction>(None, Event::Create, &cx)
            .map_err(|_| Error::data("device action creation was refused"))?;
        let created_state = created
            .to()
            .ok_or_else(|| Error::data("device action creation produced no state"))?;
        mttx_sql::query(
            "INSERT INTO device_actions
            (id, tenant_id, device_id, action_type, parameters, encrypted_secret,
             requested_at, requested_by, state, version)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0)",
        )
        .bind(Text(id.clone()))
        .bind(&tenant_id)
        .bind(Text(device_id.clone()))
        .bind(Text(action_type))
        .bind(parameters.as_str())
        .bind(encrypted_secret.as_deref())
        .bind(requested_at)
        .bind(requested_by.as_ref().map(Json))
        .bind(created_state.status().as_str())
        .execute(&mut *tx)
        .await?;
        if device.android().is_some() {
            wake_device(
                &mut *tx,
                &tenant_id,
                &device_id,
                WakeReason::CommandQueued,
                requested_at,
            )
            .await?;
        }
        if apply_action_point(
            &mut *tx,
            &mut device,
            action_type,
            machine::ActionPoint::Created,
            requested_at,
        )
        .await?
        {
            write_device(&mut *tx, &mut device).await?;
        }
        let record = load_device_action(&mut *tx, &tenant_id, &device_id, &id)
            .await?
            .ok_or_else(|| Error::data("created device action is missing"))?;
        Ok(DeviceActionCreateOutcome::Created(record))
    }

    /// Queues an internal command for the grant's device, or returns the pending command of the
    /// same type. Any grant on the device may queue one, since the command is the server's own
    /// query. Records no event: administrator requests go through `device_action_request`.
    pub async fn device_command_queue<R, P>(
        &self,
        grant: &Grant<R, On<Device, Tenant>, P>,
        command: NewDeviceCommand,
    ) -> Result<DeviceActionCreateOutcome, Error> {
        op("queue device command", async {
            let mut tx = begin_tx(&self.pool).await?;
            let outcome = self
                .create_action_in(
                    &mut tx,
                    NewDeviceAction {
                        id: command.id,
                        tenant_id: grant.tenant().clone(),
                        device_id: grant.scope().resource().id.clone(),
                        action_type: command.action_type,
                        parameters: command.parameters,
                        encrypted_secret: command.encrypted_secret,
                        requested_at: command.requested_at,
                        requested_by: None,
                    },
                )
                .await?;
            tx.commit().await?;
            Ok(outcome)
        })
        .await
    }

    /// Request an action for one device as an administrator. The `device_action.created`
    /// event commits with a new action. A request that returns the pending action of the
    /// same type records nothing.
    pub async fn device_action_request(
        &self,
        grant: &Grant<DevicesManage, On<Device, Tenant>>,
        request: DeviceActionRequest,
    ) -> Result<DeviceActionCreateOutcome, Error> {
        op("request device action", async {
            let DeviceActionRequest {
                id,
                action,
                parameters,
                encrypted_secret,
                requested_at,
            } = request;
            let device_id = grant.scope().resource().id.clone();
            let mut tx = begin_tx(&self.pool).await?;
            let outcome = self
                .create_action_in(
                    &mut tx,
                    NewDeviceAction {
                        id: id.clone(),
                        tenant_id: grant.tenant().clone(),
                        device_id: device_id.clone(),
                        action_type: CommandKind::Action(action.kind()),
                        parameters,
                        encrypted_secret,
                        requested_at,
                        requested_by: Some(grant.principal().actor().clone()),
                    },
                )
                .await?;
            if let DeviceActionCreateOutcome::Created(_) = outcome {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DeviceActionCreated {
                        device: device_id,
                        action: id,
                        action_type: action,
                    },
                )
                .await?;
            }
            tx.commit().await?;
            Ok(outcome)
        })
        .await
    }

    /// One action of a bound device. The get-action route requires `devices:manage`,
    /// because its response carries the PIN, so this accepts any requirement the grant holds.
    pub async fn device_action_get<R: Requirement>(
        &self,
        grant: &Grant<R, On<Device, Tenant>>,
        id: &CommandId,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        op("get device action", async {
            load_device_action(&self.pool, grant.tenant(), &grant.scope().resource().id, id).await
        })
        .await
    }

    /// Records that the lock PIN of one of the bound device's actions was read, before the PIN is
    /// returned. The read fails when the record can't be written.
    pub async fn device_action_pin_read(
        &self,
        grant: &Grant<DevicesManage, On<Device, Tenant>>,
        action: &CommandId,
    ) -> Result<(), Error> {
        op("record a device action PIN read", async {
            let event = self.audit(
                grant,
                Outcome::Success,
                AuditData::DeviceActionPinRead {
                    device: grant.scope().resource().id.clone(),
                    action: action.clone(),
                },
            );
            self.audit_append(&event).await
        })
        .await
    }

    /// The bound device's requested actions, oldest first. Internal commands, such as
    /// Apple's DeviceInformation query, are left out.
    pub async fn device_action_list(
        &self,
        grant: &Grant<DevicesRead, On<Device, Tenant>>,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        op("list device actions", async {
            self.device_command_rows(
                grant.tenant(),
                &grant.scope().resource().id,
                " AND requested_by IS NOT NULL",
            )
            .await
        })
        .await
    }

    /// Every command the device has, requested or internal, oldest first.
    pub async fn device_command_list(
        &self,
        tenant: &TenantId,
        device_id: &DeviceId,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        op("list device commands", async {
            self.device_command_rows(tenant, device_id, "").await
        })
        .await
    }

    async fn device_command_rows(
        &self,
        tenant: &TenantId,
        device_id: &DeviceId,
        filter: &str,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        let rows = mttx_sql::query(format!(
            "SELECT {} FROM device_actions WHERE tenant_id = ? AND device_id = ?{filter} ORDER BY requested_at ASC, id ASC",
            DeviceActionRow::COLUMNS
        ))
        .bind(tenant)
        .bind(Text(device_id.clone()))
        .fetch_all::<DeviceActionRow>(&self.pool)
        .await?;
        Ok(rows.into_iter().map(DeviceActionRecord::from).collect())
    }

    /// One page of the bound device's requested actions, newest first.
    pub async fn device_action_page(
        &self,
        grant: &Grant<DevicesRead, On<Device, Tenant>>,
        filter: DeviceActionListFilter,
    ) -> Result<DeviceActionPage, Error> {
        op("list device action page", async {
            let limit = page_limit(filter.limit);
            let mut query = mttx_sql::query(format!(
                "SELECT {} FROM device_actions WHERE tenant_id = ? AND device_id = ? AND requested_by IS NOT NULL",
                DeviceActionRow::COLUMNS
            ))
            .bind(grant.tenant())
            .bind(Text(grant.scope().resource().id.clone()));
            if let Some(state) = filter.state {
                query = match state {
                    DeviceActionState::Delivered => query.push(" AND state IN ('delivered', 'deferred')"),
                    _ => query.push(" AND state = ?").bind(state.as_str()),
                };
            }
            if let Some(cursor) = &filter.cursor {
                query = query
                    .push(" AND (requested_at < ? OR (requested_at = ? AND id < ?))")
                    .bind(cursor.requested_at)
                    .bind(cursor.requested_at)
                    .bind(Text(cursor.id.clone()));
            }
            let rows = query
                .push(" ORDER BY requested_at DESC, id DESC LIMIT ?")
                .bind(limit as i64 + 1)
                .fetch_all::<DeviceActionRow>(&self.pool)
                .await?;
            let items: Vec<DeviceActionRecord> =
                rows.into_iter().map(DeviceActionRecord::from).collect();
            let (items, next_cursor) = split_page(items, limit, |record| record.id.clone());
            Ok(DeviceActionPage { items, next_cursor })
        })
        .await
    }

    /// Count the actions of each device in the grant's tenant that have not reached a
    /// final state. Devices with none are absent.
    pub async fn device_action_pending_counts(
        &self,
        grant: &Grant<DevicesRead>,
        device_ids: &[DeviceId],
    ) -> Result<std::collections::BTreeMap<DeviceId, u32>, Error> {
        op("count pending device actions", async {
            if device_ids.is_empty() {
                return Ok(std::collections::BTreeMap::new());
            }
            let sql = format!(
                "SELECT device_id, COUNT(*) FROM device_actions
         WHERE tenant_id = ? AND device_id IN ({})
           AND requested_by IS NOT NULL
           AND state IN ({active})
         GROUP BY device_id",
                placeholders(device_ids.len()),
                active = sql_list(CommandState::ACTIVE, CommandState::as_str),
            );
            let mut query = mttx_sql::query(sql.as_str()).bind(grant.tenant());
            for device_id in device_ids {
                query = query.bind(Text(device_id.clone()));
            }
            let mut counts = std::collections::BTreeMap::new();
            for (Text(device_id), count) in
                query.fetch_all::<(Text<DeviceId>, i64)>(&self.pool).await?
            {
                let count = u32::try_from(count)
                    .map_err(|_| Error::data(format!("invalid pending action count {count}")))?;
                counts.insert(device_id, count);
            }
            Ok(counts)
        })
        .await
    }

    /// Cancels a bound device's action before it is delivered. The
    /// `device_action.cancelled` event commits with the cancel. A refused cancel records nothing.
    pub async fn device_action_cancel(
        &self,
        grant: &Grant<DevicesManage, On<Device, Tenant>>,
        id: &CommandId,
        now: Timestamp,
    ) -> Result<DeviceActionCancelOutcome, Error> {
        op("cancel device action", async {
            let tenant = grant.tenant();
            let device_id = &grant.scope().resource().id;
            let mut tx = begin_tx(&self.pool).await?;
            let Some(record) = load_device_action(&mut tx, tenant, device_id, id).await? else {
                return Ok(DeviceActionCancelOutcome::NotFound);
            };
            let event = Event::Cancel { at: now };
            let Some(mut updated) = step::<DeviceAction, _>(&record, event, now)? else {
                return Ok(DeviceActionCancelOutcome::InvalidState(record));
            };
            write_device_action_state(&mut tx, &mut updated).await?;
            move_for_action(
                &mut tx,
                tenant,
                device_id,
                updated.action_type,
                machine::ActionPoint::Cancelled,
                now,
            )
            .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceActionCancelled {
                    device: device_id.clone(),
                    action: id.clone(),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(DeviceActionCancelOutcome::Cancelled(updated))
        })
        .await
    }

    /// Complete pending actions of one type when the grant's device checks in.
    pub async fn device_action_complete_pending(
        &self,
        grant: &DeviceGrant,
        action_type: CommandKind,
        now: Timestamp,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        op("complete pending device actions", async {
            let mut tx = begin_tx(&self.pool).await?;
            let records: Vec<DeviceActionRecord> = mttx_sql::query(format!(
                "SELECT {} FROM device_actions
         WHERE tenant_id = ? AND device_id = ? AND action_type = ?
           AND state NOT IN ({terminal})
         ORDER BY requested_at ASC, id ASC{}",
                DeviceActionRow::COLUMNS,
                self.pool.dialect().lock(),
                terminal = sql_list(CommandState::TERMINAL, CommandState::as_str),
            ))
            .bind(grant.tenant())
            .bind(Text(grant.scope().resource().id.clone()))
            .bind(Text(action_type))
            .fetch_all::<DeviceActionRow>(&mut tx)
            .await?
            .into_iter()
            .map(DeviceActionRecord::from)
            .collect();
            let mut updated = Vec::with_capacity(records.len());
            for record in records {
                let event = Event::CheckedIn { at: now };
                match step::<DeviceAction, _>(&record, event, now)? {
                    Some(mut next) => {
                        write_device_action_state(&mut tx, &mut next).await?;
                        updated.push(next);
                    }
                    None => updated.push(record),
                }
            }
            tx.commit().await?;
            Ok(updated)
        })
        .await
    }

    /// Records an Apple device's command report in one transaction: the facts it answered, the
    /// result of the command it named, and the next command to send. Records the check-in, then
    /// `device.sync` for changed facts, `device.command_result` when the report names a command,
    /// and `device.command_delivered` for a command handed out. Returns the command handed out,
    /// or `None` when the device has none for this report. Commands sent but not yet answered
    /// are sent again; with `NotNow`, deferred commands wait for the next session.
    pub async fn apple_command_report(
        &self,
        grant: &DeviceGrant,
        report: AppleCommandReport,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        op("record Apple command report", async {
            let tenant = grant.tenant();
            let device_id = grant.scope().resource().id.clone();
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, &device_id)
                .await?
                .filter(|device| device.apple().is_some())
            else {
                return Err(Error::data("Apple device is missing"));
            };
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCheckin {
                    device: device_id.clone(),
                    platform: DevicePlatform::Apple,
                    message: report.checkin,
                },
            )
            .await?;
            if let Some(facts) = report.facts {
                let changed = device
                    .apple()
                    .map(|apple| fact_changes(&apple.facts, &facts))
                    .unwrap_or_default();
                apply_change(&mut device, DeviceChange::AppleFacts(facts), now)?;
                write_device(&mut tx, &mut device).await?;
                if !changed.is_empty() {
                    self.record(
                        &mut tx,
                        grant,
                        Outcome::Success,
                        AuditData::DeviceSync {
                            device: device_id.clone(),
                            platform: DevicePlatform::Apple,
                            applied: 0,
                            failures: Vec::new(),
                            facts: changed,
                        },
                    )
                    .await?;
                }
            }
            if let Some(command) = report.command {
                let record = load_device_action(&mut tx, tenant, &device_id, &command).await?;
                let request_type = record
                    .as_ref()
                    .and_then(|record| apple_request_type(record.action_type))
                    .map(str::to_owned);
                if let Some(record) = record {
                    let before = load_device(&mut tx, tenant, &device_id)
                        .await?
                        .map(|device| device.state);
                    answer_command(
                        &mut tx,
                        tenant,
                        &device_id,
                        record,
                        report.status,
                        report.result,
                        now,
                    )
                    .await?;
                    let after = load_device(&mut tx, tenant, &device_id)
                        .await?
                        .map(|device| device.state);
                    if let (Some(before), Some(after)) = (before, after)
                        && leaves_management(before, after)
                    {
                        self.record(
                            &mut tx,
                            grant,
                            Outcome::Success,
                            AuditData::DeviceUnenrolled {
                                device: device_id.clone(),
                                platform: DevicePlatform::Apple,
                                reason: None,
                            },
                        )
                        .await?;
                    }
                }
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DeviceCommandResult {
                        device: device_id.clone(),
                        command,
                        request_type,
                        status: command_status(report.status),
                        errors: report.errors,
                    },
                )
                .await?;
            }
            let next: Option<DeviceActionRecord> = mttx_sql::query(format!(
                "SELECT {} FROM device_actions
         WHERE tenant_id = ? AND device_id = ?
           AND state IN ({states}) AND action_type IN ({apple})
         ORDER BY requested_at, id LIMIT 1{}",
                DeviceActionRow::COLUMNS,
                self.pool.dialect().lock(),
                states = if report.status == AppleStatus::NotNow {
                    "'queued', 'delivered'"
                } else {
                    "'queued', 'delivered', 'deferred'"
                },
                apple = sql_list(&apple_commands(), CommandKind::as_str),
            ))
            .bind(tenant)
            .bind(Text(device_id.clone()))
            .fetch_optional::<DeviceActionRow>(&mut tx)
            .await?
            .map(DeviceActionRecord::from);
            let Some(record) = next else {
                tx.commit().await?;
                return Ok(None);
            };
            let event = Event::Delivered { at: now };
            let Some(mut delivered) = step::<DeviceAction, _>(&record, event, now)? else {
                tx.commit().await?;
                return Ok(None);
            };
            write_device_action_state(&mut tx, &mut delivered).await?;
            let request_type = apple_request_type(delivered.action_type)
                .ok_or_else(|| Error::data("Apple command has no request type"))?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCommandDelivered {
                    device: device_id,
                    command: delivered.id.clone(),
                    request_type: request_type.to_owned(),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(Some(delivered))
        })
        .await
    }

    /// Record that a wake for a pending action reached the push service or device.
    pub async fn device_action_mark_delivered(
        &self,
        tenant: &TenantId,
        device_id: &DeviceId,
        id: &CommandId,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        op("mark device action delivered", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(record) = load_device_action(&mut tx, tenant, device_id, id).await? else {
                return Ok(None);
            };
            let event = Event::Delivered { at: now };
            let updated = match step::<DeviceAction, _>(&record, event, now)? {
                Some(mut next) => {
                    write_device_action_state(&mut tx, &mut next).await?;
                    Some(next)
                }
                None => Some(record),
            };
            tx.commit().await?;
            Ok(updated)
        })
        .await
    }

    /// Fail a pending action that can no longer be delivered.
    pub async fn device_action_fail(
        &self,
        tenant: &TenantId,
        device_id: &DeviceId,
        id: &CommandId,
        error: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        op("fail device action", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(record) = load_device_action(&mut tx, tenant, device_id, id).await? else {
                return Ok(None);
            };
            let event = Event::Failed {
                code: error.to_owned(),
                at: now,
            };
            let updated = match step::<DeviceAction, _>(&record, event, now)? {
                Some(mut next) => {
                    write_device_action_state(&mut tx, &mut next).await?;
                    move_for_action(
                        &mut tx,
                        tenant,
                        device_id,
                        next.action_type,
                        machine::ActionPoint::Failed,
                        now,
                    )
                    .await?;
                    Some(next)
                }
                None => Some(record),
            };
            tx.commit().await?;
            Ok(updated)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machines::device_action::State;
    use mttx_domain::{Identifier, SystemClock, SystemEntropy};

    type Raw = (u8, Option<i32>, Option<i32>, i32, String);

    fn time(seconds: i32) -> Timestamp {
        Timestamp::from_unix_timestamp(i64::from(seconds)).expect("valid timestamp")
    }

    fn state_from((variant, delivered, acknowledged, seconds, code): Raw) -> State {
        let at = time(seconds);
        match variant % 7 {
            0 => State::Queued,
            1 => State::Delivered { at },
            2 => State::Deferred { delivered_at: at },
            3 => State::Acknowledged {
                delivered_at: delivered.map(time),
                at,
            },
            4 => State::Completed {
                delivered_at: delivered.map(time),
                acknowledged_at: acknowledged.map(time),
                at,
            },
            5 => State::Failed { code, at },
            _ => State::Cancelled {
                delivered_at: delivered.map(time),
                at,
            },
        }
    }

    fn blank() -> DeviceActionRecord {
        DeviceActionRecord {
            id: CommandId::from_label("action"),
            tenant_id: TenantId::generate(&SystemClock, &SystemEntropy),
            device_id: DeviceId::from_label("device"),
            action_type: CommandKind::Action(DeviceActionKind::Sync),
            parameters: "{}".to_owned(),
            encrypted_secret: None,
            requested_at: time(0),
            requested_by: None,
            delivered_at: None,
            acknowledged_at: None,
            completed_at: None,
            cancelled_at: None,
            failed_at: None,
            error: None,
            result: None,
            state: CommandState::Queued,
            version: 0,
        }
    }

    fn store(record: &mut DeviceActionRecord, state: &State) {
        <DeviceAction as Stored<DeviceActionRecord>>::store(record, state).expect("store");
    }

    fn load(record: &DeviceActionRecord) -> Option<State> {
        <DeviceAction as Stored<DeviceActionRecord>>::load(record).ok()
    }

    #[tear_pbt::test]
    fn stored_state_round_trips_from_a_blank_record(raw: Raw) {
        let state = state_from(raw);
        let mut record = blank();
        store(&mut record, &state);
        assert_eq!(load(&record), Some(state));
    }

    #[tear_pbt::test]
    fn stored_state_round_trips_over_any_previously_stored_state(previous: Raw, raw: Raw) {
        let mut record = blank();
        store(&mut record, &state_from(previous));
        let state = state_from(raw);
        store(&mut record, &state);
        assert_eq!(load(&record), Some(state));
    }
}
