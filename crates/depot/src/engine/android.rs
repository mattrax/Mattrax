use super::*;
use crate::machines::device::Device;
use crate::machines::{Stored, step};
use crate::sql::Text;

sql_row! {
    struct WakeRecord {
        id: i64,
        tenant_id: TenantId,
        device_id: Text<DeviceId>,
        reason: Text<WakeReason>,
        created_at: Timestamp,
    }
}

impl From<WakeRecord> for WakeRow {
    fn from(record: WakeRecord) -> Self {
        Self {
            id: record.id,
            tenant_id: record.tenant_id,
            device_id: record.device_id.0,
            reason: record.reason.0,
            created_at: record.created_at,
        }
    }
}

pub(super) fn encode_android_platform_state(device: &DeviceRecord) -> Result<String, Error> {
    AndroidPlatformState {
        created_at: Some(device.created_at),
        last_status_token: device.last_status_token.clone(),
        statuses: device.statuses.clone(),
        last_error: device.last_error.clone(),
    }
    .encode()
}

pub(super) fn android_platform_state_of(device: &DeviceRecord) -> AndroidPlatformState {
    AndroidPlatformState {
        created_at: Some(device.created_at),
        last_status_token: device.last_status_token.clone(),
        statuses: device.statuses.clone(),
        last_error: device.last_error.clone(),
    }
}

impl Stored<DeviceRecord> for Device {
    fn load(device: &DeviceRecord) -> Result<crate::machines::device::State, Error> {
        use crate::machines::device::{PlatformChannel, Resume, State};
        let data = android_platform_state_of(device);
        match device.state {
            DeviceState::Enrolled => Ok(State::Enrolled(PlatformChannel::Android(data))),
            DeviceState::Unenrolling => Ok(State::Unenrolling {
                data: PlatformChannel::Android(data),
                resume: Resume::Enrolled,
            }),
            DeviceState::UnenrollUnconfirmed => Ok(State::UnenrollUnconfirmed(data)),
            DeviceState::Unenrolled => Ok(State::Unenrolled(PlatformChannel::Android(data))),
            DeviceState::Revoked => Ok(State::Revoked(PlatformChannel::Android(data))),
            DeviceState::Enrolling => Err(Error::data(
                "an Android device cannot be enrolling".to_owned(),
            )),
        }
    }

    fn store(
        device: &mut DeviceRecord,
        state: &crate::machines::device::State,
    ) -> Result<(), Error> {
        use crate::machines::device::State;
        device.state = match state {
            State::Enrolled(channel) if channel.as_android().is_some() => DeviceState::Enrolled,
            State::Unenrolling { data, .. } if data.as_android().is_some() => {
                DeviceState::Unenrolling
            }
            State::UnenrollUnconfirmed(_) => DeviceState::UnenrollUnconfirmed,
            State::Unenrolled(channel) if channel.as_android().is_some() => DeviceState::Unenrolled,
            State::Revoked(channel) if channel.as_android().is_some() => DeviceState::Revoked,
            _ => {
                return Err(Error::data("machine returned another platform"));
            }
        };
        let data = state
            .android()
            .ok_or_else(|| Error::data("missing Android platform state"))?;
        device.last_status_token = data.last_status_token.clone();
        device.statuses = data.statuses.clone();
        device.last_error = data.last_error.clone();
        if let Some(created_at) = data.created_at {
            device.created_at = created_at;
        }
        Ok(())
    }
}

pub(super) async fn insert_wake_row<E>(
    executor: E,
    tenant: &TenantId,
    device: &DeviceId,
    reason: WakeReason,
    now: Timestamp,
) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(
        "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(tenant)
    .bind(Text(device.clone()))
    .bind(Text(reason))
    .bind(now)
    .execute(executor)
    .await?;
    Ok(())
}

pub(super) async fn wake_devices_for_new_version(
    tx: &mut Transaction,
    tenant: &TenantId,
    now: Timestamp,
) -> Result<(), Error> {
    mttx_sql::query(
        "INSERT INTO wake_rows (tenant_id, device_id, reason, created_at)
         SELECT ?, id, ?, ? FROM devices WHERE tenant_id = ? AND platform = 'android'",
    )
    .bind(tenant)
    .bind(Text(WakeReason::DesiredStateChanged))
    .bind(now)
    .bind(tenant)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

impl Depot {
    pub async fn wake_list_after(
        &self,
        device: &DeviceId,
        after_id: i64,
        limit: u32,
    ) -> Result<Vec<WakeRow>, Error> {
        op("list wake rows", async {
            let limit = i64::from(limit.clamp(1, 200));
            let rows = mttx_sql::query(format!(
                "SELECT {} FROM wake_rows WHERE device_id = ? AND id > ? ORDER BY id ASC LIMIT ?",
                WakeRecord::COLUMNS
            ))
            .bind(Text(device.clone()))
            .bind(after_id)
            .bind(limit)
            .fetch_all::<WakeRecord>(&self.pool)
            .await?;
            Ok(rows.into_iter().map(WakeRow::from).collect())
        })
        .await
    }

    pub async fn wake_latest_id(&self) -> Result<i64, Error> {
        op("get latest wake row id", async {
            let (latest,): (Option<i64>,) = mttx_sql::query("SELECT MAX(id) FROM wake_rows")
                .fetch_one::<(Option<i64>,)>(&self.pool)
                .await?;
            Ok(latest.unwrap_or(0))
        })
        .await
    }

    /// Move devices whose work profile disappeared past the confirmation window
    /// to `unenroll_unconfirmed`.
    pub async fn android_cleanup(
        &self,
        now: Timestamp,
        unenroll_window_cutoff: Timestamp,
    ) -> Result<(), Error> {
        op("Android cleanup", async {
            let mut tx = begin_tx(&self.pool).await?;
            let due: Vec<(TenantId, String)> = mttx_sql::query(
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
            .bind(unenroll_window_cutoff)
            .fetch_all(&mut tx)
            .await?;
            for (tenant, device_id) in due {
                let device_id = DeviceId::new(device_id);
                let Some(device) = load_device(&mut tx, &tenant, &device_id).await? else {
                    continue;
                };
                if let Some(mut next) = step::<Device, _>(
                    &device,
                    crate::machines::device::Event::UnenrollUnconfirmed,
                    now,
                )? {
                    write_device_mutable(&mut tx, &mut next).await?;
                }
            }

            tx.commit().await?;
            Ok(())
        })
        .await
    }
}

/// Record the stable policy identity of each source key of a deployment. Runs in
/// the transaction that creates the deployment.
pub(super) async fn write_policy_mappings(
    tx: &mut Transaction,
    tenant: &TenantId,
    policies: &[(String, PolicyId)],
) -> Result<(), Error> {
    for (source_key, policy_id) in policies {
        mttx_sql::query("DELETE FROM android_policies WHERE tenant_id = ? AND source_key = ?")
            .bind(tenant)
            .bind(source_key.as_str())
            .execute(&mut *tx)
            .await?;
        mttx_sql::query(
            "INSERT INTO android_policies (tenant_id, source_key, policy_id) VALUES (?, ?, ?)",
        )
        .bind(tenant)
        .bind(source_key.as_str())
        .bind(policy_id.as_str())
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}
