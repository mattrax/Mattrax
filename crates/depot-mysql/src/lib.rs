//! MySQL implementation of the Mattrax metadata depot.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Deref;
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
use sqlx::mysql::{
    MySql, MySqlConnectOptions, MySqlPool, MySqlPoolOptions, MySqlRow, MySqlTypeInfo,
};
use sqlx::{Connection, Row};

const MIGRATIONS: &[(i64, &str)] = &[(1, include_str!("../migrations/0001_init.sql"))];

/// MySQL marks `utf8mb4_bin` columns with the BINARY flag in its column
/// metadata, which makes sqlx's built-in `String` type reject them. This
/// wrapper decodes bytes as UTF-8 while accepting the server's metadata.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Text(String);

impl Text {
    fn as_str(&self) -> &str {
        &self.0
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl sqlx::Type<MySql> for Text {
    fn type_info() -> MySqlTypeInfo {
        <String as sqlx::Type<MySql>>::type_info()
    }

    fn compatible(_ty: &MySqlTypeInfo) -> bool {
        true
    }
}

impl<'r> sqlx::Decode<'r, MySql> for Text {
    fn decode(value: sqlx::mysql::MySqlValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let bytes = <Vec<u8> as sqlx::Decode<'r, MySql>>::decode(value)?;
        Ok(Text(String::from_utf8(bytes)?))
    }
}

use mttx_depot::sql::*;

/// A depot backed by a MySQL database.
#[derive(Clone)]
pub struct MysqlDepot {
    pool: MySqlPool,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for MysqlDepot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MysqlDepot")
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl MysqlDepot {
    /// Connects to the MySQL database named by a URL, applying migrations.
    ///
    /// The URL uses the standard form mysql://user:password@host:port/database.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        Self::connect_with_clock(url, Arc::new(mttx_domain::SystemClock)).await
    }

    /// Connect using the supplied clock for all time-dependent operations.
    pub async fn connect_with_clock(url: &str, clock: Arc<dyn Clock>) -> Result<Self, Error> {
        const OP: &str = "connect to MySQL depot";
        let options = url
            .parse::<MySqlConnectOptions>()
            .db(OP)?
            .statement_cache_capacity(256);
        let pool = MySqlPoolOptions::new()
            .max_connections(10)
            .test_before_acquire(false)
            .before_acquire(|conn, meta| {
                Box::pin(async move {
                    // Only validate idle connections; hot connections avoid an extra
                    // network round-trip on every acquire.
                    if meta.idle_for > Duration::from_secs(30) {
                        conn.ping().await?;
                    }
                    Ok(true)
                })
            })
            .connect_with(options)
            .await
            .db(OP)?;
        let depot = Self { pool, clock };
        depot.migrate().await?;
        Ok(depot)
    }

    async fn migrate(&self) -> Result<(), Error> {
        const OP: &str = "migrate MySQL depot";
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version BIGINT PRIMARY KEY,
                applied_at VARCHAR(40) NOT NULL
            ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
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
            let mut tx = self.pool.begin().await.db(OP)?;
            sqlx::raw_sql(*sql).execute(&mut *tx).await.db(OP)?;
            sqlx::query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")
                .bind(*version)
                .bind(encode_ts(self.clock.now()))
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
        }
        Ok(())
    }
}

async fn begin_tx<'a>(
    pool: &'a MySqlPool,
    operation: &'static str,
) -> Result<sqlx::Transaction<'a, MySql>, Error> {
    pool.begin().await.db(operation)
}

fn row_lock_clause() -> &'static str {
    " FOR UPDATE"
}

async fn backend_tenant_claim_purge(
    pool: &MySqlPool,
    now: Timestamp,
    limit: u32,
) -> Result<Vec<TenantId>, Error> {
    const OP: &str = "claim tenant purge";
    let due_before = encode_ts(now.add_days(-30));
    let stale_before = encode_ts(now.add_seconds(-3600));
    let now_text = encode_ts(now);
    let mut tx = pool.begin().await.db(OP)?;
    let rows: Vec<(Text,)> = sqlx::query_as(
        "SELECT id FROM tenants
         WHERE deleted_at IS NOT NULL
           AND deleted_at <= ?
           AND (purge_started_at IS NULL OR purge_started_at < ?)
         ORDER BY deleted_at, id
         LIMIT ?
         FOR UPDATE",
    )
    .bind(&due_before)
    .bind(&stale_before)
    .bind(i64::from(limit))
    .fetch_all(&mut *tx)
    .await
    .db(OP)?;
    if !rows.is_empty() {
        let sql = format!(
            "UPDATE tenants SET purge_started_at = ? WHERE id IN ({})",
            placeholders(rows.len())
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.as_str())).bind(&now_text);
        for (id,) in &rows {
            query = query.bind(id.as_str());
        }
        query.execute(&mut *tx).await.db(OP)?;
    }
    tx.commit().await.db(OP)?;
    rows.into_iter()
        .map(|(id,)| TenantId::parse(id.as_str()).db(OP))
        .collect()
}

