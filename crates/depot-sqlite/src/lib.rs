//! SQLite implementation of the Mattrax metadata depot.

use android_dm_policy::{DeviceFacts, ManagementMode};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use android_dm_declarations::{Declaration, DeclarationRef, Manifest, PolicyId};
use android_dm_protocol::{Command, CommandId, CommandOutcome, DeviceId, WakeReason};
use async_trait::async_trait;
use mttx_depot::SessionClaimsUpdate;
use mttx_depot::android::{
    CleanupCounts, DeviceEnrollOutcome, DeviceFilter, DeviceListFilter, DeviceListPage, DevicePage,
    DeviceRecord, DeviceState, DeviceSyncOutcome, DeviceSyncUpdate, EnrolledUser,
    NewDeviceEnrollment, PkiStateRecord, StoredDevice, WakeRow,
};
use mttx_depot::apple::{
    AppleApnsImport, AppleApnsRequestRecord, AppleAuthenticateInput, AppleAuthenticateOutcome,
    AppleCaRecord, AppleCertificateBinding, AppleCommandRecord, AppleDeviceFilter, AppleDevicePage,
    AppleDeviceRecord, AppleDeviceState, AppleDeviceStateUpdate, AppleIssuedCertificateRecord,
    AppleTokenUpdateInput, AppleUserChannelRecord, NewAppleApnsRequest, NewAppleCa,
    NewAppleCommand, NewAppleIssuedCertificate, NewAppleUserChannel,
};
use mttx_depot::lifecycle::{CommandState, apply_sync_metadata};
use mttx_depot::{
    ActivationPlan, DeploymentApprove, DeploymentCreate, DeploymentPage, Depot,
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionListFilter, DeviceActionPage,
    DeviceActionRecord, DeviceDeleteOutcome, DevicePlatform, Error, NewDeployment, NewDeviceAction,
    NewSession, NewTenant, Page, SessionRecord, TenantCreate, TenantDelete, TenantRestore,
};
use mttx_domain::Clock;
use mttx_domain::{
    Activation, Actor, Deployment, DeploymentDetail, DeploymentState, DeploymentVersion, Email,
    Envelope, FileInfo, SecretDetail, SecretInfo, SecretName, SecretRef, SecretVersionDetail,
    SecretVersionInfo, SessionId, Sha256, Tenant, TenantId, Timestamp,
};
use mttx_sql::sqlite::{SqliteOptions, SqlitePool, SqliteTransaction};

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (
        2,
        include_str!("../migrations/0002_secret_version_creator.sql"),
    ),
    (
        3,
        include_str!("../migrations/0003_tenant_management_host.sql"),
    ),
];

use mttx_depot::sql::*;

