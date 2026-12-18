//! MySQL backend for the shared SQL depot.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use mttx_depot::Error;
use mttx_depot_sql::SqlDatabase;
use mttx_depot_sql::query::Param;
use sqlx::mysql::{MySql, MySqlConnectOptions, MySqlPoolOptions};
use sqlx::{Arguments as _, Connection as _, Database, Pool};

const MIGRATIONS: &[(i64, &'static str)] = &[(1, include_str!("../migrations/0001_init.sql"))];

/// MySQL dialect marker for the shared SQL depot.
pub struct MysqlBackend;

/// A depot backed by a MySQL database.
pub type MysqlDepot = mttx_depot_sql::SqlDepot<MysqlBackend>;

impl SqlDatabase for MysqlBackend {
    type Db = MySql;

    const KIND: &'static str = "mysql";
    const BEGIN_SQL: &'static str = "BEGIN";
    const MIGRATIONS: &'static [(i64, &'static str)] = MIGRATIONS;
    const SCHEMA_TABLE_SQL: &'static str = "CREATE TABLE IF NOT EXISTS schema_migrations (
        version BIGINT PRIMARY KEY,
        applied_at VARCHAR(40) NOT NULL
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin";

    fn arguments(params: &[Param]) -> Result<<MySql as Database>::Arguments, sqlx::Error> {
        let mut args = <MySql as Database>::Arguments::default();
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
        " FOR UPDATE"
    }

    fn null_safe_eq() -> &'static str {
        "<=>"
    }

    fn pki_key() -> &'static str {
        "`key`"
    }

    fn upsert_update(_conflict_cols: &str, update_cols: &[&str]) -> String {
        let updates = update_cols
            .iter()
            .map(|column| format!("{column} = VALUES({column})"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("ON DUPLICATE KEY UPDATE {updates}")
    }

    fn upsert_ignore(_conflict_cols: &str, noop_col: &str) -> String {
        format!("ON DUPLICATE KEY UPDATE {noop_col} = VALUES({noop_col})")
    }

    fn connect(url: &str) -> Pin<Box<dyn Future<Output = Result<Pool<MySql>, Error>> + Send + '_>> {
        Box::pin(async move {
            const OP: &str = "connect to MySQL depot";
            let options = url
                .parse::<MySqlConnectOptions>()
                .map_err(|error| Error::backend(OP, error))?
                .statement_cache_capacity(256);
            MySqlPoolOptions::new()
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
                .map_err(|error| Error::backend(OP, error))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mttx_domain::TenantId;
    use sqlx::mysql::MySqlPool;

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
        drop_database(&depot, &database).await;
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
            .execute(depot.pool())
            .await
            .expect("drop test database");
    }
}
