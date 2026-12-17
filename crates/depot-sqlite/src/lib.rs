//! SQLite implementation of the Mattrax storage depot.

use std::future::Future;
use std::str::FromStr;
use std::time::Duration;

use mttx_depot::{Depot, Entry, Error, validate_key, validate_namespace};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};

/// A depot backed by a SQLite database file.
#[derive(Clone, Debug)]
pub struct SqliteDepot {
    pool: SqlitePool,
}

impl SqliteDepot {
    /// Opens the SQLite database named by a URL and creates its table if needed.
    ///
    /// Both sqlite://path/to/file.db and sqlite::memory: work. Missing
    /// database files are created.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        let options = SqliteConnectOptions::from_str(url)
            .map_err(|error| Error::backend("parse SQLite depot URL", error))?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            .journal_mode(SqliteJournalMode::Wal);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await
            .map_err(|error| Error::backend("connect to SQLite depot", error))?;

        let depot = Self { pool };
        depot.migrate().await?;
        Ok(depot)
    }

    async fn migrate(&self) -> Result<(), Error> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS depot_entries (
                namespace TEXT NOT NULL,
                entry_key TEXT NOT NULL,
                value BLOB NOT NULL,
                PRIMARY KEY (namespace, entry_key)
            )",
        )
        .execute(&self.pool)
        .await
        .map_err(|error| Error::backend("create SQLite depot table", error))?;

        Ok(())
    }
}

impl Depot for SqliteDepot {
    fn kind(&self) -> &'static str {
        "sqlite"
    }

    async fn health(&self) -> Result<(), Error> {
        sqlx::query("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .map(|_| ())
            .map_err(|error| Error::backend("check SQLite depot", error))
    }

    fn get(
        &self,
        namespace: &str,
        key: &str,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, Error>> + Send {
        let namespace = namespace.to_owned();
        let key = key.to_owned();

        async move {
            validate_namespace(&namespace)?;
            validate_key(&key)?;

            let value = sqlx::query_scalar::<_, Vec<u8>>(
                "SELECT value FROM depot_entries WHERE namespace = ? AND entry_key = ?",
            )
            .bind(&namespace)
            .bind(&key)
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| Error::backend("read from SQLite depot", error))?;

            Ok(value)
        }
    }

    fn put(
        &self,
        namespace: &str,
        key: &str,
        value: &[u8],
    ) -> impl Future<Output = Result<(), Error>> + Send {
        let namespace = namespace.to_owned();
        let key = key.to_owned();
        let value = value.to_vec();

        async move {
            validate_namespace(&namespace)?;
            validate_key(&key)?;

            sqlx::query(
                "INSERT INTO depot_entries (namespace, entry_key, value)
                 VALUES (?, ?, ?)
                 ON CONFLICT (namespace, entry_key) DO UPDATE SET value = excluded.value",
            )
            .bind(&namespace)
            .bind(&key)
            .bind(&value)
            .execute(&self.pool)
            .await
            .map_err(|error| Error::backend("write to SQLite depot", error))?;

            Ok(())
        }
    }

    fn delete(
        &self,
        namespace: &str,
        key: &str,
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        let namespace = namespace.to_owned();
        let key = key.to_owned();

        async move {
            validate_namespace(&namespace)?;
            validate_key(&key)?;

            let result =
                sqlx::query("DELETE FROM depot_entries WHERE namespace = ? AND entry_key = ?")
                    .bind(&namespace)
                    .bind(&key)
                    .execute(&self.pool)
                    .await
                    .map_err(|error| Error::backend("delete from SQLite depot", error))?;

            Ok(result.rows_affected() > 0)
        }
    }

    fn list(
        &self,
        namespace: &str,
        prefix: &str,
    ) -> impl Future<Output = Result<Vec<Entry>, Error>> + Send {
        let namespace = namespace.to_owned();
        let prefix = prefix.to_owned();

        async move {
            validate_namespace(&namespace)?;

            let chars = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
            let rows = sqlx::query_as::<_, (String, Vec<u8>)>(
                "SELECT entry_key, value
                 FROM depot_entries
                 WHERE namespace = ? AND substr(entry_key, 1, ?) = ?
                 ORDER BY entry_key",
            )
            .bind(&namespace)
            .bind(chars)
            .bind(&prefix)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| Error::backend("list SQLite depot", error))?;

            Ok(rows
                .into_iter()
                .map(|(key, value)| Entry { key, value })
                .collect())
        }
    }
}