/// A depot backed by a SQLite database file.
#[derive(Clone)]
pub struct SqliteDepot {
    pool: SqlitePool,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for SqliteDepot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteDepot")
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl SqliteDepot {
    /// Opens the SQLite database named by a URL, applying migrations.
    ///
    /// Both sqlite://path/to/file.db and sqlite::memory: work. Missing
    /// database files are created. `clock` stamps the rows the depot writes.
    pub async fn connect(url: &str, clock: Arc<dyn Clock>) -> Result<Self, Error> {
        Self::connect_with(url, clock, false, None).await
    }

    /// Like [`connect`](Self::connect), but every connection runs on the calling
    /// task instead of its own thread. The deterministic simulation uses this.
    pub async fn connect_same_thread(url: &str, clock: Arc<dyn Clock>) -> Result<Self, Error> {
        Self::connect_with(url, clock, true, None).await
    }

    /// The connection pool, for tests that read rows the depot traits don't
    /// expose.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Like [`connect_same_thread`](Self::connect_same_thread), reporting every
    /// commit to `gate`, which may refuse later statements. The simulation
    /// uses it to crash a request right after a commit.
    pub async fn connect_same_thread_gated(
        url: &str,
        clock: Arc<dyn Clock>,
        gate: Arc<dyn mttx_sql::sqlite::CommitGate>,
    ) -> Result<Self, Error> {
        Self::connect_with(url, clock, true, Some(gate)).await
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "file-mode setup creates the database directory before the pool opens it"
    )]
    async fn connect_with(
        url: &str,
        clock: Arc<dyn Clock>,
        same_thread: bool,
        gate: Option<Arc<dyn mttx_sql::sqlite::CommitGate>>,
    ) -> Result<Self, Error> {
        let mut options = SqliteOptions::from_url(url).db("parse SQLite depot URL")?;
        if let Some(gate) = gate {
            options = options.commit_gate(gate);
        }
        let is_memory = options.is_memory();
        let options = options
            .same_thread(same_thread)
            .create_if_missing(true)
            .busy_timeout(Duration::from_secs(5))
            .statement_cache_capacity(256)
            .pragma(
                "journal_mode",
                if is_memory {
                    "MEMORY"
                } else {
                    // WAL with NORMAL synchronous keeps transactions safe against process
                    // crashes while avoiding an fsync on every commit.
                    "WAL"
                },
            )
            .pragma("foreign_keys", "ON")
            .pragma("synchronous", if is_memory { "OFF" } else { "NORMAL" })
            .pragma("analysis_limit", "400")
            .pragma("temp_store", "MEMORY")
            .pragma("journal_size_limit", "8388608")
            .optimize_on_close(true)
            .max_connections(if is_memory { 1 } else { 5 });

        if let Some(parent) = options.filename().and_then(std::path::Path::parent)
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).db("create SQLite depot directory")?;
        }

        let pool = SqlitePool::connect(options)
            .await
            .db("connect to SQLite depot")?;

        let depot = Self { pool, clock };
        depot.migrate().await?;
        Ok(depot)
    }

    async fn migrate(&self) -> Result<(), Error> {
        const OP: &str = "migrate SQLite depot";
        mttx_sql::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TEXT NOT NULL
            )",
        )
        .execute(&self.pool)
        .await
        .db(OP)?;

        let applied: Vec<i64> = mttx_sql::query_scalar("SELECT version FROM schema_migrations")
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        let applied: BTreeSet<i64> = applied.into_iter().collect();

        for (version, sql) in MIGRATIONS {
            if applied.contains(version) {
                continue;
            }
            let mut tx = self.pool.begin().await.db(OP)?;
            mttx_sql::raw_sql(sql).execute(&mut *tx).await.db(OP)?;
            mttx_sql::query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")
                .bind(*version)
                .bind(encode_ts(self.clock.now()))
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
        }
        mttx_sql::query("PRAGMA optimize")
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(())
    }
}

async fn begin_tx(pool: &SqlitePool, operation: &'static str) -> Result<SqliteTransaction, Error> {
    pool.begin().await.db(operation)
}

fn row_lock_clause() -> &'static str {
    ""
}

async fn backend_tenant_claim_purge(
    pool: &SqlitePool,
    now: Timestamp,
    limit: u32,
) -> Result<Vec<TenantId>, Error> {
    const OP: &str = "claim tenant purge";
    let due_before = encode_ts(now.add_days(-30));
    let stale_before = encode_ts(now.add_seconds(-3600));
    let now_text = encode_ts(now);
    let mut tx = pool.begin().await.db(OP)?;
    let rows: Vec<(String,)> = mttx_sql::query_as(
        "UPDATE tenants SET purge_started_at = ?
         WHERE id IN (
             SELECT id FROM tenants
             WHERE deleted_at IS NOT NULL
               AND deleted_at <= ?
               AND (purge_started_at IS NULL OR purge_started_at < ?)
             ORDER BY deleted_at, id
             LIMIT ?
         )
           AND deleted_at IS NOT NULL
           AND deleted_at <= ?
           AND (purge_started_at IS NULL OR purge_started_at < ?)
         RETURNING id",
    )
    .bind(&now_text)
    .bind(&due_before)
    .bind(&stale_before)
    .bind(i64::from(limit))
    .bind(&due_before)
    .bind(&stale_before)
    .fetch_all(&mut *tx)
    .await
    .db(OP)?;
    tx.commit().await.db(OP)?;
    rows.into_iter()
        .map(|(id,)| TenantId::parse(&id).db(OP))
        .collect()
}

