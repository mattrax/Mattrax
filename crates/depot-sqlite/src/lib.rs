//! SQLite backend for the shared SQL depot.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::time::Duration;

use mttx_depot::Error;
use mttx_depot_sql::SqlDatabase;
use mttx_depot_sql::query::Param;
use sqlx::sqlite::{
    Sqlite, SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous,
};
use sqlx::{Arguments as _, Database, Pool};

const MIGRATIONS: &[(i64, &'static str)] = &[(1, include_str!("../migrations/0001_init.sql"))];

/// SQLite dialect marker for the shared SQL depot.
pub struct SqliteBackend;

/// A depot backed by a SQLite database file.
pub type SqliteDepot = mttx_depot_sql::SqlDepot<SqliteBackend>;

impl SqlDatabase for SqliteBackend {
    type Db = Sqlite;

    const KIND: &'static str = "sqlite";
    const BEGIN_SQL: &'static str = "BEGIN IMMEDIATE";
    const MIGRATIONS: &'static [(i64, &'static str)] = MIGRATIONS;
    const SCHEMA_TABLE_SQL: &'static str = "CREATE TABLE IF NOT EXISTS schema_migrations (
        version INTEGER PRIMARY KEY,
        applied_at TEXT NOT NULL
    )";
    const AFTER_MIGRATE_SQL: Option<&'static str> = Some("PRAGMA optimize");

    fn arguments(params: &[Param]) -> Result<<Sqlite as Database>::Arguments, sqlx::Error> {
        let mut args = <Sqlite as Database>::Arguments::default();
        for param in params {
            let result = match param {
                Param::Text(value) => args.add(value.as_str()),
                Param::OptText(value) => args.add(value.as_deref()),
                Param::Int(value) => args.add(*value),
                Param::OptInt(value) => args.add(*value),
                Param::Bytes(value) => args.add(value.as_slice()),
                Param::OptBytes(value) => args.add(value.as_deref()),
            };
            result.map_err(sqlx::Error::Encode)?;
        }
        Ok(args)
    }

    fn lock_clause() -> &'static str {
        ""
    }

    fn null_safe_eq() -> &'static str {
        "IS"
    }

    fn pki_key() -> &'static str {
        "\"key\""
    }

    fn upsert_update(conflict_cols: &str, update_cols: &[&str]) -> String {
        let updates = update_cols
            .iter()
            .map(|column| format!("{column} = excluded.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("ON CONFLICT ({conflict_cols}) DO UPDATE SET {updates}")
    }

    fn upsert_ignore(conflict_cols: &str, _noop_col: &str) -> String {
        format!("ON CONFLICT ({conflict_cols}) DO NOTHING")
    }

    fn connect(
        url: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Pool<Sqlite>, Error>> + Send + '_>> {
        Box::pin(async move {
            const OP: &str = "connect to SQLite depot";
            let is_memory =
                url == "sqlite::memory:" || url.contains(":memory:") || url.contains("mode=memory");
            let mut options = SqliteConnectOptions::from_str(url)
                .map_err(|error| Error::backend(OP, error))?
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
                std::fs::create_dir_all(parent)
                    .map_err(|error| Error::backend("create SQLite depot directory", error))?;
            }

            let max_connections = if is_memory { 1 } else { 5 };
            SqlitePoolOptions::new()
                .max_connections(max_connections)
                .test_before_acquire(false)
                .max_lifetime(None::<Duration>)
                .idle_timeout(Some(Duration::from_secs(300)))
                .connect_with(options)
                .await
                .map_err(|error| Error::backend(OP, error))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mttx_domain::TenantId;

    #[tokio::test]
    async fn conformance() {
        let depot = SqliteDepot::connect("sqlite::memory:")
            .await
            .expect("connect sqlite depot");
        mttx_depot::conformance::run(&depot).await;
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
            .fetch_one(depot.pool())
            .await
            .expect("read journal_mode");
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
            .fetch_one(depot.pool())
            .await
            .expect("read synchronous");
        assert_eq!(synchronous, 1);
        let index: Option<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master
             WHERE type = 'index' AND name = 'idx_devices_tenant_id'",
        )
        .fetch_optional(depot.pool())
        .await
        .expect("read schema");
        assert!(index.is_some());
        drop(depot);
        remove_database(&path);
    }
}
