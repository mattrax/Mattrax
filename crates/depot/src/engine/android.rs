use super::*;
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

pub(super) fn android_device_machine_state(
    device: &DeviceRecord,
) -> Result<crate::machines::device::State, Error> {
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

pub(super) fn apply_android_machine_state(
    device: &mut DeviceRecord,
    state: &crate::machines::device::State,
) -> Result<(), Error> {
    use crate::machines::device::State;
    device.state = match state {
        State::Enrolled(channel) if channel.as_android().is_some() => DeviceState::Enrolled,
        State::Unenrolling { data, .. } if data.as_android().is_some() => DeviceState::Unenrolling,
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

pub(super) fn step_android_device_state(
    device: &mut DeviceRecord,
    event: crate::machines::device::Event,
    now: Timestamp,
) -> Result<bool, Error> {
    let state = android_device_machine_state(device)?;
    let cx = crate::machines::machine_cx(now);
    match crate::machines::machine_run::<crate::machines::device::Device>(Some(&state), event, &cx)
    {
        Ok(transition) => {
            let next = transition
                .to()
                .ok_or_else(|| Error::data("device machine deleted a live device"))?;
            apply_android_machine_state(device, next)?;
            Ok(true)
        }
        Err(_) => Ok(false),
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
            let rows = mttx_sql::query_as::<WakeRecord>(format!(
                "SELECT {} FROM wake_rows WHERE device_id = ? AND id > ? ORDER BY id ASC LIMIT ?",
                WakeRecord::COLUMNS
            ))
            .bind(Text(device.clone()))
            .bind(after_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
            Ok(rows.into_iter().map(WakeRow::from).collect())
        })
        .await
    }

    pub async fn wake_latest_id(&self) -> Result<i64, Error> {
        op("get latest wake row id", async {
            let latest: Option<i64> =
                mttx_sql::query_scalar::<Option<i64>>("SELECT MAX(id) FROM wake_rows")
                    .fetch_one(&self.pool)
                    .await?;
            Ok(latest.unwrap_or(0))
        })
        .await
    }

    /// Clean expired enrollment material and old manifests, and move devices
    /// whose work profile disappeared past the confirmation window to
    /// `unenroll_unconfirmed`.
    pub async fn android_cleanup(
        &self,
        now: Timestamp,
        manifest_cutoff: Timestamp,
        unenroll_window_cutoff: Timestamp,
    ) -> Result<CleanupCounts, Error> {
        op("Android cleanup", async {
            let mut tx = begin_tx(&self.pool).await?;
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
            .bind(manifest_cutoff)
            .execute(&mut tx)
            .await?
            .rows_affected();

            let due: Vec<(TenantId, String)> = mttx_sql::query_as(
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
                let Some(mut device) = load_device(&mut tx, &tenant, &device_id).await? else {
                    continue;
                };
                let expected_version = device.version;
                if step_android_device_state(
                    &mut device,
                    crate::machines::device::Event::UnenrollUnconfirmed,
                    now,
                )? {
                    write_device_mutable(&mut tx, &device, expected_version).await?;
                }
            }

            tx.commit().await?;
            Ok(CleanupCounts { manifests })
        })
        .await
    }
}

pub(super) async fn backend_policy_mapping_put(
    pool: &Pool,
    tenant: &TenantId,
    source_key: &str,
    policy_id: &PolicyId,
    revision: &str,
) -> Result<(), Error> {
    op("put Android policy mapping", async {
        let sql = format!(
            "INSERT INTO android_policies (tenant_id, source_key, policy_id, revision)
         VALUES (?, ?, ?, ?){}",
            pool.dialect()
                .upsert("tenant_id, source_key", &["policy_id", "revision"])
        );
        mttx_sql::query(sql.as_str())
            .bind(tenant)
            .bind(source_key)
            .bind(policy_id.as_str())
            .bind(revision)
            .execute(pool)
            .await?;
        Ok(())
    })
    .await
}

pub(super) async fn backend_declaration_put(
    pool: &Pool,
    clock: &dyn Clock,
    tenant: &TenantId,
    declaration: &Declaration,
) -> Result<(), Error> {
    op("put Android declaration", async {
        let content = serde_json::to_string(declaration)?;
        let sql = format!(
            "INSERT INTO android_declarations
            (tenant_id, declaration_id, token, content, created_at)
         VALUES (?, ?, ?, ?, ?){}",
            pool.dialect()
                .insert_ignore("tenant_id, declaration_id, token", "declaration_id")
        );
        mttx_sql::query(sql.as_str())
            .bind(tenant)
            .bind(declaration.id().as_str())
            .bind(declaration.token().clone())
            .bind(content)
            .bind(clock.now())
            .execute(pool)
            .await?;
        Ok(())
    })
    .await
}

pub(super) async fn backend_manifest_put(
    pool: &Pool,
    clock: &dyn Clock,
    tenant: &TenantId,
    manifest: &Manifest,
) -> Result<(), Error> {
    op("put Android manifest", async {
        let content = serde_json::to_string(manifest)?;
        let sql = format!(
            "INSERT INTO android_manifests (tenant_id, token, manifest, created_at)
         VALUES (?, ?, ?, ?){}",
            pool.dialect().insert_ignore("tenant_id, token", "token")
        );
        mttx_sql::query(sql.as_str())
            .bind(tenant)
            .bind(manifest.token.clone())
            .bind(content)
            .bind(clock.now())
            .execute(pool)
            .await?;
        Ok(())
    })
    .await
}

pub(super) async fn backend_deployment_manifest_set(
    pool: &Pool,
    tenant: &TenantId,
    version: DeploymentVersion,
    manifest_token: &Sha256,
) -> Result<(), Error> {
    op("set deployment Android manifest", async {
        let sql = format!(
            "INSERT INTO deployment_android (tenant_id, version, manifest_token)
         VALUES (?, ?, ?){}",
            pool.dialect()
                .upsert("tenant_id, version", &["manifest_token"])
        );
        mttx_sql::query(sql.as_str())
            .bind(tenant)
            .bind(version)
            .bind(manifest_token.clone())
            .execute(pool)
            .await?;
        Ok(())
    })
    .await
}