async fn backend_lease_acquire(
    pool: &SqlitePool,
    name: &str,
    holder: &str,
    now: Timestamp,
    expires_at: Timestamp,
) -> Result<bool, Error> {
    const OP: &str = "acquire depot lease";
    let now_text = encode_ts(now);
    let expires_text = encode_ts(expires_at);
    let mut tx = pool.begin().await.db(OP)?;
    let row: Option<(String, String)> =
        mttx_sql::query_as("SELECT holder, expires_at FROM depot_leases WHERE name = ?")
            .bind(name)
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
    let acquired = match row {
        None => {
            mttx_sql::query("INSERT INTO depot_leases (name, holder, expires_at) VALUES (?, ?, ?)")
                .bind(name)
                .bind(holder)
                .bind(&expires_text)
                .execute(&mut *tx)
                .await
                .db(OP)?;
            true
        }
        Some((existing_holder, existing_expires)) => {
            if existing_holder == holder || existing_expires <= now_text {
                mttx_sql::query(
                    "UPDATE depot_leases SET holder = ?, expires_at = ? WHERE name = ?",
                )
                .bind(holder)
                .bind(&expires_text)
                .bind(name)
                .execute(&mut *tx)
                .await
                .db(OP)?;
                true
            } else {
                false
            }
        }
    };
    if acquired {
        tx.commit().await.db(OP)?;
    } else {
        tx.rollback().await.db(OP)?;
    }
    Ok(acquired)
}

async fn backend_secret_create(
    pool: &SqlitePool,
    clock: &dyn Clock,
    tenant: &TenantId,
    name: &SecretName,
    envelope: &Envelope,
    created_by: &Actor,
) -> Result<SecretVersionInfo, Error> {
    const OP: &str = "create secret";
    let now = clock.now();
    let envelope_bytes = serde_json::to_vec(envelope).db(OP)?;
    let created_by_json = serde_json::to_string(created_by).db(OP)?;
    let mut tx = pool.begin().await.db(OP)?;
    // Allocate from the high-water mark, not MAX(version): deleting a
    // secret can remove its version rows, and a version number must never
    // name two different values.
    let version: i64 = mttx_sql::query_scalar(
        "INSERT INTO secret_names (tenant_id, name, last_version) VALUES (?, ?, 1)
         ON CONFLICT (tenant_id, name)
         DO UPDATE SET last_version = secret_names.last_version + 1
         RETURNING last_version",
    )
    .bind(tenant.as_str())
    .bind(name.as_str())
    .fetch_one(&mut *tx)
    .await
    .db(OP)?;
    let version_u32 = u32::try_from(version)
        .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
    mttx_sql::query(
        "INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, created_by, deleted_at)
         VALUES (?, ?, ?, ?, ?, ?, NULL)",
    )
    .bind(tenant.as_str())
    .bind(name.as_str())
    .bind(version)
    .bind(envelope_bytes)
    .bind(encode_ts(now))
    .bind(&created_by_json)
    .execute(&mut *tx)
    .await
    .db(OP)?;
    tx.commit().await.db(OP)?;
    Ok(SecretVersionInfo {
        name: name.clone(),
        version: version_u32,
        created_at: now,
        created_by: created_by.clone(),
    })
}

