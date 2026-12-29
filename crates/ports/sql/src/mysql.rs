//! MySQL backend over mysql_async.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::time::Duration;

use mysql_async::prelude::Queryable;
use mysql_async::{DriverError, OptsBuilder, Params, PoolConstraints, PoolOpts, SslOpts};

use crate::{Error, ErrorKind, Executor, Row, Value};

const SESSION_SETUP: &str = "SET sql_mode=(SELECT CONCAT(@@sql_mode, ',PIPES_AS_CONCAT,NO_ENGINE_SUBSTITUTION')),time_zone='+00:00',NAMES 'utf8mb4'";

const BINARY_CHARSET: u16 = 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SslMode {
    Disabled,
    Preferred,
    Required,
    VerifyCa,
    VerifyIdentity,
}

/// A pool of MySQL connections.
#[derive(Clone)]
pub struct MysqlPool {
    pool: mysql_async::Pool,
}

impl fmt::Debug for MysqlPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MysqlPool").finish_non_exhaustive()
    }
}

impl MysqlPool {
    /// Connects to `mysql://user:password@host:port/database`.
    ///
    /// `ssl-mode` (`disabled`, `preferred`, `required`, `verify-ca`,
    /// `verify-identity`; default `preferred`) and `ssl-ca` work as they do
    /// for the MySQL command line client. Other query parameters are passed
    /// to mysql_async.
    pub async fn connect(
        url: &str,
        max_connections: usize,
        statement_cache_capacity: usize,
    ) -> Result<Self, Error> {
        let mut parsed =
            url::Url::parse(url).map_err(|error| Error::new(ErrorKind::Other, error))?;
        let mut mode = SslMode::Preferred;
        let mut ca = None;
        let mut rest = Vec::new();
        for (key, value) in parsed.query_pairs() {
            match key.as_ref() {
                "ssl-mode" | "sslmode" => {
                    mode = match value.to_ascii_lowercase().as_str() {
                        "disabled" => SslMode::Disabled,
                        "preferred" => SslMode::Preferred,
                        "required" => SslMode::Required,
                        "verify_ca" | "verify-ca" => SslMode::VerifyCa,
                        "verify_identity" | "verify-identity" => SslMode::VerifyIdentity,
                        other => {
                            return Err(Error::new(
                                ErrorKind::Other,
                                format!("unknown MySQL ssl-mode '{other}'"),
                            ));
                        }
                    };
                }
                "ssl-ca" | "sslca" => ca = Some(PathBuf::from(value.as_ref())),
                _ => rest.push((key.into_owned(), value.into_owned())),
            }
        }
        if rest.is_empty() {
            parsed.set_query(None);
        } else {
            parsed.query_pairs_mut().clear().extend_pairs(rest);
        }
        let opts = mysql_async::Opts::from_url(parsed.as_str())
            .map_err(|error| Error::new(ErrorKind::Other, error))?;
        let constraints = PoolConstraints::new(0, max_connections)
            .ok_or_else(|| Error::new(ErrorKind::Other, "invalid MySQL pool size"))?;
        let base = OptsBuilder::from_opts(opts)
            .stmt_cache_size(statement_cache_capacity)
            .init(vec![SESSION_SETUP])
            .pool_opts(
                PoolOpts::default()
                    .with_constraints(constraints)
                    .with_reset_connection(false)
                    .with_inactive_connection_ttl(Duration::from_secs(600)),
            );
        let tls = SslOpts::default()
            .with_root_certs(ca.into_iter().map(Into::into).collect())
            .with_danger_accept_invalid_certs(!matches!(
                mode,
                SslMode::VerifyCa | SslMode::VerifyIdentity
            ))
            .with_danger_skip_domain_validation(mode != SslMode::VerifyIdentity);
        let builder = match mode {
            SslMode::Disabled => base,
            SslMode::Required | SslMode::VerifyCa | SslMode::VerifyIdentity => {
                base.ssl_opts(Some(tls))
            }
            SslMode::Preferred => {
                let with_tls = base.clone().ssl_opts(Some(tls));
                match mysql_async::Conn::new(with_tls.clone()).await {
                    Ok(conn) => {
                        conn.disconnect().await?;
                        with_tls
                    }
                    Err(mysql_async::Error::Driver(DriverError::NoClientSslFlagFromServer)) => base,
                    Err(error) => return Err(error.into()),
                }
            }
        };
        Ok(Self {
            pool: mysql_async::Pool::new(builder),
        })
    }

