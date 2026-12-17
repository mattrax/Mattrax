//! MySQL implementation of the Mattrax metadata depot.

use std::collections::{BTreeSet, HashSet};
use std::error::Error as StdError;
use std::ops::Deref;

use async_trait::async_trait;
use mttx_depot::{
    ApiTokenInfo, Caller, Depot, DeploymentApprove, DeploymentCreate, DeploymentPage,
    DeploymentPromote, Error, LoginVerify, NewDeployment, NewLogin, NewPersonalToken, NewSession,
    NewTenant, NextSessionTokens, Page, RefreshProof, SecretPut, SessionRefresh, TenantCreate,
    TenantDelete, TenantRestore,
};
use mttx_domain::{
    Actor, Deployment, DeploymentDetail, DeploymentStatus, DeploymentVersion, Email, Envelope,
    FileInfo, LoginId, SecretInfo, SecretName, SessionId, Sha256, Tenant, TenantId, Timestamp,
    TokenId, TokenKind,
};
use sqlx::mysql::{MySql, MySqlPool, MySqlPoolOptions, MySqlTypeInfo};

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

    fn into_string(self) -> String {
        self.0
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

type TenantRow = (Text, Text, Text, Option<i64>, Option<Text>);
type DeploymentRow = (
    i64,
    Text,
    Option<i64>,
    Option<Text>,
    Text,
    Text,
    Option<Text>,
    Option<Text>,
);

trait DbResult<T> {
    fn db(self, operation: &'static str) -> Result<T, Error>;
}

impl<T, E> DbResult<T> for Result<T, E>
where
    E: StdError + Send + Sync + 'static,
{
    fn db(self, operation: &'static str) -> Result<T, Error> {
        self.map_err(|error| Error::backend(operation, error))
    }
}

fn data_error(operation: &'static str, message: String) -> Error {
    Error::backend(
        operation,
        std::io::Error::new(std::io::ErrorKind::InvalidData, message),
    )
}

/// Store timestamps as fixed-width UTC RFC 3339 so SQL string comparison and
/// ordering agree with chronological ordering.
fn encode_ts(timestamp: Timestamp) -> String {
    let raw = timestamp.to_string();
    let (body, suffix) = if let Some(body) = raw.strip_suffix('Z') {
        (body, "Z")
    } else if let Some(body) = raw.strip_suffix("+00:00") {
        (body, "Z")
    } else {
        return raw;
    };
    let (date_time, fraction) = match body.split_once('.') {
        Some((date_time, fraction)) => (date_time, fraction),
        None => (body, ""),
    };
    let mut fraction = fraction.to_owned();
    if fraction.len() < 9 {
        fraction.push_str(&"0".repeat(9 - fraction.len()));
    }
    fraction.truncate(9);
    format!("{date_time}.{fraction}{suffix}")
}

fn decode_ts(value: &str, operation: &'static str) -> Result<Timestamp, Error> {
    Timestamp::parse(value).db(operation)
}

fn opt_ts(value: Option<Text>, operation: &'static str) -> Result<Option<Timestamp>, Error> {
    match value {
        Some(value) => Ok(Some(decode_ts(&value, operation)?)),
        None => Ok(None),
    }
}

fn parse_version(value: i64, operation: &'static str) -> Result<DeploymentVersion, Error> {
    let value = u32::try_from(value)
        .map_err(|_| data_error(operation, format!("invalid deployment version {value}")))?;
    DeploymentVersion::new(value).db(operation)
}

fn opt_version(
    value: Option<i64>,
    operation: &'static str,
) -> Result<Option<DeploymentVersion>, Error> {
    match value {
        Some(value) => Ok(Some(parse_version(value, operation)?)),
        None => Ok(None),
    }
}

fn decode_status(value: &str, operation: &'static str) -> Result<DeploymentStatus, Error> {
    match value {
        "pending" => Ok(DeploymentStatus::Pending),
        "approved" => Ok(DeploymentStatus::Approved),
        other => Err(data_error(
            operation,
            format!("invalid deployment status '{other}'"),
        )),
    }
}

fn decode_actor(value: &str, operation: &'static str) -> Result<Actor, Error> {
    serde_json::from_str(value).db(operation)
}

fn decode_email(value: &str, operation: &'static str) -> Result<Email, Error> {
    Email::parse(value).db(operation)
}

fn decode_secret_name(value: &str, operation: &'static str) -> Result<SecretName, Error> {
    SecretName::parse(value).db(operation)
}

fn decode_sha256(value: &str, operation: &'static str) -> Result<Sha256, Error> {
    Sha256::from_hex(value).db(operation)
}

fn decode_size(value: i64, operation: &'static str) -> Result<u64, Error> {
    u64::try_from(value)
        .map_err(|_| data_error(operation, format!("invalid file size {value}")))
}

fn tenant_from_row(row: TenantRow, operation: &'static str) -> Result<Tenant, Error> {
    let (id, name, created_at, active_version, deleted_at) = row;
    let id = TenantId::parse(&id).db(operation)?;
    let created_at = decode_ts(&created_at, operation)?;
    let active_deployment = opt_version(active_version, operation)?;
    let deleted_at = opt_ts(deleted_at, operation)?;
    let restore_by = deleted_at.map(|deleted_at| deleted_at.add_days(30));
    Ok(Tenant {
        id,
        name: name.into_string(),
        created_at,
        active_deployment,
        deleted_at,
        restore_by,
    })
}

fn deployment_from_row(
    row: DeploymentRow,
    active_version: Option<DeploymentVersion>,
    operation: &'static str,
) -> Result<Deployment, Error> {
    let (
        version,
        status,
        base,
        message,
        created_at,
        created_by,
        approved_at,
        approved_by,
    ) = row;
    let version = parse_version(version, operation)?;
    let status = decode_status(&status, operation)?;
    let base = opt_version(base, operation)?;
    let created_at = decode_ts(&created_at, operation)?;
    let created_by = decode_actor(&created_by, operation)?;
    let approved_at = opt_ts(approved_at, operation)?;
    let approved_by = match approved_by {
        Some(approved_by) => Some(decode_actor(&approved_by, operation)?),
        None => None,
    };
    Ok(Deployment {
        version,
        status,
        active: active_version == Some(version),
        base,
        message: message.map(Text::into_string),
        created_at,
        created_by,
        approved_at,
        approved_by,
    })
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

fn placeholders(count: usize) -> String {
    vec!["?"; count].join(", ")
}

/// A depot backed by a MySQL database.
#[derive(Clone, Debug)]
pub struct MysqlDepot {
    pool: MySqlPool,
}

impl MysqlDepot {
    /// Connects to the MySQL database named by a URL, applying migrations.
    ///
    /// The URL uses the standard form mysql://user:password@host:port/database.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        const OP: &str = "connect to MySQL depot";
        let pool = MySqlPoolOptions::new()
            .max_connections(10)
            .connect(url)
            .await
            .db(OP)?;
        let depot = Self { pool };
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
            sqlx::raw_sql(sql).execute(&mut *tx).await.db(OP)?;
            sqlx::query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")
                .bind(*version)
                .bind(encode_ts(Timestamp::now()))
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
        }
        Ok(())
    }
}

#[async_trait]
impl Depot for MysqlDepot {
    fn kind(&self) -> &'static str {
        "mysql"
    }

    async fn health(&self) -> Result<(), Error> {
        const OP: &str = "check MySQL depot";
        sqlx::query_scalar::<_, i64>("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .db(OP)?;
        Ok(())
    }

    async fn tenant_create(
        &self,
        tenant: NewTenant,
        owner: &Email,
        owner_token: Option<NewPersonalToken>,
    ) -> Result<TenantCreate, Error> {
        const OP: &str = "create tenant";
        let NewTenant {
            id,
            name,
            created_at,
        } = tenant;
        let mut tx = self.pool.begin().await.db(OP)?;

        let active_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
             FROM tenants t
             JOIN tenant_accounts ta ON ta.tenant_id = t.id
             WHERE ta.email = ? AND t.deleted_at IS NULL",
        )
        .bind(owner.as_str())
        .fetch_one(&mut *tx)
        .await
        .db(OP)?;
        if active_count >= 5 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantCreate::EmailLimitReached { max: 5 });
        }

        sqlx::query(
            "INSERT INTO tenants
                (id, name, latest_version, active_version, created_at, deleted_at, purge_started_at)
             VALUES (?, ?, 0, NULL, ?, NULL, NULL)",
        )
        .bind(id.as_str())
        .bind(&name)
        .bind(encode_ts(created_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;

        sqlx::query("INSERT INTO tenant_accounts (tenant_id, email) VALUES (?, ?)")
            .bind(id.as_str())
            .bind(owner.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;

        let owner_token_info = match owner_token {
            Some(token) => {
                let NewPersonalToken {
                    id: token_id,
                    email,
                    name: token_name,
                    secret_sha256,
                    created_at: token_created_at,
                    expires_at,
                } = token;
                sqlx::query(
                    "INSERT INTO api_tokens
                        (id, kind, email, session_id, name, secret_sha256, created_at, expires_at, last_used_at)
                     VALUES (?, 'personal', ?, NULL, ?, ?, ?, ?, NULL)",
                )
                .bind(token_id.as_str())
                .bind(email.as_str())
                .bind(&token_name)
                .bind(secret_sha256.to_vec())
                .bind(encode_ts(token_created_at))
                .bind(encode_ts(expires_at))
                .execute(&mut *tx)
                .await
                .db(OP)?;
                Some(ApiTokenInfo {
                    id: token_id,
                    kind: TokenKind::Personal,
                    name: Some(token_name),
                    expires_at,
                    last_used_at: None,
                })
            }
            None => None,
        };

        tx.commit().await.db(OP)?;
        Ok(TenantCreate::Created {
            tenant: Tenant {
                id,
                name,
                created_at,
                active_deployment: None,
                deleted_at: None,
                restore_by: None,
            },
            owner_token: owner_token_info,
        })
    }

    async fn tenant_list_for(
        &self,
        email: &Email,
        include_deleted: bool,
    ) -> Result<Vec<Tenant>, Error> {
        const OP: &str = "list tenants";
        let sql = if include_deleted {
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at
             FROM tenants t
             JOIN tenant_accounts ta ON ta.tenant_id = t.id
             WHERE ta.email = ?
             ORDER BY t.created_at, t.id"
        } else {
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at
             FROM tenants t
             JOIN tenant_accounts ta ON ta.tenant_id = t.id
             WHERE ta.email = ? AND t.deleted_at IS NULL
             ORDER BY t.created_at, t.id"
        };
        let rows: Vec<TenantRow> = sqlx::query_as(sql)
            .bind(email.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.into_iter()
            .map(|row| tenant_from_row(row, OP))
            .collect()
    }

    async fn tenant_get_for(
        &self,
        email: &Email,
        id: &TenantId,
    ) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let row: Option<TenantRow> = sqlx::query_as(
            "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at
             FROM tenants t
             JOIN tenant_accounts ta ON ta.tenant_id = t.id
             WHERE ta.email = ? AND t.id = ? AND t.deleted_at IS NULL",
        )
        .bind(email.as_str())
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let row: Option<TenantRow> = sqlx::query_as(
            "SELECT id, name, created_at, active_version, deleted_at
             FROM tenants WHERE id = ? AND deleted_at IS NULL",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    async fn tenant_delete(&self, id: &TenantId, email: &Email) -> Result<TenantDelete, Error> {
        const OP: &str = "delete tenant";
        let now = Timestamp::now();
        let mut tx = self.pool.begin().await.db(OP)?;
        let result = sqlx::query(
            "UPDATE tenants SET deleted_at = ?
             WHERE id = ? AND deleted_at IS NULL
               AND EXISTS (
                   SELECT 1 FROM tenant_accounts
                   WHERE tenant_id = ? AND email = ?
               )",
        )
        .bind(encode_ts(now))
        .bind(id.as_str())
        .bind(id.as_str())
        .bind(email.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantDelete::NotFound);
        }
        let row: TenantRow = sqlx::query_as(
            "SELECT id, name, created_at, active_version, deleted_at
             FROM tenants WHERE id = ?",
        )
        .bind(id.as_str())
        .fetch_one(&mut *tx)
        .await
        .db(OP)?;
        let tenant = tenant_from_row(row, OP)?;
        tx.commit().await.db(OP)?;
        Ok(TenantDelete::Deleted(tenant))
    }

    async fn tenant_restore(
        &self,
        id: &TenantId,
        email: &Email,
    ) -> Result<TenantRestore, Error> {
        const OP: &str = "restore tenant";
        let now = Timestamp::now();
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(Text, Text, Text, Option<i64>, Option<Text>, Option<Text>)> =
            sqlx::query_as(
                "SELECT t.id, t.name, t.created_at, t.active_version, t.deleted_at, t.purge_started_at
                 FROM tenants t
                 WHERE t.id = ?
                   AND EXISTS (
                       SELECT 1 FROM tenant_accounts ta
                       WHERE ta.tenant_id = t.id AND ta.email = ?
                   )",
            )
            .bind(id.as_str())
            .bind(email.as_str())
            .fetch_optional(&mut *tx)
            .await
            .db(OP)?;
        let Some((row_id, name, created_at, active_version, deleted_at, purge_started_at)) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::NotFound);
        };

        let Some(deleted_at_raw) = deleted_at else {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::NotDeleted);
        };
        if purge_started_at.is_some() {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::Expired);
        }
        let deleted_at = decode_ts(&deleted_at_raw, OP)?;
        if now > deleted_at.add_days(30) {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::Expired);
        }

        let result = sqlx::query(
            "UPDATE tenants SET deleted_at = NULL
             WHERE id = ? AND deleted_at IS NOT NULL AND purge_started_at IS NULL",
        )
        .bind(row_id.as_str())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(TenantRestore::Expired);
        }
        tx.commit().await.db(OP)?;

        let tenant = Tenant {
            id: TenantId::parse(&row_id).db(OP)?,
            name: name.into_string(),
            created_at: decode_ts(&created_at, OP)?,
            active_deployment: opt_version(active_version, OP)?,
            deleted_at: None,
            restore_by: None,
        };
        Ok(TenantRestore::Restored(tenant))
    }

    async fn tenant_claim_purge(
        &self,
        now: Timestamp,
        limit: u32,
    ) -> Result<Vec<TenantId>, Error> {
        const OP: &str = "claim tenant purge";
        let due_before = encode_ts(now.add_days(-30));
        let stale_before = encode_ts(now.add_seconds(-3600));
        let now_text = encode_ts(now);
        let mut tx = self.pool.begin().await.db(OP)?;
        let rows: Vec<(Text,)> = sqlx::query_as(
            "SELECT id FROM tenants
             WHERE deleted_at IS NOT NULL
               AND deleted_at <= ?
               AND (purge_started_at IS NULL OR purge_started_at < ?)
             ORDER BY deleted_at, id
             LIMIT ?",
        )
        .bind(&due_before)
        .bind(&stale_before)
        .bind(i64::from(limit))
        .fetch_all(&mut *tx)
        .await
        .db(OP)?;

        let mut claimed = Vec::new();
        for (id,) in rows {
            let result = sqlx::query(
                "UPDATE tenants SET purge_started_at = ?
                 WHERE id = ?
                   AND deleted_at IS NOT NULL
                   AND deleted_at <= ?
                   AND (purge_started_at IS NULL OR purge_started_at < ?)",
            )
            .bind(&now_text)
            .bind(id.as_str())
            .bind(&due_before)
            .bind(&stale_before)
            .execute(&mut *tx)
            .await
            .db(OP)?;
            if result.rows_affected() > 0 {
                claimed.push(TenantId::parse(&id).db(OP)?);
            }
        }
        tx.commit().await.db(OP)?;
        Ok(claimed)
    }

    async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool, Error> {
        const OP: &str = "finish tenant purge";
        let mut tx = self.pool.begin().await.db(OP)?;
        for table in [
            "deployment_accounts",
            "deployment_secrets",
            "deployment_files",
            "deployments",
            "secrets",
            "files",
            "tenant_accounts",
        ] {
            let sql = format!("DELETE FROM {table} WHERE tenant_id = ?");
            sqlx::query(&sql)
                .bind(id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
        }
        let result = sqlx::query("DELETE FROM tenants WHERE id = ?")
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        tx.commit().await.db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn login_create(&self, login: NewLogin) -> Result<LoginId, Error> {
        const OP: &str = "create login";
        let NewLogin {
            id,
            email,
            code_hmac,
            created_at,
            expires_at,
        } = login;
        sqlx::query(
            "INSERT INTO logins
                (id, email, code_hmac, attempts, created_at, expires_at, used_at)
             VALUES (?, ?, ?, 0, ?, ?, NULL)",
        )
        .bind(id.as_str())
        .bind(email.as_str())
        .bind(code_hmac.to_vec())
        .bind(encode_ts(created_at))
        .bind(encode_ts(expires_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(id)
    }

    async fn login_verify(
        &self,
        id: &LoginId,
        code_hmac: &[u8; 32],
    ) -> Result<LoginVerify, Error> {
        const OP: &str = "verify login";
        let now = Timestamp::now();
        let now_text = encode_ts(now);
        let mut tx = self.pool.begin().await.db(OP)?;
        let result = sqlx::query(
            "UPDATE logins SET used_at = ?
             WHERE id = ? AND used_at IS NULL
               AND expires_at > ? AND attempts < 5 AND code_hmac = ?",
        )
        .bind(&now_text)
        .bind(id.as_str())
        .bind(&now_text)
        .bind(code_hmac.to_vec())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 1 {
            let email: Text = sqlx::query_scalar("SELECT email FROM logins WHERE id = ?")
                .bind(id.as_str())
                .fetch_one(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(LoginVerify::Verified {
                email: decode_email(&email, OP)?,
            });
        }

        let row: Option<(i64, Text, Option<Text>)> =
            sqlx::query_as("SELECT attempts, expires_at, used_at FROM logins WHERE id = ?")
                .bind(id.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let Some((attempts, expires_at, used_at)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        };
        if used_at.is_some()
            || decode_ts(&expires_at, OP)? <= now
            || attempts >= 5
        {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        }

        let result = sqlx::query(
            "UPDATE logins SET attempts = attempts + 1
             WHERE id = ? AND used_at IS NULL AND expires_at > ? AND attempts < 5",
        )
        .bind(id.as_str())
        .bind(&now_text)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(LoginVerify::Gone);
        }
        let new_attempts: i64 = sqlx::query_scalar("SELECT attempts FROM logins WHERE id = ?")
            .bind(id.as_str())
            .fetch_one(&mut *tx)
            .await
            .db(OP)?;
        tx.commit().await.db(OP)?;
        let attempts_left = 5i64.saturating_sub(new_attempts).clamp(0, 255) as u8;
        Ok(LoginVerify::WrongCode { attempts_left })
    }

    async fn session_create(&self, session: NewSession) -> Result<(), Error> {
        const OP: &str = "create session";
        let NewSession {
            email,
            session_id,
            refresh_id,
            refresh_secret_sha256,
            access_id,
            access_secret_sha256,
            created_at,
            session_expires_at,
            access_expires_at,
        } = session;
        let mut tx = self.pool.begin().await.db(OP)?;
        sqlx::query(
            "INSERT INTO sessions (id, email, created_at, expires_at, revoked_at)
             VALUES (?, ?, ?, ?, NULL)",
        )
        .bind(session_id.as_str())
        .bind(email.as_str())
        .bind(encode_ts(created_at))
        .bind(encode_ts(session_expires_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        sqlx::query(
            "INSERT INTO refresh_tokens
                (id, session_id, secret_sha256, created_at, expires_at, used_at)
             VALUES (?, ?, ?, ?, ?, NULL)",
        )
        .bind(refresh_id.as_str())
        .bind(session_id.as_str())
        .bind(refresh_secret_sha256.to_vec())
        .bind(encode_ts(created_at))
        .bind(encode_ts(session_expires_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        sqlx::query(
            "INSERT INTO api_tokens
                (id, kind, email, session_id, name, secret_sha256, created_at, expires_at, last_used_at)
             VALUES (?, 'access', ?, ?, NULL, ?, ?, ?, NULL)",
        )
        .bind(access_id.as_str())
        .bind(email.as_str())
        .bind(session_id.as_str())
        .bind(access_secret_sha256.to_vec())
        .bind(encode_ts(created_at))
        .bind(encode_ts(access_expires_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        tx.commit().await.db(OP)?;
        Ok(())
    }

    async fn session_refresh(
        &self,
        proof: RefreshProof,
        next: NextSessionTokens,
    ) -> Result<SessionRefresh, Error> {
        const OP: &str = "refresh session";
        let RefreshProof {
            refresh_id,
            secret_sha256,
            now,
        } = proof;
        let NextSessionTokens {
            next_refresh_id,
            next_refresh_secret_sha256,
            next_refresh_expires_at,
            next_access_id,
            next_access_secret_sha256,
            next_access_expires_at,
            now: next_now,
        } = next;
        let now_text = encode_ts(now);
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(
            Text,
            Vec<u8>,
            Text,
            Option<Text>,
            Text,
            Text,
            Option<Text>,
        )> = sqlx::query_as(
            "SELECT rt.session_id, rt.secret_sha256, rt.expires_at, rt.used_at,
                    s.email, s.expires_at, s.revoked_at
             FROM refresh_tokens rt
             JOIN sessions s ON s.id = rt.session_id
             WHERE rt.id = ?",
        )
        .bind(refresh_id.as_str())
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        let Some((
            session_id,
            stored_secret,
            refresh_expires_at,
            used_at,
            email,
            session_expires_at,
            session_revoked_at,
        )) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(SessionRefresh::Invalid);
        };
        if !constant_time_eq(&stored_secret, &secret_sha256)
            || decode_ts(&refresh_expires_at, OP)? <= now
            || session_revoked_at.is_some()
            || decode_ts(&session_expires_at, OP)? <= now
        {
            tx.rollback().await.db(OP)?;
            return Ok(SessionRefresh::Invalid);
        }
        if used_at.is_some() {
            sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(&now_text)
                .bind(session_id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }

        let result = sqlx::query(
            "UPDATE refresh_tokens SET used_at = ?
             WHERE id = ? AND used_at IS NULL AND secret_sha256 = ?",
        )
        .bind(&now_text)
        .bind(refresh_id.as_str())
        .bind(secret_sha256.to_vec())
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(&now_text)
                .bind(session_id.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
            tx.commit().await.db(OP)?;
            return Ok(SessionRefresh::Reused);
        }

        sqlx::query(
            "INSERT INTO refresh_tokens
                (id, session_id, secret_sha256, created_at, expires_at, used_at)
             VALUES (?, ?, ?, ?, ?, NULL)",
        )
        .bind(next_refresh_id.as_str())
        .bind(session_id.as_str())
        .bind(next_refresh_secret_sha256.to_vec())
        .bind(encode_ts(next_now))
        .bind(encode_ts(next_refresh_expires_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        sqlx::query(
            "INSERT INTO api_tokens
                (id, kind, email, session_id, name, secret_sha256, created_at, expires_at, last_used_at)
             VALUES (?, 'access', ?, ?, NULL, ?, ?, ?, NULL)",
        )
        .bind(next_access_id.as_str())
        .bind(email.as_str())
        .bind(session_id.as_str())
        .bind(next_access_secret_sha256.to_vec())
        .bind(encode_ts(next_now))
        .bind(encode_ts(next_access_expires_at))
        .execute(&mut *tx)
        .await
        .db(OP)?;
        tx.commit().await.db(OP)?;

        Ok(SessionRefresh::Rotated {
            email: decode_email(&email, OP)?,
            session_id: SessionId::parse(&session_id).db(OP)?,
        })
    }

    async fn session_revoke(&self, proof: RefreshProof) -> Result<bool, Error> {
        const OP: &str = "revoke session";
        let RefreshProof {
            refresh_id,
            secret_sha256,
            now,
        } = proof;
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(Text, Vec<u8>)> =
            sqlx::query_as("SELECT session_id, secret_sha256 FROM refresh_tokens WHERE id = ?")
                .bind(refresh_id.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        let Some((session_id, stored_secret)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        };
        if !constant_time_eq(&stored_secret, &secret_sha256) {
            tx.rollback().await.db(OP)?;
            return Ok(false);
        }
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(encode_ts(now))
            .bind(session_id.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        tx.commit().await.db(OP)?;
        Ok(true)
    }

    async fn token_authenticate(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<Caller>, Error> {
        const OP: &str = "authenticate token";
        let now = Timestamp::now();
        let row: Option<(
            Text,
            Text,
            Option<Text>,
            Vec<u8>,
            Text,
            Option<Text>,
            Option<Text>,
        )> = sqlx::query_as(
            "SELECT t.kind, t.email, t.session_id, t.secret_sha256, t.expires_at,
                    s.revoked_at, s.expires_at
             FROM api_tokens t
             LEFT JOIN sessions s ON s.id = t.session_id
             WHERE t.id = ?",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        let Some((
            kind,
            email,
            session_id,
            stored_secret,
            token_expires_at,
            session_revoked_at,
            session_expires_at,
        )) = row
        else {
            return Ok(None);
        };
        if !constant_time_eq(&stored_secret, secret_sha256) {
            return Ok(None);
        }
        if decode_ts(&token_expires_at, OP)? <= now {
            return Ok(None);
        }

        let caller = match kind.as_str() {
            "personal" => Caller {
                email: decode_email(&email, OP)?,
                session: None,
            },
            "access" => {
                let Some(session_id) = session_id else {
                    return Ok(None);
                };
                if session_revoked_at.is_some() {
                    return Ok(None);
                }
                let Some(session_expires_at) = session_expires_at else {
                    return Ok(None);
                };
                if decode_ts(&session_expires_at, OP)? <= now {
                    return Ok(None);
                }
                Caller {
                    email: decode_email(&email, OP)?,
                    session: Some(SessionId::parse(&session_id).db(OP)?),
                }
            }
            _ => return Ok(None),
        };

        let threshold = encode_ts(now.add_seconds(-60));
        let _ = sqlx::query(
            "UPDATE api_tokens SET last_used_at = ?
             WHERE id = ? AND (last_used_at IS NULL OR last_used_at < ?)",
        )
        .bind(encode_ts(now))
        .bind(id.as_str())
        .bind(threshold)
        .execute(&self.pool)
        .await;
        Ok(Some(caller))
    }

    async fn token_get(&self, id: &TokenId) -> Result<Option<ApiTokenInfo>, Error> {
        const OP: &str = "get token";
        let row: Option<(Text, Text, Option<Text>, Text, Option<Text>)> = sqlx::query_as(
            "SELECT id, kind, name, expires_at, last_used_at FROM api_tokens WHERE id = ?",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match row {
            None => Ok(None),
            Some((id, kind, name, expires_at, last_used_at)) => {
                let kind = match kind.as_str() {
                    "access" => TokenKind::Access,
                    "personal" => TokenKind::Personal,
                    other => {
                        return Err(data_error(OP, format!("invalid token kind '{other}'")));
                    }
                };
                Ok(Some(ApiTokenInfo {
                    id: TokenId::parse(&id).db(OP)?,
                    kind,
                    name: name.map(Text::into_string),
                    expires_at: decode_ts(&expires_at, OP)?,
                    last_used_at: opt_ts(last_used_at, OP)?,
                }))
            }
        }
    }

    async fn personal_token_create(
        &self,
        token: NewPersonalToken,
    ) -> Result<ApiTokenInfo, Error> {
        const OP: &str = "create personal token";
        let NewPersonalToken {
            id,
            email,
            name,
            secret_sha256,
            created_at,
            expires_at,
        } = token;
        sqlx::query(
            "INSERT INTO api_tokens
                (id, kind, email, session_id, name, secret_sha256, created_at, expires_at, last_used_at)
             VALUES (?, 'personal', ?, NULL, ?, ?, ?, ?, NULL)",
        )
        .bind(id.as_str())
        .bind(email.as_str())
        .bind(&name)
        .bind(secret_sha256.to_vec())
        .bind(encode_ts(created_at))
        .bind(encode_ts(expires_at))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(ApiTokenInfo {
            id,
            kind: TokenKind::Personal,
            name: Some(name),
            expires_at,
            last_used_at: None,
        })
    }

    async fn personal_token_list(&self, email: &Email) -> Result<Vec<ApiTokenInfo>, Error> {
        const OP: &str = "list personal tokens";
        let rows: Vec<(Text, Option<Text>, Text, Option<Text>)> = sqlx::query_as(
            "SELECT id, name, expires_at, last_used_at
             FROM api_tokens
             WHERE email = ? AND kind = 'personal'
             ORDER BY created_at, id",
        )
        .bind(email.as_str())
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(|(id, name, expires_at, last_used_at)| {
                Ok(ApiTokenInfo {
                    id: TokenId::parse(&id).db(OP)?,
                    kind: TokenKind::Personal,
                    name: name.map(Text::into_string),
                    expires_at: decode_ts(&expires_at, OP)?,
                    last_used_at: opt_ts(last_used_at, OP)?,
                })
            })
            .collect()
    }

    async fn personal_token_delete(&self, email: &Email, id: &TokenId) -> Result<bool, Error> {
        const OP: &str = "delete personal token";
        let result =
            sqlx::query("DELETE FROM api_tokens WHERE id = ? AND email = ? AND kind = 'personal'")
                .bind(id.as_str())
                .bind(email.as_str())
                .execute(&self.pool)
                .await
                .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn secret_list(&self, tenant: &TenantId) -> Result<Vec<SecretInfo>, Error> {
        const OP: &str = "list secrets";
        let rows: Vec<(Text, Text, Text)> = sqlx::query_as(
            "SELECT name, created_at, updated_at
             FROM secrets WHERE tenant_id = ? ORDER BY name",
        )
        .bind(tenant.as_str())
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(|(name, created_at, updated_at)| {
                Ok(SecretInfo {
                    name: decode_secret_name(&name, OP)?,
                    created_at: decode_ts(&created_at, OP)?,
                    updated_at: decode_ts(&updated_at, OP)?,
                })
            })
            .collect()
    }

    async fn secret_put(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<SecretPut, Error> {
        const OP: &str = "put secret";
        let now = Timestamp::now();
        let envelope_bytes = serde_json::to_vec(envelope).db(OP)?;
        let mut tx = self.pool.begin().await.db(OP)?;
        let existing: Option<Text> =
            sqlx::query_scalar("SELECT created_at FROM secrets WHERE tenant_id = ? AND name = ?")
                .bind(tenant.as_str())
                .bind(name.as_str())
                .fetch_optional(&mut *tx)
                .await
                .db(OP)?;
        match existing {
            Some(created_at) => {
                let created_at = decode_ts(&created_at, OP)?;
                sqlx::query(
                    "UPDATE secrets SET envelope = ?, updated_at = ?
                     WHERE tenant_id = ? AND name = ?",
                )
                .bind(envelope_bytes)
                .bind(encode_ts(now))
                .bind(tenant.as_str())
                .bind(name.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
                tx.commit().await.db(OP)?;
                Ok(SecretPut::Replaced(SecretInfo {
                    name: name.clone(),
                    created_at,
                    updated_at: now,
                }))
            }
            None => {
                sqlx::query(
                    "INSERT INTO secrets (tenant_id, name, envelope, created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(tenant.as_str())
                .bind(name.as_str())
                .bind(envelope_bytes)
                .bind(encode_ts(now))
                .bind(encode_ts(now))
                .execute(&mut *tx)
                .await
                .db(OP)?;
                tx.commit().await.db(OP)?;
                Ok(SecretPut::Created(SecretInfo {
                    name: name.clone(),
                    created_at: now,
                    updated_at: now,
                }))
            }
        }
    }

    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error> {
        const OP: &str = "delete secret";
        let result = sqlx::query("DELETE FROM secrets WHERE tenant_id = ? AND name = ?")
            .bind(tenant.as_str())
            .bind(name.as_str())
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    async fn deployment_create(
        &self,
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> Result<DeploymentCreate, Error> {
        const OP: &str = "create deployment";
        let NewDeployment {
            config,
            message,
            secrets,
            files,
            accounts,
        } = deployment;
        let created_at = Timestamp::now();
        let created_by_json = serde_json::to_string(created_by).db(OP)?;
        let secret_names: Vec<SecretName> = secrets.into_iter().collect::<BTreeSet<_>>().into_iter().collect();
        let file_hashes: Vec<Sha256> = files.into_iter().collect::<BTreeSet<_>>().into_iter().collect();
        let account_emails: Vec<String> = accounts
            .into_iter()
            .map(|email| email.as_str().to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let mut tx = self.pool.begin().await.db(OP)?;
        let updated = sqlx::query("UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentCreate::TenantNotFound);
        }
        let (latest_version, active_version): (i64, Option<i64>) =
            sqlx::query_as("SELECT latest_version, active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_one(&mut *tx)
                .await
                .db(OP)?;
        let version = parse_version(latest_version, OP)?;
        let base = opt_version(active_version, OP)?;

        sqlx::query(
            "INSERT INTO deployments
                (tenant_id, version, base_version, status, config_sha256, message,
                 created_at, created_by, approved_at, approved_by)
             VALUES (?, ?, ?, 'pending', ?, ?, ?, ?, NULL, NULL)",
        )
        .bind(tenant.as_str())
        .bind(latest_version)
        .bind(active_version)
        .bind(config.as_hex())
        .bind(message.as_deref())
        .bind(encode_ts(created_at))
        .bind(&created_by_json)
        .execute(&mut *tx)
        .await
        .db(OP)?;

        for email in &account_emails {
            sqlx::query("INSERT INTO deployment_accounts (tenant_id, version, email) VALUES (?, ?, ?)")
                .bind(tenant.as_str())
                .bind(latest_version)
                .bind(email.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?;
        }

        if !secret_names.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_secrets (tenant_id, version, name, envelope)
                 SELECT tenant_id, ?, name, envelope
                 FROM secrets
                 WHERE tenant_id = ? AND name IN ({})",
                placeholders(secret_names.len())
            );
            let mut query = sqlx::query(&sql).bind(latest_version).bind(tenant.as_str());
            for name in &secret_names {
                query = query.bind(name.as_str());
            }
            let inserted = query.execute(&mut *tx).await.db(OP)?;
            if inserted.rows_affected() < secret_names.len() as u64 {
                let copied: Vec<(Text,)> = sqlx::query_as(
                    "SELECT name FROM deployment_secrets WHERE tenant_id = ? AND version = ?",
                )
                .bind(tenant.as_str())
                .bind(latest_version)
                .fetch_all(&mut *tx)
                .await
                .db(OP)?;
                let copied: HashSet<&str> = copied.iter().map(|(name,)| name.as_str()).collect();
                let missing: Vec<SecretName> = secret_names
                    .iter()
                    .filter(|name| !copied.contains(name.as_str()))
                    .cloned()
                    .collect();
                tx.rollback().await.db(OP)?;
                return Ok(DeploymentCreate::MissingSecrets(missing));
            }
        }

        if !file_hashes.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_files (tenant_id, version, sha256)
                 SELECT tenant_id, ?, sha256
                 FROM files
                 WHERE tenant_id = ? AND sha256 IN ({})",
                placeholders(file_hashes.len())
            );
            let mut query = sqlx::query(&sql).bind(latest_version).bind(tenant.as_str());
            for hash in &file_hashes {
                query = query.bind(hash.as_hex());
            }
            let inserted = query.execute(&mut *tx).await.db(OP)?;
            if inserted.rows_affected() < file_hashes.len() as u64 {
                let copied: Vec<(Text,)> = sqlx::query_as(
                    "SELECT sha256 FROM deployment_files WHERE tenant_id = ? AND version = ?",
                )
                .bind(tenant.as_str())
                .bind(latest_version)
                .fetch_all(&mut *tx)
                .await
                .db(OP)?;
                let copied: HashSet<&str> = copied.iter().map(|(sha,)| sha.as_str()).collect();
                let missing: Vec<Sha256> = file_hashes
                    .iter()
                    .filter(|sha| !copied.contains(sha.as_hex()))
                    .cloned()
                    .collect();
                tx.rollback().await.db(OP)?;
                return Ok(DeploymentCreate::MissingFiles(missing));
            }
        }

        tx.commit().await.db(OP)?;
        Ok(DeploymentCreate::Created(Deployment {
            version,
            status: DeploymentStatus::Pending,
            active: false,
            base,
            message,
            created_at,
            created_by: created_by.clone(),
            approved_at: None,
            approved_by: None,
        }))
    }

    async fn deployment_list(
        &self,
        tenant: &TenantId,
        page: Page,
    ) -> Result<DeploymentPage, Error> {
        const OP: &str = "list deployments";
        let limit = page.limit.clamp(1, 100) as i64;
        let fetch_limit = limit + 1;
        let active_row: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };

        let rows: Vec<DeploymentRow> = match page.cursor {
            Some(cursor) => {
                sqlx::query_as(
                    "SELECT version, status, base_version, message, created_at, created_by,
                            approved_at, approved_by
                     FROM deployments
                     WHERE tenant_id = ? AND version < ?
                     ORDER BY version DESC
                     LIMIT ?",
                )
                .bind(tenant.as_str())
                .bind(i64::from(cursor.get()))
                .bind(fetch_limit)
                .fetch_all(&self.pool)
                .await
                .db(OP)?
            }
            None => {
                sqlx::query_as(
                    "SELECT version, status, base_version, message, created_at, created_by,
                            approved_at, approved_by
                     FROM deployments
                     WHERE tenant_id = ?
                     ORDER BY version DESC
                     LIMIT ?",
                )
                .bind(tenant.as_str())
                .bind(fetch_limit)
                .fetch_all(&self.pool)
                .await
                .db(OP)?
            }
        };

        let mut items = Vec::new();
        let mut has_more = false;
        for (index, row) in rows.into_iter().enumerate() {
            if index == limit as usize {
                has_more = true;
                break;
            }
            items.push(deployment_from_row(row, active, OP)?);
        }
        let next_cursor = if has_more {
            items.last().map(|deployment| deployment.version)
        } else {
            None
        };
        Ok(DeploymentPage {
            items,
            active,
            next_cursor,
        })
    }

    async fn deployment_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<DeploymentDetail>, Error> {
        const OP: &str = "get deployment";
        let active_row: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };
        let row: Option<DeploymentRow> = sqlx::query_as(
            "SELECT version, status, base_version, message, created_at, created_by,
                    approved_at, approved_by
             FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let deployment = deployment_from_row(row, active, OP)?;

        let secret_rows: Vec<(Text,)> = sqlx::query_as(
            "SELECT name FROM deployment_secrets
             WHERE tenant_id = ? AND version = ? ORDER BY name",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let secrets = secret_rows
            .into_iter()
            .map(|(name,)| decode_secret_name(&name, OP))
            .collect::<Result<Vec<_>, _>>()?;

        let file_rows: Vec<(Text, i64)> = sqlx::query_as(
            "SELECT df.sha256, f.size
             FROM deployment_files df
             JOIN files f ON f.tenant_id = df.tenant_id AND f.sha256 = df.sha256
             WHERE df.tenant_id = ? AND df.version = ?
             ORDER BY df.sha256",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let files = file_rows
            .into_iter()
            .map(|(sha256, size)| {
                Ok(FileInfo {
                    sha256: decode_sha256(&sha256, OP)?,
                    size: decode_size(size, OP)?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;

        Ok(Some(DeploymentDetail {
            deployment,
            secrets,
            files,
        }))
    }

    async fn deployment_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        const OP: &str = "get deployment config";
        let config: Option<Text> = sqlx::query_scalar(
            "SELECT config_sha256 FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match config {
            Some(config) => Ok(Some(decode_sha256(&config, OP)?)),
            None => Ok(None),
        }
    }

    async fn deployment_secrets(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Vec<(SecretName, Envelope)>, Error> {
        const OP: &str = "list deployment secrets";
        let rows: Vec<(Text, Vec<u8>)> = sqlx::query_as(
            "SELECT name, envelope
             FROM deployment_secrets
             WHERE tenant_id = ? AND version = ?
             ORDER BY name",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        rows.into_iter()
            .map(|(name, envelope)| {
                Ok((
                    decode_secret_name(&name, OP)?,
                    serde_json::from_slice(&envelope).db(OP)?,
                ))
            })
            .collect()
    }

    async fn deployment_approve(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        force: bool,
        approved_by: &Actor,
    ) -> Result<DeploymentApprove, Error> {
        const OP: &str = "approve deployment";
        let now = Timestamp::now();
        let now_text = encode_ts(now);
        let approved_by_json = serde_json::to_string(approved_by).db(OP)?;
        let version_value = i64::from(version.get());
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(Text, Option<i64>, Option<Text>, Text, Text)> = sqlx::query_as(
            "SELECT status, base_version, message, created_at, created_by
             FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        let Some((status, base_version, message, created_at, created_by)) = row else {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotFound);
        };
        if status.as_str() != "pending" {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotPending);
        }

        let updated = sqlx::query(
            "UPDATE deployments SET status = 'approved', approved_at = ?, approved_by = ?
             WHERE tenant_id = ? AND version = ? AND status = 'pending'",
        )
        .bind(&now_text)
        .bind(&approved_by_json)
        .bind(tenant.as_str())
        .bind(version_value)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        if updated.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentApprove::NotPending);
        }

        let tenant_update = if force {
            sqlx::query("UPDATE tenants SET active_version = ? WHERE id = ?")
                .bind(version_value)
                .bind(tenant.as_str())
                .execute(&mut *tx)
                .await
                .db(OP)?
        } else {
            sqlx::query(
                "UPDATE tenants SET active_version = ?
                 WHERE id = ? AND active_version <=> ?",
            )
            .bind(version_value)
            .bind(tenant.as_str())
            .bind(base_version)
            .execute(&mut *tx)
            .await
            .db(OP)?
        };
        if tenant_update.rows_affected() == 0 {
            tx.rollback().await.db(OP)?;
            let base_row: Option<(Option<i64>,)> = sqlx::query_as(
                "SELECT base_version FROM deployments WHERE tenant_id = ? AND version = ?",
            )
            .bind(tenant.as_str())
            .bind(version_value)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
            let base = match base_row {
                Some((base_version,)) => opt_version(base_version, OP)?,
                None => None,
            };
            let active_row: Option<(Option<i64>,)> =
                sqlx::query_as("SELECT active_version FROM tenants WHERE id = ?")
                    .bind(tenant.as_str())
                    .fetch_optional(&self.pool)
                    .await
                    .db(OP)?;
            let active = match active_row {
                Some((active_version,)) => opt_version(active_version, OP)?,
                None => None,
            };
            return Ok(DeploymentApprove::StaleBase { base, active });
        }

        sqlx::query("DELETE FROM tenant_accounts WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        sqlx::query(
            "INSERT INTO tenant_accounts (tenant_id, email)
             SELECT tenant_id, email FROM deployment_accounts
             WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        tx.commit().await.db(OP)?;

        Ok(DeploymentApprove::Approved(Deployment {
            version,
            status: DeploymentStatus::Approved,
            active: true,
            base: opt_version(base_version, OP)?,
            message: message.map(Text::into_string),
            created_at: decode_ts(&created_at, OP)?,
            created_by: decode_actor(&created_by, OP)?,
            approved_at: Some(now),
            approved_by: Some(approved_by.clone()),
        }))
    }

    async fn deployment_promote(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<DeploymentPromote, Error> {
        const OP: &str = "promote deployment";
        let version_value = i64::from(version.get());
        let mut tx = self.pool.begin().await.db(OP)?;
        let row: Option<(
            Text,
            Option<i64>,
            Option<Text>,
            Text,
            Text,
            Option<Text>,
            Option<Text>,
        )> = sqlx::query_as(
            "SELECT status, base_version, message, created_at, created_by, approved_at, approved_by
             FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .fetch_optional(&mut *tx)
        .await
        .db(OP)?;
        let Some((
            status,
            base_version,
            message,
            created_at,
            created_by,
            approved_at,
            approved_by,
        )) = row
        else {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentPromote::NotFound);
        };
        if status.as_str() != "approved" {
            tx.rollback().await.db(OP)?;
            return Ok(DeploymentPromote::NotApproved);
        }

        sqlx::query("UPDATE tenants SET active_version = ? WHERE id = ?")
            .bind(version_value)
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        sqlx::query("DELETE FROM tenant_accounts WHERE tenant_id = ?")
            .bind(tenant.as_str())
            .execute(&mut *tx)
            .await
            .db(OP)?;
        sqlx::query(
            "INSERT INTO tenant_accounts (tenant_id, email)
             SELECT tenant_id, email FROM deployment_accounts
             WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .execute(&mut *tx)
        .await
        .db(OP)?;
        tx.commit().await.db(OP)?;

        let approved_by = match approved_by {
            Some(approved_by) => Some(decode_actor(&approved_by, OP)?),
            None => None,
        };
        Ok(DeploymentPromote::Promoted(Deployment {
            version,
            status: DeploymentStatus::Approved,
            active: true,
            base: opt_version(base_version, OP)?,
            message: message.map(Text::into_string),
            created_at: decode_ts(&created_at, OP)?,
            created_by: decode_actor(&created_by, OP)?,
            approved_at: opt_ts(approved_at, OP)?,
            approved_by,
        }))
    }

    async fn missing_files(
        &self,
        tenant: &TenantId,
        hashes: &[Sha256],
    ) -> Result<Vec<Sha256>, Error> {
        const OP: &str = "find missing files";
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT sha256 FROM files WHERE tenant_id = ? AND sha256 IN ({})",
            placeholders(hashes.len())
        );
        let mut query = sqlx::query_scalar::<_, Text>(&sql).bind(tenant.as_str());
        for hash in hashes {
            query = query.bind(hash.as_hex());
        }
        let present: Vec<Text> = query.fetch_all(&self.pool).await.db(OP)?;
        let present: HashSet<String> = present
            .into_iter()
            .map(Text::into_string)
            .collect();
        Ok(hashes
            .iter()
            .filter(|hash| !present.contains(hash.as_hex()))
            .cloned()
            .collect())
    }

    async fn file_record(&self, tenant: &TenantId, file: &FileInfo) -> Result<(), Error> {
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
        .bind(encode_ts(Timestamp::now()))
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn conformance() {
        let Ok(url) = std::env::var("MATTRAX_TEST_MYSQL_URL") else {
            return;
        };
        let depot = MysqlDepot::connect(&url)
            .await
            .expect("connect mysql depot");
        mttx_depot::conformance::run(&depot).await;
    }
}
