//! SQLite implementation of the Mattrax metadata depot.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use android_dm_declarations::{Declaration, DeclarationRef, Manifest, PolicyId};
use android_dm_policy::DeviceFacts;
use android_dm_protocol::{
    CertificateId, Command, CommandId, CommandOutcome, DeviceId, EnrollmentSessionId, WakeReason,
};
use async_trait::async_trait;
use mttx_depot::android::{
    CertificateActivate, CertificateKind, CertificateLookup, CertificatePending, CleanupCounts,
    DeviceFilter, DevicePage, DeviceRecord, DeviceState, DeviceSyncOutcome, DeviceSyncUpdate,
    EnrollmentCompleteOutcome, EnrollmentCompletion, EnrollmentSessionRecord,
    EnrollmentTokenRecord, IssuedCertificateRecord, NewEnrollmentSession, NewEnrollmentToken,
    NewIssuedCertificate, PkiStateRecord, WakeRow,
};
use mttx_depot::apple::{
    AppleApnsImport, AppleApnsRequestRecord, AppleAuthenticateInput, AppleCaRecord,
    AppleCommandRecord, AppleDeviceFilter, AppleDevicePage, AppleDeviceRecord, AppleDeviceState,
    AppleDeviceStateUpdate, AppleEnrollmentRecord, AppleIssuedCertificateRecord,
    AppleScepChallengeRecord, AppleTokenUpdateInput, AppleUserChannelRecord, NewAppleApnsRequest,
    NewAppleCa, NewAppleCommand, NewAppleEnrollment, NewAppleIssuedCertificate,
    NewAppleScepChallenge, NewAppleUserChannel,
};
use mttx_depot::lifecycle::{
    EnrollmentCompleteCheck, apply_sync_metadata, check_enrollment_completion,
};
use mttx_depot::{
    Caller, DeploymentApprove, DeploymentCreate, DeploymentPage, DeploymentPromote, Depot,
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionRecord, DeviceDeleteOutcome,
    DevicePlatform, Error, LoginVerify, NewDeployment, NewDeviceAction, NewLogin, NewSession,
    NewTenant, NextSessionTokens, Page, RefreshProof, SessionRecord, SessionRefresh, TenantCreate,
    TenantDelete, TenantRestore,
};
use mttx_domain::Clock;
use mttx_domain::{
    Actor, Deployment, DeploymentDetail, DeploymentStatus, DeploymentVersion, Email, Envelope,
    FileInfo, LoginId, NewOAuthClient, NewOAuthRequest, NewPasskey, OAuthClientRecord,
    OAuthClientSource, OAuthRequestRecord, OAuthRequestStatus, PasskeyRecord, SecretInfo,
    SecretName, SecretRef, SecretVersionInfo, SessionId, SessionKind, SessionPrincipal, Sha256,
    Tenant, TenantId, Timestamp, TokenId, TokenInfo,
};
use sqlx::Row;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteRow,
    SqliteSynchronous,
};

const MIGRATIONS: &[(i64, &str)] = &[(1, include_str!("../migrations/0001_init.sql"))];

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
    /// database files are created.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        Self::connect_with_clock(url, Arc::new(mttx_domain::SystemClock)).await
    }

    /// Connect using the supplied clock for all time-dependent operations.
    pub async fn connect_with_clock(url: &str, clock: Arc<dyn Clock>) -> Result<Self, Error> {
        let is_memory =
            url == "sqlite::memory:" || url.contains(":memory:") || url.contains("mode=memory");
        let mut options = SqliteConnectOptions::from_str(url)
            .db("parse SQLite depot URL")?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            .statement_cache_capacity(256)
            .analysis_limit(400)
            .pragma("temp_store", "MEMORY")
            .pragma("journal_size_limit", "8388608")
            .optimize_on_close(true, Some(400));
        options = if is_memory {
            options
                .journal_mode(SqliteJournalMode::Memory)
                .synchronous(SqliteSynchronous::Off)
        } else {
            // WAL with NORMAL synchronous keeps transactions safe against process
            // crashes while avoiding an fsync on every commit.
            options
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal)
        };

        if let Some(parent) = options.get_filename().parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).db("create SQLite depot directory")?;
        }

        let max_connections = if is_memory { 1 } else { 5 };
        let pool = SqlitePoolOptions::new()
            .max_connections(max_connections)
            .test_before_acquire(false)
            .max_lifetime(None::<Duration>)
            .idle_timeout(Some(Duration::from_secs(300)))
            .connect_with(options)
            .await
            .db("connect to SQLite depot")?;

        let depot = Self { pool, clock };
        depot.migrate().await?;
        Ok(depot)
    }

    async fn migrate(&self) -> Result<(), Error> {
        const OP: &str = "migrate SQLite depot";
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TEXT NOT NULL
            )",
        )
        .execute(&self.pool)
        .await
        .db(OP)?;

        let applied: Vec<i64> = sqlx::query_scalar("SELECT version FROM schema_migrations")
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        let applied: HashSet<i64> = applied.into_iter().collect();

        for (version, sql) in MIGRATIONS {
            if applied.contains(version) {
                continue;
            }
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.db(OP)?;
            sqlx::raw_sql(*sql).execute(&mut *tx).await.db(OP)?;
            sqlx::query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")
                .bind(*version)
                .bind(encode_ts(self.clock.now()))
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
        }
        sqlx::query("PRAGMA optimize")
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(())
    }
}