async fn backend_lease_acquire(
    pool: &MySqlPool,
    name: &str,
    holder: &str,
    now: Timestamp,
    expires_at: Timestamp,
) -> Result<bool, Error> {
    const OP: &str = "acquire depot lease";
    let now_text = encode_ts(now);
    let expires_text = encode_ts(expires_at);
    let mut tx = pool.begin().await.db(OP)?;
    let inserted =
        sqlx::query("INSERT IGNORE INTO depot_leases (name, holder, expires_at) VALUES (?, ?, ?)")
            .bind(name)
            .bind(holder)
            .bind(&expires_text)
            .execute(&mut *tx)
            .await
            .db(OP)?
            .rows_affected();
    let acquired = if inserted > 0 {
        true
    } else {
        let updated = sqlx::query(
            "UPDATE depot_leases SET holder = ?, expires_at = ?
             WHERE name = ? AND (holder = ? OR expires_at <= ?)",
        )
        .bind(holder)
        .bind(&expires_text)
        .bind(name)
        .bind(holder)
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?
        .rows_affected();
        if updated > 0 {
            true
        } else {
            let existing: Option<(Text,)> =
                sqlx::query_as("SELECT holder FROM depot_leases WHERE name = ?")
                    .bind(name)
                    .fetch_optional(&mut *tx)
                    .await
                    .db(OP)?;
            matches!(existing, Some((existing_holder,)) if existing_holder.as_str() == holder)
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
    pool: &MySqlPool,
    clock: &dyn Clock,
    tenant: &TenantId,
    name: &SecretName,
    envelope: &Envelope,
) -> Result<SecretVersionInfo, Error> {
    const OP: &str = "create secret";
    let now = clock.now();
    let envelope_bytes = serde_json::to_vec(envelope).db(OP)?;
    let mut tx = pool.begin().await.db(OP)?;
    // Serialise version allocation on the tenant row. Locking the
    // secret's own rows takes gap locks when it has no versions yet, and
    // two first creates then deadlock on insert.
    sqlx::query("SELECT id FROM tenants WHERE id = ? FOR UPDATE")
        .bind(tenant.as_str())
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
    // Allocate from the high-water mark, not MAX(version): deleting a
    // secret can remove its version rows, and a version number must never
    // name two different values.
    sqlx::query(
        "INSERT INTO secret_names (tenant_id, name, last_version) VALUES (?, ?, 1)
         ON DUPLICATE KEY UPDATE last_version = last_version + 1",
    )
    .bind(tenant.as_str())
    .bind(name.as_str())
    .execute(&mut *tx)
    .await
    .db(OP)?;
    let version: i64 = sqlx::query_scalar(
        "SELECT last_version FROM secret_names WHERE tenant_id = ? AND name = ?",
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
    pool: &MySqlPool,
    tenant: &TenantId,
    device_id: &str,
    now: Timestamp,
) -> Result<Option<AppleCommandRecord>, Error> {
    const OP: &str = "take next Apple command";
    let mut tx = pool.begin().await.db(OP)?;
    let row: Option<(Text,)> = sqlx::query_as(
        "SELECT id FROM apple_commands
         WHERE tenant_id = ? AND device_id = ? AND user_id IS NULL AND state = 'queued'
         ORDER BY created_at ASC, id ASC LIMIT 1 FOR UPDATE",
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
    .bind(command_id.as_str())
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
    .bind(command_id.as_str())
    .execute(&mut *tx)
    .await
    .db(OP)?;
    let record = load_apple_command(&mut *tx, tenant, command_id.as_str(), OP).await?;
    tx.commit().await.db(OP)?;
    Ok(record)
}

async fn backend_file_record(
    pool: &MySqlPool,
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
         ON DUPLICATE KEY UPDATE sha256 = VALUES(sha256)",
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
    pool: &MySqlPool,
    tenant: &TenantId,
    source_key: &str,
    policy_id: &PolicyId,
    revision: &str,
) -> Result<(), Error> {
    const OP: &str = "put Android policy mapping";
    sqlx::query(
        "INSERT INTO android_policies (tenant_id, source_key, policy_id, revision)
         VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE
             policy_id = VALUES(policy_id),
             revision = VALUES(revision)",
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
    pool: &MySqlPool,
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
         ON DUPLICATE KEY UPDATE declaration_id = VALUES(declaration_id)",
    )
    .bind(tenant.as_str())
    .bind(declaration.id().as_str())
    .bind(declaration.token().as_hex())
    .bind(content.as_str())
    .bind(encode_ts(clock.now()))
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_manifest_put(
    pool: &MySqlPool,
    clock: &dyn Clock,
    tenant: &TenantId,
    manifest: &Manifest,
) -> Result<(), Error> {
    const OP: &str = "put Android manifest";
    let content = serde_json::to_string(manifest).db(OP)?;
    sqlx::query(
        "INSERT INTO android_manifests (tenant_id, token, manifest, created_at)
         VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE token = VALUES(token)",
    )
    .bind(tenant.as_str())
    .bind(manifest.token.as_hex())
    .bind(content.as_str())
    .bind(encode_ts(clock.now()))
    .execute(pool)
    .await
    .db(OP)?;
    Ok(())
}

async fn backend_deployment_manifest_set(
    pool: &MySqlPool,
    tenant: &TenantId,
    version: DeploymentVersion,
    manifest_token: &Sha256,
) -> Result<(), Error> {
    const OP: &str = "set deployment Android manifest";
    sqlx::query(
        "INSERT INTO deployment_android (tenant_id, version, manifest_token)
         VALUES (?, ?, ?)
         ON DUPLICATE KEY UPDATE manifest_token = VALUES(manifest_token)",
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
    pool: &MySqlPool,
    key: &str,
    value: &str,
    now: Timestamp,
) -> Result<(), Error> {
    const OP: &str = "put PKI state";
    sqlx::query(
        "INSERT INTO pki_state (`key`, value, updated_at) VALUES (?, ?, ?)
         ON DUPLICATE KEY UPDATE
             value = VALUES(value),
             updated_at = VALUES(updated_at)",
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
    pool: &MySqlPool,
    channel: NewAppleUserChannel,
) -> Result<AppleUserChannelRecord, Error> {
    const OP: &str = "upsert Apple user channel";
    let mut tx = pool.begin().await.db(OP)?;
    sqlx::query(
        "INSERT INTO apple_user_channels
            (tenant_id, device_id, user_id, enrollment_id, user_short_name,
             user_long_name, topic, push_token, push_magic, configured, updated_at,
             created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE
            enrollment_id = VALUES(enrollment_id),
            user_short_name = VALUES(user_short_name),
            user_long_name = VALUES(user_long_name),
            topic = VALUES(topic),
            push_token = VALUES(push_token),
            push_magic = VALUES(push_magic),
            configured = VALUES(configured),
            updated_at = VALUES(updated_at)",
    )
    .bind(channel.tenant_id.as_str())
    .bind(channel.device_id.as_str())
    .bind(channel.user_id.as_str())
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
    MysqlDepot,
    MySqlPool,
    MySqlRow,
    MySql,
    Text,
    "mysql",
    "check MySQL depot"
);

mttx_depot::oauth_depot_sql!(MySqlPool, MySqlRow);

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn conformance() {
        let Ok(url) = std::env::var("MATTRAX_TEST_MYSQL_URL") else {
            return;
        };
        let (url, database) = fresh_database(&url).await;
        let depot = MysqlDepot::connect(&url)
            .await
            .expect("connect mysql depot");
        mttx_depot::conformance::run(&depot).await;
        purge_leaves_no_tenant_rows(&depot, &database).await;
        drop_database(&depot, &database).await;
    }

    /// Purging every tenant the suite created must leave no row behind in any
    /// table keyed by tenant, including tables added after the purge list.
    async fn purge_leaves_no_tenant_rows(depot: &MysqlDepot, database: &str) {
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
            "SELECT CAST(table_name AS CHAR) FROM information_schema.columns
             WHERE table_schema = ? AND column_name = 'tenant_id'",
        )
        .bind(database)
        .fetch_all(&depot.pool)
        .await
        .expect("list tenant tables");
        assert!(tables.len() > 20, "found only {tables:?}");
        for table in tables {
            let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM `{table}`"
            )))
            .fetch_one(&depot.pool)
            .await
            .expect("count rows");
            assert_eq!(rows, 0, "purge left rows in {table}");
        }
    }

    /// Create an empty database next to the one in `url`, so every run starts
    /// from a fresh migration and fixed ids in the suite never collide.
    async fn fresh_database(url: &str) -> (String, String) {
        let database = format!("mttx_test_{}", TenantId::generate().as_str().to_lowercase());
        let pool = MySqlPool::connect(url).await.expect("connect mysql server");
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE `{database}`")))
            .execute(&pool)
            .await
            .expect("create test database");
        pool.close().await;
        let (base, query) = url
            .split_once('?')
            .map_or((url, None), |(b, q)| (b, Some(q)));
        let server = base.rsplit_once('/').map_or(base, |(server, _)| server);
        let url = match query {
            Some(query) => format!("{server}/{database}?{query}"),
            None => format!("{server}/{database}"),
        };
        (url, database)
    }

    async fn drop_database(depot: &MysqlDepot, database: &str) {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE `{database}`")))
            .execute(&depot.pool)
            .await
            .expect("drop test database");
    }
}
