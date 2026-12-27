//! The backend-agnostic pool and transaction, chosen by URL scheme.

#[cfg(feature = "sqlite")]
use std::path::Path;
#[cfg(feature = "sqlite")]
use std::sync::Arc;
#[cfg(feature = "sqlite")]
use std::time::Duration;

#[cfg(feature = "mysql")]
use crate::mysql::{MysqlPool, MysqlTransaction};
#[cfg(feature = "sqlite")]
use crate::sqlite::{SqliteOptions, SqlitePool, SqliteTransaction};
use crate::{Error, ErrorKind, Executor, Row, Value};

/// How [`Pool::connect`] opens a database.
#[derive(Default)]
pub struct ConnectOptions {
    /// Runs SQLite statements inline on the calling task instead of on a
    /// worker thread per connection.
    pub same_thread: bool,
    /// Watches the commits of SQLite connections; see [`sqlite::CommitGate`](crate::sqlite::CommitGate).
    #[cfg(feature = "sqlite")]
    pub gate: Option<Arc<dyn crate::sqlite::CommitGate>>,
}

/// A pool of connections to one database, SQLite or MySQL.
#[derive(Clone, Debug)]
pub enum Pool {
    #[cfg(feature = "sqlite")]
    Sqlite(SqlitePool),
    #[cfg(feature = "mysql")]
    Mysql(MysqlPool),
}

/// A transaction on one pooled connection. Dropping it without
/// [`commit`](Self::commit) rolls it back.
#[derive(Debug)]
pub enum Transaction {
    #[cfg(feature = "sqlite")]
    Sqlite(SqliteTransaction),
    #[cfg(feature = "mysql")]
    Mysql(MysqlTransaction),
}

/// The SQL dialect of a [`Pool`], for the statements that differ between backends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Sqlite,
    Mysql,
}

impl Pool {
    /// Opens a pool for a `sqlite:` or `mysql:` URL.
    ///
    /// SQLite databases are created when missing and opened with the depot's
    /// pragmas. MySQL pools hold up to 10 connections.
    #[expect(
        clippy::disallowed_methods,
        reason = "file-mode setup creates the database directory before the pool opens it"
    )]
    pub async fn connect(
        url: &str,
        #[cfg_attr(
            not(feature = "sqlite"),
            expect(unused_variables, reason = "ConnectOptions only configures SQLite")
        )]
        opts: ConnectOptions,
    ) -> Result<Self, Error> {
        let scheme = url.split_once(':').map(|(scheme, _)| scheme).unwrap_or("");
        match scheme {
            #[cfg(feature = "sqlite")]
            "sqlite" => {
                let mut options = SqliteOptions::from_url(url)?;
                if let Some(gate) = opts.gate {
                    options = options.commit_gate(gate);
                }
                let is_memory = options.is_memory();
                let options = options
                    .same_thread(opts.same_thread)
                    .create_if_missing(true)
                    .busy_timeout(Duration::from_secs(5))
                    .statement_cache_capacity(256)
                    .pragma("journal_mode", if is_memory { "MEMORY" } else { "WAL" })
                    .pragma("foreign_keys", "ON")
                    .pragma("synchronous", if is_memory { "OFF" } else { "NORMAL" })
                    .pragma("analysis_limit", "400")
                    .pragma("temp_store", "MEMORY")
                    .pragma("journal_size_limit", "8388608")
                    .optimize_on_close(true)
                    .max_connections(if is_memory { 1 } else { 5 });

                if let Some(parent) = options.filename().and_then(Path::parent)
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| Error::new(ErrorKind::Other, error))?;
                }
                Ok(Self::Sqlite(SqlitePool::connect(options).await?))
            }
            #[cfg(feature = "mysql")]
            "mysql" => Ok(Self::Mysql(MysqlPool::connect(url, 10, 256).await?)),
            _ => Err(Error::new(
                ErrorKind::Other,
                format!("unsupported database URL scheme '{scheme}'"),
            )),
        }
    }

    /// The dialect of this pool's backend.
    pub fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_) => Dialect::Sqlite,
            #[cfg(feature = "mysql")]
            Self::Mysql(_) => Dialect::Mysql,
        }
    }

    /// Starts a transaction: `BEGIN IMMEDIATE` on SQLite, `START TRANSACTION` on MySQL.
    pub async fn begin(&self) -> Result<Transaction, Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(pool) => Ok(Transaction::Sqlite(pool.begin().await?)),
            #[cfg(feature = "mysql")]
            Self::Mysql(pool) => Ok(Transaction::Mysql(pool.begin().await?)),
        }
    }
}

impl Transaction {
    /// Commits the transaction.
    pub async fn commit(self) -> Result<(), Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(tx) => tx.commit().await,
            #[cfg(feature = "mysql")]
            Self::Mysql(tx) => tx.commit().await,
        }
    }
}