async fn begin_tx<'a>(
    pool: &'a SqlitePool,
    operation: &'static str,
) -> Result<sqlx::Transaction<'a, sqlx::Sqlite>, Error> {
    pool.begin_with("BEGIN IMMEDIATE").await.db(operation)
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
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.db(OP)?;
    let rows: Vec<(String,)> = sqlx::query_as(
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
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.db(OP)?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT holder, expires_at FROM depot_leases WHERE name = ?")
            .bind(name)
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
    let acquired = match row {
        None => {
            sqlx::query("INSERT INTO depot_leases (name, holder, expires_at) VALUES (?, ?, ?)")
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
                sqlx::query("UPDATE depot_leases SET holder = ?, expires_at = ? WHERE name = ?")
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
) -> Result<SecretVersionInfo, Error> {
    const OP: &str = "create secret";
    let now = clock.now();
    let envelope_bytes = serde_json::to_vec(envelope).db(OP)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.db(OP)?;
    // Allocate from the high-water mark, not MAX(version): deleting a
    // secret can remove its version rows, and a version number must never
    // name two different values.
    let version: i64 = sqlx::query_scalar(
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
    sqlx::query(
        "INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, deleted_at)
         VALUES (?, ?, ?, ?, ?, NULL)",
    )
    .bind(tenant.as_str())
    .bind(name.as_str())
    .bind(version)
    .bind(envelope_bytes)
    .bind(encode_ts(now))
    .execute(&mut *tx)
    .await
    .db(OP)?;
    tx.commit().await.db(OP)?;
    Ok(SecretVersionInfo {
        name: name.clone(),
        version: version_u32,
        created_at: now,
    })
}

async fn backend_apple_command_next(
    pool: &SqlitePool,
    tenant: &TenantId,
    device_id: &str,
    now: Timestamp,
) -> Result<Option<AppleCommandRecord>, Error> {
    const OP: &str = "take next Apple command";
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.db(OP)?;
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM apple_commands
         WHERE tenant_id = ? AND device_id = ? AND user_id IS NULL AND state = 'queued'
         ORDER BY created_at ASC, id ASC LIMIT 1",
    )
    .bind(tenant.as_str())
    .bind(device_id)
    .fetch_optional(&mut *tx)
    .await
    .db(OP)?;
    let Some((command_id,)) = row else {
        tx.rollback().await.db(OP)?;
        return Ok(None);
    };
    let now_text = encode_ts(now);
    let result = sqlx::query(
        "UPDATE apple_commands SET state = 'delivered', delivered_at = ?
         WHERE tenant_id = ? AND id = ? AND state = 'queued'",
    )
    .bind(&now_text)
    .bind(tenant.as_str())
    .bind(&command_id)
    .execute(&mut *tx)
    .await
    .db(OP)?;
    if result.rows_affected() == 0 {
        tx.rollback().await.db(OP)?;
        return Ok(None);
    }
    sqlx::query(
        "UPDATE device_actions SET delivered_at = COALESCE(delivered_at, ?)
         WHERE tenant_id = ? AND id = ? AND platform = 'apple'",
    )
    .bind(&now_text)
    .bind(tenant.as_str())
    .bind(&command_id)
    .execute(&mut *tx)
    .await
    .db(OP)?;
    let record = load_apple_command(&mut *tx, tenant, &command_id, OP).await?;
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
    sqlx::query(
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
    sqlx::query(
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
    sqlx::query(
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
    sqlx::query(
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
    sqlx::query(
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

async fn backend_pki_state_put(
    pool: &SqlitePool,
    key: &str,
    value: &str,
    now: Timestamp,
) -> Result<(), Error> {
    const OP: &str = "put PKI state";
    sqlx::query(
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
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.db(OP)?;
    sqlx::query(
        "INSERT INTO apple_user_channels
            (tenant_id, device_id, user_id, enrollment_id, user_short_name,
             user_long_name, topic, push_token, push_magic, configured, updated_at,
             created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(tenant_id, device_id, user_id) DO UPDATE SET
            enrollment_id = excluded.enrollment_id,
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
    .bind(channel.enrollment_id.as_deref())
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
    SqliteRow,
    sqlx::Sqlite,
    String,
    "sqlite",
    "check SQLite depot"
);

mttx_depot::oauth_depot_sql!(SqlitePool, SqliteRow);

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn conformance() {
        let depot = SqliteDepot::connect("sqlite::memory:")
            .await
            .expect("connect sqlite depot");
        mttx_depot::conformance::run(&depot).await;
        purge_leaves_no_tenant_rows(&depot).await;
    }

    /// Purging every tenant the suite created must leave no row behind in any
    /// table keyed by tenant, including tables added after the purge list.
    async fn purge_leaves_no_tenant_rows(depot: &SqliteDepot) {
        let tenants: Vec<String> = sqlx::query_scalar("SELECT id FROM tenants")
            .fetch_all(&depot.pool)
            .await
            .expect("list tenants");
        assert!(!tenants.is_empty());
        for id in tenants {
            let id = TenantId::parse(&id).expect("tenant id");
            assert!(depot.tenant_purge_finish(&id).await.expect("purge tenant"));
        }
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT m.name FROM sqlite_master m
             JOIN pragma_table_info(m.name) c
             WHERE m.type = 'table' AND c.name = 'tenant_id'",
        )
        .fetch_all(&depot.pool)
        .await
        .expect("list tenant tables");
        assert!(tables.len() > 20, "found only {tables:?}");
        for table in tables {
            let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM \"{table}\""
            )))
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

    #[tokio::test]
    async fn time_dependent_operations_use_the_injected_clock() {
        let now = Timestamp::parse("2030-05-06T07:08:09Z").expect("parse timestamp");
        let depot = SqliteDepot::connect_with_clock("sqlite::memory:", Arc::new(FixedClock(now)))
            .await
            .expect("connect sqlite depot");
        let owner = Email::parse("clock@example.test").expect("parse email");
        let tenant = TenantId::generate();
        depot
            .tenant_create(
                NewTenant {
                    id: tenant.clone(),
                    name: "Clock".to_owned(),
                    created_at: now,
                },
                &owner,
            )
            .await
            .expect("create tenant");
        let deleted = depot
            .tenant_delete(&tenant, &owner)
            .await
            .expect("delete tenant");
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
        let depot = SqliteDepot::connect(&format!("sqlite://{}", path.display()))
            .await
            .expect("connect file sqlite depot");
        mttx_depot::conformance::run(&depot).await;
        drop(depot);
        remove_database(&path);
    }

    fn temp_database_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "mttx-depot-sqlite-{}.db",
            TenantId::generate().as_str()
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
        let depot = SqliteDepot::connect(&url)
            .await
            .expect("connect file sqlite depot");
        let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&depot.pool)
            .await
            .expect("read journal_mode");
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
            .fetch_one(&depot.pool)
            .await
            .expect("read synchronous");
        assert_eq!(synchronous, 1);
        let index: Option<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master
             WHERE type = 'index' AND name = 'idx_devices_tenant_id'",
        )
        .fetch_optional(&depot.pool)
        .await
        .expect("read schema");
        assert!(index.is_some());
        drop(depot);
        remove_database(&path);
    }
}