    pub async fn acquire(&self) -> Result<MysqlConn, Error> {
        Ok(MysqlConn {
            conn: self.pool.get_conn().await?,
        })
    }

    /// Starts a transaction with `START TRANSACTION`.
    pub async fn begin(&self) -> Result<MysqlTransaction, Error> {
        let mut tx = MysqlTransaction {
            conn: Some(self.acquire().await?),
        };
        tx.conn_mut()?.conn.query_drop("START TRANSACTION").await?;
        Ok(tx)
    }

    /// Closes every connection once it is returned to the pool.
    pub async fn close(&self) -> Result<(), Error> {
        self.pool.clone().disconnect().await?;
        Ok(())
    }
}

/// A connection checked out of a [`MysqlPool`]; it goes back on drop.
pub struct MysqlConn {
    conn: mysql_async::Conn,
}

impl fmt::Debug for MysqlConn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MysqlConn").finish_non_exhaustive()
    }
}

/// A transaction on one pooled connection. Dropping it without
/// [`commit`](Self::commit) rolls it back before the connection is reused.
pub struct MysqlTransaction {
    conn: Option<MysqlConn>,
}

impl fmt::Debug for MysqlTransaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MysqlTransaction").finish_non_exhaustive()
    }
}

impl MysqlTransaction {
    fn conn_mut(&mut self) -> Result<&mut MysqlConn, Error> {
        self.conn.as_mut().ok_or_else(Error::closed)
    }

    pub async fn commit(mut self) -> Result<(), Error> {
        self.conn_mut()?.conn.query_drop("COMMIT").await?;
        self.conn = None;
        Ok(())
    }

    pub async fn rollback(mut self) -> Result<(), Error> {
        self.conn_mut()?.conn.query_drop("ROLLBACK").await?;
        self.conn = None;
        Ok(())
    }
}

impl Deref for MysqlTransaction {
    type Target = MysqlConn;

    #[expect(
        clippy::expect_used,
        reason = "the connection is only taken by commit, rollback and drop, which consume the transaction"
    )]
    fn deref(&self) -> &MysqlConn {
        self.conn.as_ref().expect("transaction connection")
    }
}

impl DerefMut for MysqlTransaction {
    #[expect(
        clippy::expect_used,
        reason = "the connection is only taken by commit, rollback and drop, which consume the transaction"
    )]
    fn deref_mut(&mut self) -> &mut MysqlConn {
        self.conn.as_mut().expect("transaction connection")
    }
}

impl Drop for MysqlTransaction {
    fn drop(&mut self) {
        let Some(MysqlConn { mut conn }) = self.conn.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if conn.query_drop("ROLLBACK").await.is_err() {
                    let _ = conn.disconnect().await;
                }
            });
        }
    }
}

fn to_mysql(value: Value) -> mysql_async::Value {
    match value {
        Value::Null => mysql_async::Value::NULL,
        Value::Int(value) => mysql_async::Value::Int(value),
        Value::Real(value) => mysql_async::Value::Double(value),
        Value::Text(value) => mysql_async::Value::Bytes(value.into_bytes()),
        Value::Blob(value) => mysql_async::Value::Bytes(value),
    }
}

fn params(values: Vec<Value>) -> Params {
    if values.is_empty() {
        Params::Empty
    } else {
        Params::Positional(values.into_iter().map(to_mysql).collect())
    }
}

fn from_mysql(row: mysql_async::Row) -> Result<Row, Error> {
    let binary: Vec<bool> = row
        .columns_ref()
        .iter()
        .map(|column| column.character_set() == BINARY_CHARSET)
        .collect();
    row.unwrap()
        .into_iter()
        .zip(binary)
        .map(|(value, binary)| match value {
            mysql_async::Value::NULL => Ok(Value::Null),
            mysql_async::Value::Int(value) => Ok(Value::Int(value)),
            mysql_async::Value::UInt(value) => i64::try_from(value)
                .map(Value::Int)
                .map_err(|_| Error::decode(format!("{value} does not fit in i64"))),
            mysql_async::Value::Float(value) => Ok(Value::Real(f64::from(value))),
            mysql_async::Value::Double(value) => Ok(Value::Real(value)),
            mysql_async::Value::Bytes(bytes) if binary => Ok(Value::Blob(bytes)),
            mysql_async::Value::Bytes(bytes) => Ok(match String::from_utf8(bytes) {
                Ok(text) => Value::Text(text),
                Err(error) => Value::Blob(error.into_bytes()),
            }),
            mysql_async::Value::Date(..) | mysql_async::Value::Time(..) => Err(Error::decode(
                "MySQL date and time columns are not supported",
            )),
        })
        .collect::<Result<_, _>>()
        .map(Row::new)
}

