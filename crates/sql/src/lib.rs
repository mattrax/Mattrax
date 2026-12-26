//! A small async SQL layer for the depot, with a SQLite backend over
//! rusqlite and a MySQL backend over mysql_async.
//!
//! Statements are built with [`query`], [`query_as`], [`query_scalar`] or
//! [`raw_sql`] and run on anything that implements [`Executor`]: a pool, a
//! connection or a transaction of either backend.

use std::borrow::Cow;
use std::future::Future;
use std::marker::PhantomData;

mod error;
mod pool;
mod row;
mod value;

#[cfg(feature = "mysql")]
pub mod mysql;
#[cfg(feature = "sqlite")]
pub mod sqlite;

pub use error::{Error, ErrorKind};
pub use pool::{ConnectOptions, Dialect, Pool, Transaction};
pub use row::{FromRow, Row};
pub use value::{Decode, Encode, FromValue, Value};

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
}

/// Starts a statement whose rows are read as [`Row`]s.
pub fn query<'q>(sql: impl Into<Cow<'q, str>>) -> Query<'q> {
    Query {
        sql: sql.into(),
        params: Vec::new(),
    }
}

impl Query<'_> {
    /// Binds the next `?` placeholder.
    pub fn bind(mut self, value: impl Encode) -> Self {
        self.params.push(value.encode());
        self
    }

    pub async fn execute(self, executor: impl Executor) -> Result<QueryResult, Error> {
        let rows_affected = executor.execute(&self.sql, self.params).await?;
        Ok(QueryResult { rows_affected })
    }

    pub async fn fetch_all(self, executor: impl Executor) -> Result<Vec<Row>, Error> {
        executor.fetch_all(&self.sql, self.params).await
    }

    pub async fn fetch_optional(self, executor: impl Executor) -> Result<Option<Row>, Error> {
        executor.fetch_optional(&self.sql, self.params).await
    }

    pub async fn fetch_one(self, executor: impl Executor) -> Result<Row, Error> {
        executor
            .fetch_optional(&self.sql, self.params)
            .await?
            .ok_or_else(Error::row_not_found)
    }
}

/// A statement whose rows are decoded into `T`.
#[derive(Debug)]
#[must_use]
pub struct QueryAs<'q, T> {
    inner: Query<'q>,
    output: PhantomData<fn() -> T>,
}

/// Starts a statement whose rows are decoded with [`FromRow`].
pub fn query_as<'q, T: FromRow>(sql: impl Into<Cow<'q, str>>) -> QueryAs<'q, T> {
    QueryAs {
        inner: query(sql),
        output: PhantomData,
    }
}

impl<T: FromRow> QueryAs<'_, T> {
    /// Binds the next `?` placeholder.
    pub fn bind(mut self, value: impl Encode) -> Self {
        self.inner = self.inner.bind(value);
        self
    }

    pub async fn fetch_all(self, executor: impl Executor) -> Result<Vec<T>, Error> {
        self.inner
            .fetch_all(executor)
            .await?
            .into_iter()
            .map(T::from_row)
            .collect()
    }

    pub async fn fetch_optional(self, executor: impl Executor) -> Result<Option<T>, Error> {
        self.inner
            .fetch_optional(executor)
            .await?
            .map(T::from_row)
            .transpose()
    }

    pub async fn fetch_one(self, executor: impl Executor) -> Result<T, Error> {
        T::from_row(self.inner.fetch_one(executor).await?)
    }
}

/// A statement whose first column is decoded into `T`.
#[derive(Debug)]
#[must_use]
pub struct QueryScalar<'q, T> {
    inner: Query<'q>,
    output: PhantomData<fn() -> T>,
}

/// Starts a statement that reads the first column of each row.
pub fn query_scalar<'q, T: FromValue>(sql: impl Into<Cow<'q, str>>) -> QueryScalar<'q, T> {
    QueryScalar {
        inner: query(sql),
        output: PhantomData,
    }
}

impl<T: FromValue> QueryScalar<'_, T> {
    /// Binds the next `?` placeholder.
    pub fn bind(mut self, value: impl Encode) -> Self {
        self.inner = self.inner.bind(value);
        self
    }

    pub async fn fetch_all(self, executor: impl Executor) -> Result<Vec<T>, Error> {
        self.inner
            .fetch_all(executor)
            .await?
            .into_iter()
            .map(Row::into_first)
            .collect()
    }

    pub async fn fetch_optional(self, executor: impl Executor) -> Result<Option<T>, Error> {
        self.inner
            .fetch_optional(executor)
            .await?
            .map(Row::into_first)
            .transpose()
    }

    pub async fn fetch_one(self, executor: impl Executor) -> Result<T, Error> {
        self.inner.fetch_one(executor).await?.into_first()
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
