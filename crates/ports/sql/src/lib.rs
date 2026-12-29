//! A small async SQL layer for the depot, with a SQLite backend over
//! rusqlite and a MySQL backend over mysql_async.
//!
//! Statements are built with [`query`] or [`raw_sql`] and run on anything that implements [`Executor`]: a pool, a
//! connection or a transaction of either backend.

use std::borrow::Cow;
use std::future::Future;

mod error;
#[cfg(feature = "serde")]
mod json;
#[cfg(any(feature = "sqlite", feature = "mysql"))]
mod pool;
mod row;
mod value;

#[cfg(feature = "mysql")]
pub mod mysql;
#[cfg(feature = "sqlite")]
pub mod sqlite;

pub use error::{Error, ErrorKind};
#[cfg(feature = "serde")]
pub use json::Json;
#[cfg(any(feature = "sqlite", feature = "mysql"))]
pub use pool::{ConnectOptions, Dialect, Pool, Transaction};
pub use row::{FromRow, Row, take_value};
pub use value::{Encode, FromValue, Value};

/// A pool, connection or transaction that statements run on.
pub trait Executor: Send {
    /// Runs one statement and returns the number of rows it changed.
    fn execute(
        self,
        sql: &str,
        params: Vec<Value>,
    ) -> impl Future<Output = Result<u64, Error>> + Send;

    /// Runs one statement and returns every row it produced.
    fn fetch_all(
        self,
        sql: &str,
        params: Vec<Value>,
    ) -> impl Future<Output = Result<Vec<Row>, Error>> + Send;

    /// Runs one statement and returns its first row, discarding the rest.
    fn fetch_optional(
        self,
        sql: &str,
        params: Vec<Value>,
    ) -> impl Future<Output = Result<Option<Row>, Error>> + Send;

    /// Runs a script of several statements without parameters.
    fn execute_script(self, sql: &str) -> impl Future<Output = Result<(), Error>> + Send;
}

/// The outcome of [`Query::execute`].
#[derive(Clone, Copy, Debug)]
pub struct QueryResult {
    rows_affected: u64,
}

impl QueryResult {
    /// The number of rows the statement changed.
    pub fn rows_affected(&self) -> u64 {
        self.rows_affected
    }
}

/// A statement with bound parameters.
#[derive(Debug)]
#[must_use]
pub struct Query<'q> {
    sql: Cow<'q, str>,
    params: Vec<Value>,
    error: Option<Error>,
}

/// Starts a statement. Its rows are read with [`FromRow`]: a tuple such as `(i64,)` reads columns, and `Row` keeps them raw.
pub fn query<'q>(sql: impl Into<Cow<'q, str>>) -> Query<'q> {
    Query {
        sql: sql.into(),
        params: Vec::new(),
        error: None,
    }
}

impl<'q> Query<'q> {
    /// Binds the next `?` placeholder. A value that cannot be encoded fails the statement when it runs.
    pub fn bind(mut self, value: impl Encode) -> Self {
        match value.encode() {
            Ok(value) => self.params.push(value),
            Err(error) => {
                if self.error.is_none() {
                    self.error = Some(error);
                }
            }
        }
        self
    }

    /// Appends SQL to the statement. Bind its placeholders in the same order.
    pub fn push(mut self, sql: &str) -> Self {
        self.sql.to_mut().push_str(sql);
        self
    }

    /// Appends `sql` and binds `value` to its placeholder when there is a value. Without one, neither is added.
    pub fn filter(self, sql: &str, value: Option<impl Encode>) -> Self {
        match value {
            Some(value) => self.push(sql).bind(value),
            None => self,
        }
    }

    /// Like [`Query::filter`] for SQL with `n` placeholders that all take `value`.
    pub fn filter_n(self, sql: &str, value: Option<impl Encode + Clone>, n: usize) -> Self {
        match value {
            Some(value) => (0..n).fold(self.push(sql), |query, _| query.bind(value.clone())),
            None => self,
        }
    }

    fn statement(self) -> Result<(Cow<'q, str>, Vec<Value>), Error> {
        match self.error {
            Some(error) => Err(error),
            None => Ok((self.sql, self.params)),
        }
    }

    pub async fn execute(self, executor: impl Executor) -> Result<QueryResult, Error> {
        let (sql, params) = self.statement()?;
        let rows_affected = executor.execute(&sql, params).await?;
        Ok(QueryResult { rows_affected })
    }

    pub async fn fetch_all<T: FromRow>(self, executor: impl Executor) -> Result<Vec<T>, Error> {
        let (sql, params) = self.statement()?;
        executor
            .fetch_all(&sql, params)
            .await?
            .into_iter()
            .map(T::from_row)
            .collect()
    }

    pub async fn fetch_optional<T: FromRow>(
        self,
        executor: impl Executor,
    ) -> Result<Option<T>, Error> {
        let (sql, params) = self.statement()?;
        executor
            .fetch_optional(&sql, params)
            .await?
            .map(T::from_row)
            .transpose()
    }

    pub async fn fetch_one<T: FromRow>(self, executor: impl Executor) -> Result<T, Error> {
        let (sql, params) = self.statement()?;
        let row = executor
            .fetch_optional(&sql, params)
            .await?
            .ok_or_else(Error::row_not_found)?;
        T::from_row(row)
    }
}

/// A script of statements without parameters, such as a migration.
#[derive(Debug)]
#[must_use]
pub struct RawSql<'q> {
    sql: &'q str,
}

/// Starts a script of several statements.
pub fn raw_sql(sql: &str) -> RawSql<'_> {
    RawSql { sql }
}

impl RawSql<'_> {
    pub async fn execute(self, executor: impl Executor) -> Result<(), Error> {
        executor.execute_script(self.sql).await
    }
}