async fn backend_apple_command_next(
    pool: &SqlitePool,
    tenant: &TenantId,
    device_id: &str,
    now: Timestamp,
    skip_not_now: bool,
) -> Result<Option<AppleCommandRecord>, Error> {
    const OP: &str = "take next Apple command";
    let mut tx = pool.begin().await.db(OP)?;
    let sql = format!(
        "SELECT {APPLE_COMMAND_COLUMNS} FROM apple_commands
         WHERE tenant_id = ? AND device_id = ? AND user_id IS NULL AND state IN ('queued', 'delivered')
         ORDER BY created_at ASC, id ASC"
    );
    let rows = mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(device_id)
        .fetch_all(&mut *tx)
        .await
        .db(OP)?;
    let mut selected = None;
    for row in &rows {
        let command = apple_command_from_row(row, OP)?;
        let state = apple_command_machine_state(&command)?;
        if skip_not_now
            && matches!(
                state,
                mttx_depot::machines::apple_command::State::Queued { not_now: true }
            )
        {
            continue;
        }
        selected = Some((command, state));
        break;
    }
    let Some((command, state)) = selected else {
        tx.rollback().await.db(OP)?;
        return Ok(None);
    };
    let cx = mttx_depot::machines::machine_cx(now);
    let transition = match mttx_depot::machines::machine_run::<
        mttx_depot::machines::apple_command::AppleCommand,
    >(
        Some(&state),
        mttx_depot::machines::apple_command::Event::Deliver { at: now },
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
        .ok_or_else(|| data_error(OP, "Apple command delivery produced no state".to_owned()))?
        .clone();
    write_apple_command_state(&mut *tx, &command, &next, OP).await?;
    let action_id = command
        .device_action_id
        .as_deref()
        .unwrap_or(command.id.as_str());
    if let Some(action) =
        load_device_action(&mut *tx, tenant, &command.device_id, action_id, OP).await?
        && !action.state.is_terminal()
    {
        let event = mttx_depot::machines::device_action::Event::Delivered { at: now };
        if let Some(action_transition) = step_device_action(&action, event, now)? {
            let action_next = action_transition
                .to()
                .ok_or_else(|| {
                    data_error(OP, "device action delivery produced no state".to_owned())
                })?
                .clone();
            write_device_action_state(&mut *tx, &action, &action_next, OP).await?;
        }
    }
    let record = load_apple_command(&mut *tx, tenant, &command.id, OP).await?;
    tx.commit().await.db(OP)?;
    Ok(record)
}

async fn backend_file_record(
    pool: &SqlitePool,
    clock: &dyn Clock,
    tenant: &TenantId,
    file: &FileInfo,
) -> Result<(), Error> {
    const OP: &str = "record file";
    let size = i64::try_from(file.size)
        .map_err(|_| data_error(OP, format!("file size {} is too large", file.size)))?;
    mttx_sql::query(
        "INSERT INTO files (tenant_id, sha256, size, created_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT (tenant_id, sha256) DO NOTHING",
    )
    .bind(tenant.as_str())
    .bind(file.sha256.as_hex())
    .bind(size)
    .bind(encode_ts(clock.now()))
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_policy_mapping_put(
    pool: &SqlitePool,
    tenant: &TenantId,
    source_key: &str,
    policy_id: &PolicyId,
    revision: &str,
) -> Result<(), Error> {
    const OP: &str = "put Android policy mapping";
    mttx_sql::query(
        "INSERT INTO android_policies (tenant_id, source_key, policy_id, revision)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(tenant_id, source_key) DO UPDATE SET
             policy_id = excluded.policy_id,
             revision = excluded.revision",
    )
    .bind(tenant.as_str())
    .bind(source_key)
    .bind(policy_id.as_str())
    .bind(revision)
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_declaration_put(
    pool: &SqlitePool,
    clock: &dyn Clock,
    tenant: &TenantId,
    declaration: &Declaration,
) -> Result<(), Error> {
    const OP: &str = "put Android declaration";
    let content = serde_json::to_string(declaration).db(OP)?;
    mttx_sql::query(
        "INSERT INTO android_declarations
            (tenant_id, declaration_id, token, content, created_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(tenant_id, declaration_id, token) DO NOTHING",
    )
    .bind(tenant.as_str())
    .bind(declaration.id().as_str())
    .bind(declaration.token().as_hex())
    .bind(&content)
    .bind(encode_ts(clock.now()))
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_manifest_put(
    pool: &SqlitePool,
    clock: &dyn Clock,
    tenant: &TenantId,
    manifest: &Manifest,
) -> Result<(), Error> {
    const OP: &str = "put Android manifest";
    let content = serde_json::to_string(manifest).db(OP)?;
    mttx_sql::query(
        "INSERT INTO android_manifests (tenant_id, token, manifest, created_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(tenant_id, token) DO NOTHING",
    )
    .bind(tenant.as_str())
    .bind(manifest.token.as_hex())
    .bind(&content)
    .bind(encode_ts(clock.now()))
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_deployment_manifest_set(
    pool: &SqlitePool,
    tenant: &TenantId,
    version: DeploymentVersion,
    manifest_token: &Sha256,
) -> Result<(), Error> {
    const OP: &str = "set deployment Android manifest";
    mttx_sql::query(
        "INSERT INTO deployment_android (tenant_id, version, manifest_token)
         VALUES (?, ?, ?)
         ON CONFLICT(tenant_id, version) DO UPDATE SET
             manifest_token = excluded.manifest_token",
    )
    .bind(tenant.as_str())
    .bind(i64::from(version.get()))
    .bind(manifest_token.as_hex())
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_pki_state_insert_if_absent(
    pool: &SqlitePool,
    key: &str,
    value: &str,
    now: Timestamp,
) -> Result<(), Error> {
    const OP: &str = "insert PKI state";
    mttx_sql::query(
        "INSERT OR IGNORE INTO pki_state (\"key\", value, updated_at) VALUES (?, ?, ?)",
    )
    .bind(key)
    .bind(value)
    .bind(encode_ts(now))
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_pki_state_put(
    pool: &SqlitePool,
    key: &str,
    value: &str,
    now: Timestamp,
) -> Result<(), Error> {
    const OP: &str = "put PKI state";
    mttx_sql::query(
        "INSERT INTO pki_state (\"key\", value, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(\"key\") DO UPDATE SET
             value = excluded.value,
             updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(encode_ts(now))
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_apple_user_channel_upsert(
    pool: &SqlitePool,
    channel: NewAppleUserChannel,
) -> Result<AppleUserChannelRecord, Error> {
    const OP: &str = "upsert Apple user channel";
    let mut tx = pool.begin().await.db(OP)?;
    mttx_sql::query(
        "INSERT INTO apple_user_channels
            (tenant_id, device_id, user_id, user_short_name,
             user_long_name, topic, push_token, push_magic, configured, updated_at,
             created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(tenant_id, device_id, user_id) DO UPDATE SET
            user_short_name = excluded.user_short_name,
            user_long_name = excluded.user_long_name,
            topic = excluded.topic,
            push_token = excluded.push_token,
            push_magic = excluded.push_magic,
            configured = excluded.configured,
            updated_at = excluded.updated_at",
    )
    .bind(channel.tenant_id.as_str())
    .bind(&channel.device_id)
    .bind(&channel.user_id)
    .bind(channel.user_short_name.as_deref())
    .bind(channel.user_long_name.as_deref())
    .bind(channel.topic.as_deref())
    .bind(channel.push_token.as_deref())
    .bind(channel.push_magic.as_deref())
    .bind(bool_int(channel.configured))
    .bind(encode_ts(channel.now))
    .bind(encode_ts(channel.now))
    .execute(&mut *tx)
    .await
    .db(OP)?;
    let record = load_apple_user_channel(
        &mut *tx,
        &channel.tenant_id,
        &channel.device_id,
        &channel.user_id,
        OP,
    )
    .await?
    .ok_or_else(|| data_error(OP, "user channel disappeared".to_owned()))?;
    tx.commit().await.db(OP)?;
    Ok(record)
}

mttx_depot::depot_sql_impl!(
    SqliteDepot,
    SqlitePool,
    SqliteTransaction,
    "sqlite",
    "check SQLite depot"
);

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "test code uses the temp directory and removes its database files"
    )]

    use mttx_domain::{Identifier, SystemClock, SystemEntropy};

    use super::*;

    fn system_clock() -> Arc<dyn Clock> {
        Arc::new(SystemClock)
    }

    fn new_id<T: Identifier>() -> T {
        T::generate(&SystemClock, &SystemEntropy)
    }

    #[tokio::test]
    async fn conformance() {
        let depot = SqliteDepot::connect("sqlite::memory:", system_clock())
            .await
            .expect("connect sqlite depot");
        mttx_depot::conformance::run(&depot).await;
        purge_leaves_no_tenant_rows(&depot).await;
    }

    #[tokio::test]
    async fn conformance_same_thread() {
        let depot = SqliteDepot::connect_same_thread("sqlite::memory:", system_clock())
            .await
            .expect("connect same-thread sqlite depot");
        mttx_depot::conformance::run(&depot).await;
        purge_leaves_no_tenant_rows(&depot).await;
    }

    /// Purging every tenant the suite created must leave no row behind in any
    /// table keyed by tenant, including tables added after the purge list.
    async fn purge_leaves_no_tenant_rows(depot: &SqliteDepot) {
        let tenants: Vec<String> = mttx_sql::query_scalar("SELECT id FROM tenants")
            .fetch_all(&depot.pool)
            .await
            .expect("list tenants");
        assert!(!tenants.is_empty());
        for id in tenants {
            let id = TenantId::parse(&id).expect("tenant id");
            if depot
                .tenant_get_any(&id)
                .await
                .expect("read tenant")
                .is_some_and(|tenant| tenant.deleted_at.is_none())
            {
                depot.tenant_delete(&id).await.expect("delete tenant");
            }
            assert!(
                depot
                    .tenant_purge_finish(&id, system_clock().now().add_days(31))
                    .await
                    .expect("purge tenant")
            );
        }
        let tables: Vec<String> = mttx_sql::query_scalar(
            "SELECT m.name FROM sqlite_master m
             JOIN pragma_table_info(m.name) c
             WHERE m.type = 'table' AND c.name = 'tenant_id'",
        )
        .fetch_all(&depot.pool)
        .await
        .expect("list tenant tables");
        assert!(tables.len() >= 20, "found only {tables:?}");
        for table in tables {
            let rows: i64 = mttx_sql::query_scalar(format!("SELECT COUNT(*) FROM \"{table}\""))
                .fetch_one(&depot.pool)
                .await
                .expect("count rows");
            assert_eq!(rows, 0, "purge left rows in {table}");
        }
    }

    struct FixedClock(Timestamp);

    impl Clock for FixedClock {
        fn now(&self) -> Timestamp {
            self.0
        }
    }

    fn genesis_for_test() -> NewDeployment {
        NewDeployment {
            config: Sha256::from_bytes(b"clock-genesis"),
            message: None,
            secrets: Vec::new(),
            files: Vec::new(),
            warnings: Vec::new(),
        }
    }

    #[tokio::test]
    async fn time_dependent_operations_use_the_injected_clock() {
        let now = Timestamp::parse("2030-05-06T07:08:09Z").expect("parse timestamp");
        let depot = SqliteDepot::connect("sqlite::memory:", Arc::new(FixedClock(now)))
            .await
            .expect("connect sqlite depot");
        let owner = Email::parse("clock@example.test").expect("parse email");
        let tenant: TenantId = new_id();
        depot
            .tenant_create(
                NewTenant {
                    id: tenant.clone(),
                    name: "Clock".to_owned(),
                    enrollment_token: "clock-token".to_owned(),
                    created_at: now,
                },
                genesis_for_test(),
                &Actor {
                    provider: "oidc:https://idp.example.test#clock".to_owned(),
                    subject: owner.as_str().to_owned(),
                    email: Some(owner.clone()),
                },
                &[],
            )
            .await
            .expect("create tenant");
        let deleted = depot.tenant_delete(&tenant).await.expect("delete tenant");
        match deleted {
            TenantDelete::Deleted(tenant) => {
                assert_eq!(tenant.deleted_at, Some(now));
                assert_eq!(tenant.restore_by, Some(now.add_days(30)));
            }
            other => panic!("unexpected tenant delete outcome: {other:?}"),
        }
    }

    /// A file database has a pool of several connections, so the suite's
    /// concurrency cases really overlap instead of queueing on one connection.
    #[tokio::test]
    async fn conformance_on_file_database() {
        let path = temp_database_path();
        let depot = SqliteDepot::connect(&format!("sqlite://{}", path.display()), system_clock())
            .await
            .expect("connect file sqlite depot");
        mttx_depot::conformance::run(&depot).await;
        drop(depot);
        remove_database(&path);
    }

    fn temp_database_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "mttx-depot-sqlite-{}.db",
            new_id::<TenantId>().as_str()
        ))
    }

    fn remove_database(path: &std::path::Path) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[tokio::test]
    async fn file_database_uses_wal_and_migrates_indexes() {
        let path = temp_database_path();
        let url = format!("sqlite://{}", path.display());
        let depot = SqliteDepot::connect(&url, system_clock())
            .await
            .expect("connect file sqlite depot");
        let journal_mode: String = mttx_sql::query_scalar("PRAGMA journal_mode")
            .fetch_one(&depot.pool)
            .await
            .expect("read journal_mode");
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        let synchronous: i64 = mttx_sql::query_scalar("PRAGMA synchronous")
            .fetch_one(&depot.pool)
            .await
            .expect("read synchronous");
        assert_eq!(synchronous, 1);
        let index: Option<String> = mttx_sql::query_scalar(
            "SELECT name FROM sqlite_master
             WHERE type = 'index' AND name = 'devices_state'",
        )
        .fetch_optional(&depot.pool)
        .await
        .expect("read schema");
        assert!(index.is_some());
        drop(depot);
        remove_database(&path);
    }

    /// A database from before migration 2 reads its old versions without a
    /// creator, and versions written after the upgrade record theirs.
    #[tokio::test]
    async fn versions_from_before_creator_was_recorded_read_without_creator() {
        let path = temp_database_path();
        let url = format!("sqlite://{}", path.display());
        let clock = system_clock();
        let depot = SqliteDepot::connect(&url, clock.clone())
            .await
            .expect("connect file sqlite depot");
        let tenant: TenantId = new_id();
        let owner = Email::parse("upgrade-owner@example.test").expect("parse email");
        let owner_actor = Actor {
            provider: "oidc:https://idp.example.test#upgrade".to_owned(),
            subject: owner.as_str().to_owned(),
            email: Some(owner.clone()),
        };
        depot
            .tenant_create(
                NewTenant {
                    id: tenant.clone(),
                    name: "Upgrade".to_owned(),
                    enrollment_token: "upgrade-token".to_owned(),
                    created_at: clock.now(),
                },
                genesis_for_test(),
                &owner_actor,
                &[],
            )
            .await
            .expect("create tenant");

        mttx_sql::query("ALTER TABLE secret_versions DROP COLUMN created_by")
            .execute(&depot.pool)
            .await
            .expect("drop creator column");
        mttx_sql::query("DELETE FROM schema_migrations WHERE version = 2")
            .execute(&depot.pool)
            .await
            .expect("forget migration 2");
        let name = SecretName::parse("legacy").expect("parse secret name");
        let envelope = Envelope {
            v: 1,
            kid: "01234567".to_owned(),
            nonce: "legacy-nonce".to_owned(),
            ciphertext: "legacy".to_owned(),
        };
        mttx_sql::query(
            "INSERT INTO secret_names (tenant_id, name, last_version) VALUES (?, ?, 1)",
        )
        .bind(tenant.as_str())
        .bind(name.as_str())
        .execute(&depot.pool)
        .await
        .expect("insert secret name");
        mttx_sql::query(
            "INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, deleted_at)
             VALUES (?, ?, 1, ?, ?, NULL)",
        )
        .bind(tenant.as_str())
        .bind(name.as_str())
        .bind(serde_json::to_vec(&envelope).expect("encode envelope"))
        .bind(encode_ts(clock.now()))
        .execute(&depot.pool)
        .await
        .expect("insert version without creator");
        drop(depot);

        let depot = SqliteDepot::connect(&url, clock.clone())
            .await
            .expect("reconnect after upgrade");
        let legacy = depot
            .secret_detail(&tenant, &name)
            .await
            .expect("read legacy secret")
            .expect("legacy secret exists");
        assert_eq!(legacy.versions.len(), 1);
        assert_eq!(legacy.versions[0].created_by, None);

        depot
            .secret_create(&tenant, &name, &envelope, &owner_actor)
            .await
            .expect("create version after upgrade");
        let upgraded = depot
            .secret_detail(&tenant, &name)
            .await
            .expect("read upgraded secret")
            .expect("upgraded secret exists");
        assert_eq!(upgraded.versions[0].created_by, None);
        assert_eq!(upgraded.versions[1].created_by, Some(owner_actor));
        drop(depot);
        remove_database(&path);
    }
}
