use super::*;
use crate::machines::device as machine;
use crate::sql::{Text, sql_list};
use mttx_authz::{Grant, Granted, Server, Sweep, System};
use mttx_domain::DeviceActionKind;
use mttx_domain::audit::{AuditData, Outcome};
use std::num::NonZeroU64;

sql_row! {
    struct WakeRecord {
        wake_seq: u64,
        wake_reason: Option<Text<WakeReason>>,
        wake_at: Option<Timestamp>,
    }
}

pub(super) async fn wake_device<E>(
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
        "UPDATE devices SET wake_seq = wake_seq + 1, wake_reason = ?, wake_at = ?
         WHERE tenant_id = ? AND id = ?",
    )
    .bind(Text(reason))
    .bind(now)
    .bind(tenant)
    .bind(Text(device.clone()))
    .execute(executor)
    .await?;
    Ok(())
}

pub(super) async fn wake_android_devices(
    tx: &mut Transaction,
    tenant: &TenantId,
    now: Timestamp,
) -> Result<(), Error> {
    mttx_sql::query(
        "UPDATE devices SET wake_seq = wake_seq + 1, wake_reason = ?, wake_at = ?
         WHERE tenant_id = ? AND platform = 'android' AND state IN ('enrolled','unenrolling')",
    )
    .bind(Text(WakeReason::DesiredStateChanged))
    .bind(now)
    .bind(tenant)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

impl Depot {
    /// The wake state of the grant's device, or `None` when the device does not exist.
    pub async fn device_wake_get(&self, grant: &DeviceGrant) -> Result<Option<DeviceWake>, Error> {
        op("get device wake", async {
            let row = mttx_sql::query(
                "SELECT wake_seq, wake_reason, wake_at FROM devices WHERE tenant_id = ? AND id = ?",
            )
            .bind(grant.tenant())
            .bind(Text(grant.principal().device.clone()))
            .fetch_optional::<WakeRecord>(&self.pool)
            .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            let wake = match (NonZeroU64::new(row.wake_seq), row.wake_reason, row.wake_at) {
                (Some(seq), Some(reason), Some(at)) => DeviceWake::Woken {
                    seq,
                    reason: reason.0,
                    at,
                },
                (None, None, None) => DeviceWake::Never,
                _ => return Err(Error::data("device wake state is inconsistent")),
            };
            Ok(Some(wake))
        })
        .await
    }

    /// Move devices whose work profile disappeared past the confirmation window
    /// to `unenroll_unconfirmed`. The sweep spans tenants, so each `device.unenrolled`
    /// event names its device's tenant and is written in the same transaction.
    pub async fn android_cleanup(
        &self,
        grant: &Grant<Sweep, Server, System>,
        now: Timestamp,
        unenroll_window_cutoff: Timestamp,
    ) -> Result<(), Error> {
        op("Android cleanup", async {
            let mut tx = begin_tx(&self.pool).await?;
            let due: Vec<(TenantId, DeviceId)> = mttx_sql::query(format!(
                "SELECT tenant_id, id FROM devices
         WHERE platform = 'android' AND state = 'unenrolling'
           AND EXISTS (
               SELECT 1 FROM device_actions a
               WHERE a.tenant_id = devices.tenant_id AND a.device_id = devices.id
                 AND a.action_type IN ({lifecycle})
                 AND a.cancelled_at IS NULL AND a.failed_at IS NULL
                 AND a.completed_at IS NULL
                 AND COALESCE(a.acknowledged_at, a.delivered_at, a.requested_at) < ?
           )",
                lifecycle = sql_list(DeviceActionKind::LIFECYCLE, DeviceActionKind::as_str),
            ))
            .bind(unenroll_window_cutoff)
            .fetch_all(&mut tx)
            .await?;
            for (tenant, device_id) in due {
                let Some(mut device) = load_device(&mut tx, &tenant, &device_id).await? else {
                    continue;
                };
                if machine::step(&mut device, machine::Event::UnenrollUnconfirmed, now).is_ok() {
                    write_device(&mut tx, &mut device).await?;
                    self.record_in(
                        &mut tx,
                        &tenant,
                        grant,
                        Outcome::Success,
                        AuditData::DeviceUnenrolled {
                            device: device_id,
                            platform: DevicePlatform::Android,
                            reason: Some("unenroll_unconfirmed".to_owned()),
                        },
                    )
                    .await?;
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
