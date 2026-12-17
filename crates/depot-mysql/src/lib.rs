//! MySQL implementation of the Mattrax storage depot.

use async_trait::async_trait;
use mttx_depot::{Depot, Entry, Error, validate_key, validate_namespace};
use sqlx::mysql::{MySqlPool, MySqlPoolOptions};

/// A depot backed by a MySQL database.
#[derive(Clone, Debug)]
pub struct MysqlDepot {
    pool: MySqlPool,
}

impl MysqlDepot {
    /// Connects to the MySQL database named by a URL and creates its table if needed.
    ///
    /// The URL uses the standard form mysql://user:password@host:port/database.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        let pool = MySqlPoolOptions::new()
            .max_connections(10)
            .connect(url)
            .await
            .map_err(|error| Error::backend("connect to MySQL depot", error))?;

        let depot = Self { pool };
        depot.migrate().await?;
        Ok(depot)
    }

    async fn migrate(&self) -> Result<(), Error> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS depot_entries (
                namespace VARCHAR(191) NOT NULL,
                entry_key VARCHAR(512) NOT NULL,
                value LONGBLOB NOT NULL,
                PRIMARY KEY (namespace, entry_key)
            ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
        )
        .execute(&self.pool)
        .await
        .map_err(|error| Error::backend("create MySQL depot table", error))?;

        Ok(())
    }
}

#[async_trait]
impl Depot for MysqlDepot {
    fn kind(&self) -> &'static str {
        "mysql"
    }

    async fn health(&self) -> Result<(), Error> {
        sqlx::query("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .map(|_| ())
            .map_err(|error| Error::backend("check MySQL depot", error))
    }

    async fn get(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>, Error> {
        validate_namespace(namespace)?;
        validate_key(key)?;

        sqlx::query_scalar::<_, Vec<u8>>(
            "SELECT value FROM depot_entries WHERE namespace = ? AND entry_key = ?",
        )
        .bind(namespace)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| Error::backend("read from MySQL depot", error))
    }

    async fn put(&self, namespace: &str, key: &str, value: &[u8]) -> Result<(), Error> {
        validate_namespace(namespace)?;
        validate_key(key)?;

        sqlx::query(
            "INSERT INTO depot_entries (namespace, entry_key, value)
             VALUES (?, ?, ?)
             ON DUPLICATE KEY UPDATE value = VALUES(value)",
        )
        .bind(namespace)
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await
        .map_err(|error| Error::backend("write to MySQL depot", error))?;

        Ok(())
    }

    async fn delete(&self, namespace: &str, key: &str) -> Result<bool, Error> {
        validate_namespace(namespace)?;
        validate_key(key)?;

        let result = sqlx::query("DELETE FROM depot_entries WHERE namespace = ? AND entry_key = ?")
            .bind(namespace)
            .bind(key)
            .execute(&self.pool)
            .await
            .map_err(|error| Error::backend("delete from MySQL depot", error))?;

        Ok(result.rows_affected() > 0)
    }

    async fn list(&self, namespace: &str, prefix: &str) -> Result<Vec<Entry>, Error> {
        validate_namespace(namespace)?;

        let chars = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
        let rows = sqlx::query_as::<_, (String, Vec<u8>)>(
            "SELECT entry_key, value
             FROM depot_entries
             WHERE namespace = ? AND SUBSTR(entry_key, 1, ?) = ?
             ORDER BY entry_key",
        )
        .bind(namespace)
        .bind(chars)
        .bind(prefix)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| Error::backend("list MySQL depot", error))?;

        Ok(rows
            .into_iter()
            .map(|(key, value)| Entry { key, value })
            .collect())
    }
}