impl Dialect {
    /// The locking suffix for a read that a transaction will write back.
    pub fn lock(self) -> &'static str {
        match self {
            Self::Sqlite => "",
            Self::Mysql => " FOR UPDATE",
        }
    }

    /// The suffix that makes an insert do nothing when the row already exists.
    ///
    /// `conflict` names the unique key for SQLite. `any_col` is a column of the
    /// table, which MySQL assigns to itself because it has no conflict target.
    /// Unlike `INSERT IGNORE`, this does not hide foreign key or truncation errors.
    pub fn insert_ignore(self, conflict: &str, any_col: &str) -> String {
        match self {
            Self::Sqlite => format!(" ON CONFLICT({conflict}) DO NOTHING"),
            Self::Mysql => format!(" ON DUPLICATE KEY UPDATE {any_col} = {any_col}"),
        }
    }

    /// The suffix that updates the `set` columns of the row that conflicts on `conflict`.
    pub fn upsert(self, conflict: &str, set: &[&str]) -> String {
        match self {
            Self::Sqlite => {
                let assignments: Vec<String> =
                    set.iter().map(|c| format!("{c} = excluded.{c}")).collect();
                format!(
                    " ON CONFLICT({conflict}) DO UPDATE SET {}",
                    assignments.join(", ")
                )
            }
            Self::Mysql => {
                let assignments: Vec<String> =
                    set.iter().map(|c| format!("{c} = VALUES({c})")).collect();
                format!(" ON DUPLICATE KEY UPDATE {}", assignments.join(", "))
            }
        }
    }
}

impl Executor for &Pool {
    async fn execute(self, sql: &str, params: Vec<Value>) -> Result<u64, Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Pool::Sqlite(pool) => pool.execute(sql, params).await,
            #[cfg(feature = "mysql")]
            Pool::Mysql(pool) => pool.execute(sql, params).await,
        }
    }

    async fn fetch_all(self, sql: &str, params: Vec<Value>) -> Result<Vec<Row>, Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Pool::Sqlite(pool) => pool.fetch_all(sql, params).await,
            #[cfg(feature = "mysql")]
            Pool::Mysql(pool) => pool.fetch_all(sql, params).await,
        }
    }

    async fn fetch_optional(self, sql: &str, params: Vec<Value>) -> Result<Option<Row>, Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Pool::Sqlite(pool) => pool.fetch_optional(sql, params).await,
            #[cfg(feature = "mysql")]
            Pool::Mysql(pool) => pool.fetch_optional(sql, params).await,
        }
    }

    async fn execute_script(self, sql: &str) -> Result<(), Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Pool::Sqlite(pool) => pool.execute_script(sql).await,
            #[cfg(feature = "mysql")]
            Pool::Mysql(pool) => pool.execute_script(sql).await,
        }
    }
}

impl Executor for &mut Transaction {
    async fn execute(self, sql: &str, params: Vec<Value>) -> Result<u64, Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Transaction::Sqlite(tx) => (&mut **tx).execute(sql, params).await,
            #[cfg(feature = "mysql")]
            Transaction::Mysql(tx) => (&mut **tx).execute(sql, params).await,
        }
    }

    async fn fetch_all(self, sql: &str, params: Vec<Value>) -> Result<Vec<Row>, Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Transaction::Sqlite(tx) => (&mut **tx).fetch_all(sql, params).await,
            #[cfg(feature = "mysql")]
            Transaction::Mysql(tx) => (&mut **tx).fetch_all(sql, params).await,
        }
    }

    async fn fetch_optional(self, sql: &str, params: Vec<Value>) -> Result<Option<Row>, Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Transaction::Sqlite(tx) => (&mut **tx).fetch_optional(sql, params).await,
            #[cfg(feature = "mysql")]
            Transaction::Mysql(tx) => (&mut **tx).fetch_optional(sql, params).await,
        }
    }

    async fn execute_script(self, sql: &str) -> Result<(), Error> {
        match self {
            #[cfg(feature = "sqlite")]
            Transaction::Sqlite(tx) => (&mut **tx).execute_script(sql).await,
            #[cfg(feature = "mysql")]
            Transaction::Mysql(tx) => (&mut **tx).execute_script(sql).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Dialect;

    #[test]
    fn lock_clause_per_dialect() {
        assert_eq!(Dialect::Sqlite.lock(), "");
        assert_eq!(Dialect::Mysql.lock(), " FOR UPDATE");
    }

    #[test]
    fn insert_ignore_clause_per_dialect() {
        assert_eq!(
            Dialect::Sqlite.insert_ignore("id", "id"),
            " ON CONFLICT(id) DO NOTHING"
        );
        assert_eq!(
            Dialect::Mysql.insert_ignore("id", "name"),
            " ON DUPLICATE KEY UPDATE name = name"
        );
    }

    #[test]
    fn upsert_clause_per_dialect() {
        assert_eq!(
            Dialect::Sqlite.upsert("id", &["name", "email"]),
            " ON CONFLICT(id) DO UPDATE SET name = excluded.name, email = excluded.email"
        );
        assert_eq!(
            Dialect::Mysql.upsert("id", &["name", "email"]),
            " ON DUPLICATE KEY UPDATE name = VALUES(name), email = VALUES(email)"
        );
    }
}
