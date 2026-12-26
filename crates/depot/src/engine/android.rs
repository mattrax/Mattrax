use super::*;

pub(super) fn encode_android_platform_state(
    device: &DeviceRecord,
    operation: &'static str,
) -> Result<String, Error> {
    AndroidPlatformState {
        created_at: Some(device.created_at),
        last_status_token: device.last_status_token.clone(),
        statuses: device.statuses.clone(),
        last_error: device.last_error.clone(),
    }
    .encode(operation)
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
        DeviceState::Enrolling => Err(data_error(
            "load Android device",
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
            return Err(data_error(
                "step Android device",
                "machine returned another platform".to_owned(),
            ));
        }
    };
    let data = state.android().ok_or_else(|| {
        data_error(
            "step Android device",
            "missing Android platform state".to_owned(),
        )
    })?;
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
    operation: &'static str,
) -> Result<bool, Error> {
    let state = android_device_machine_state(device)?;
    let cx = crate::machines::machine_cx(now);
    match crate::machines::machine_run::<crate::machines::device::Device>(Some(&state), event, &cx)
    {
        Ok(transition) => {
            let next = transition.to().ok_or_else(|| {
                data_error(operation, "device machine deleted a live device".to_owned())
            })?;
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
    .bind(now.to_sql_text())
    .execute(executor)
    .await
    .db(operation)?;
    Ok(())
}

pub(super) async fn wake_devices_for_new_version(
    tx: &mut Transaction,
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
    .execute(&mut *tx)
    .await
    .db(operation)?;
    Ok(())
}

impl Depot {
    pub async fn wake_list_after(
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

    pub async fn wake_latest_id(&self) -> Result<i64, Error> {
        const OP: &str = "get latest wake row id";
        let latest: Option<i64> =
            mttx_sql::query_scalar::<Option<i64>>("SELECT MAX(id) FROM wake_rows")
                .fetch_one(&self.pool)
                .await
                .db(OP)?;
        Ok(latest.unwrap_or(0))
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
        const OP: &str = "Android cleanup";
        let manifest_cutoff_text = manifest_cutoff.to_sql_text();
        let window_cutoff = unenroll_window_cutoff.to_sql_text();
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
        .execute(&mut tx)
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
        .fetch_all(&mut tx)
        .await
        .db(OP)?;
        for (tenant_text, device_text) in due {
            let tenant = TenantId::parse(&tenant_text).db(OP)?;
            let device_id = DeviceId::new(device_text);
            let Some(mut device) = load_device(&mut tx, &tenant, &device_id, OP).await? else {
                continue;
            };
            let expected_version = device.version;
            if step_android_device_state(
                &mut device,
                crate::machines::device::Event::UnenrollUnconfirmed,
                now,
                OP,
            )? {
                write_device_mutable(&mut tx, &device, expected_version, OP).await?;
            }
        }

        tx.commit().await.db(OP)?;
        Ok(CleanupCounts { manifests })
    }
}

pub(super) async fn backend_policy_mapping_put(
    pool: &Pool,
    tenant: &TenantId,
    source_key: &str,
    policy_id: &PolicyId,
    revision: &str,
) -> Result<(), Error> {
    const OP: &str = "put Android policy mapping";
    let sql = format!(
        "INSERT INTO android_policies (tenant_id, source_key, policy_id, revision)
         VALUES (?, ?, ?, ?){}",
        pool.dialect()
            .upsert("tenant_id, source_key", &["policy_id", "revision"])
    );
    mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(source_key)
        .bind(policy_id.as_str())
        .bind(revision)
        .execute(pool)
        .await
        .db(OP)?;
    Ok(())
}

pub(super) async fn backend_declaration_put(
    pool: &Pool,
    clock: &dyn Clock,
    tenant: &TenantId,
    declaration: &Declaration,
) -> Result<(), Error> {
    const OP: &str = "put Android declaration";
    let content = serde_json::to_string(declaration).db(OP)?;
    let sql = format!(
        "INSERT INTO android_declarations
            (tenant_id, declaration_id, token, content, created_at)
         VALUES (?, ?, ?, ?, ?){}",
        pool.dialect()
            .insert_ignore("tenant_id, declaration_id, token", "declaration_id")
    );
    mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(declaration.id().as_str())
        .bind(declaration.token().as_hex())
        .bind(content.as_str())
        .bind(clock.now().to_sql_text())
        .execute(pool)
        .await
        .db(OP)?;
    Ok(())
}

pub(super) async fn backend_manifest_put(
    pool: &Pool,
    clock: &dyn Clock,
    tenant: &TenantId,
    manifest: &Manifest,
) -> Result<(), Error> {
    const OP: &str = "put Android manifest";
    let content = serde_json::to_string(manifest).db(OP)?;
    let sql = format!(
        "INSERT INTO android_manifests (tenant_id, token, manifest, created_at)
         VALUES (?, ?, ?, ?){}",
        pool.dialect().insert_ignore("tenant_id, token", "token")
    );
    mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(manifest.token.as_hex())
        .bind(content.as_str())
        .bind(clock.now().to_sql_text())
        .execute(pool)
        .await
        .db(OP)?;
    Ok(())
}

pub(super) async fn backend_deployment_manifest_set(
    pool: &Pool,
    tenant: &TenantId,
    version: DeploymentVersion,
    manifest_token: &Sha256,
) -> Result<(), Error> {
    const OP: &str = "set deployment Android manifest";
    let sql = format!(
        "INSERT INTO deployment_android (tenant_id, version, manifest_token)
         VALUES (?, ?, ?){}",
        pool.dialect()
            .upsert("tenant_id, version", &["manifest_token"])
    );
    mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .bind(manifest_token.as_hex())
        .execute(pool)
        .await
        .db(OP)?;
    Ok(())
}