impl Executor for &mut MysqlConn {
    async fn execute(self, sql: &str, values: Vec<Value>) -> Result<u64, Error> {
        let result = self.conn.exec_iter(sql, params(values)).await?;
        let affected = result.affected_rows();
        result.drop_result().await?;
        Ok(affected)
    }

    async fn fetch_all(self, sql: &str, values: Vec<Value>) -> Result<Vec<Row>, Error> {
        let rows: Vec<mysql_async::Row> = self.conn.exec(sql, params(values)).await?;
        rows.into_iter().map(from_mysql).collect()
    }

    async fn fetch_optional(self, sql: &str, values: Vec<Value>) -> Result<Option<Row>, Error> {
        let row: Option<mysql_async::Row> = self.conn.exec_first(sql, params(values)).await?;
        row.map(from_mysql).transpose()
    }

    async fn execute_script(self, sql: &str) -> Result<(), Error> {
        self.conn.query_drop(sql).await?;
        Ok(())
    }
}

impl Executor for &MysqlPool {
    async fn execute(self, sql: &str, values: Vec<Value>) -> Result<u64, Error> {
        self.acquire().await?.execute(sql, values).await
    }

    async fn fetch_all(self, sql: &str, values: Vec<Value>) -> Result<Vec<Row>, Error> {
        self.acquire().await?.fetch_all(sql, values).await
    }

    async fn fetch_optional(self, sql: &str, values: Vec<Value>) -> Result<Option<Row>, Error> {
        self.acquire().await?.fetch_optional(sql, values).await
    }

    async fn execute_script(self, sql: &str) -> Result<(), Error> {
        self.acquire().await?.execute_script(sql).await
    }
}

impl From<mysql_async::Error> for Error {
    fn from(error: mysql_async::Error) -> Self {
        let kind = match &error {
            mysql_async::Error::Server(server) => match server.code {
                1062 => ErrorKind::UniqueViolation,
                1205 | 1213 => ErrorKind::Deadlock,
                _ => ErrorKind::Other,
            },
            mysql_async::Error::Driver(DriverError::PoolDisconnected) => ErrorKind::Closed,
            _ => ErrorKind::Other,
        };
        Error::new(kind, error)
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "test code reads the test database URL from the environment"
    )]

    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::MysqlPool;
    use crate::query;

    static NEXT_TABLE: AtomicU64 = AtomicU64::new(0);

    #[tokio::test]
    async fn abandoned_transactions_roll_back_before_the_connection_is_reused() {
        let Ok(url) = std::env::var("MATTRAX_TEST_MYSQL_URL") else {
            return;
        };
        let table = format!(
            "mttx_sql_tx_{}_{}",
            std::process::id(),
            NEXT_TABLE.fetch_add(1, Ordering::Relaxed)
        );
        let pool = MysqlPool::connect(&url, 1, 16).await.expect("connect");
        query(format!("CREATE TABLE {table} (v BIGINT) ENGINE=InnoDB"))
            .execute(&pool)
            .await
            .expect("create table");

        let mut tx = pool.begin().await.expect("begin");
        query(format!("INSERT INTO {table} VALUES (1)"))
            .execute(&mut *tx)
            .await
            .expect("insert");
        drop(tx);

        let cancelled = tokio::time::timeout(Duration::from_millis(200), async {
            let mut tx = pool.begin().await.expect("begin");
            query(format!("INSERT INTO {table} VALUES (2)"))
                .execute(&mut *tx)
                .await
                .expect("insert");
            std::future::pending::<()>().await;
        })
        .await;
        assert!(cancelled.is_err());

        let (count,): (i64,) = query(format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one::<(i64,)>(&pool)
            .await
            .expect("count");
        query(format!("INSERT INTO {table} VALUES (3)"))
            .execute(&pool)
            .await
            .expect("insert after abandoned transactions");
        let other = MysqlPool::connect(&url, 1, 16).await.expect("connect");
        let (visible,): (i64,) = query(format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one::<(i64,)>(&other)
            .await
            .expect("count from another connection");
        other.close().await.expect("close");
        query(format!("DROP TABLE {table}"))
            .execute(&pool)
            .await
            .expect("drop table");
        assert_eq!(count, 0);
        assert_eq!(visible, 1);
    }
}
