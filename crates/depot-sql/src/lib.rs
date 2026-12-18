//! Dialect-neutral SQL implementation of the Mattrax metadata depot.
//!
//! Backends provide connection setup and the few SQL dialect details; every
//! domain operation, query and row decoder lives here once.

use std::error::Error as StdError;
use std::fmt::{self, Write as _};
use std::future::Future;
use std::marker::PhantomData;

use sqlx::database::HasStatementCache;
use sqlx::{Database, Pool};

use mttx_domain::Timestamp;

mod depot_impl;
pub mod query;
pub mod rows;

pub use query::{ExecResult, Query, QueryAs, query, query_as};
pub use rows::{FromSqlRow, SqlRow, Text};

/// Row-count access across backend query result types.
pub trait RowsAffected {
    fn rows_affected(&self) -> u64;
}

#[cfg(feature = "sqlite")]
impl RowsAffected for sqlx::sqlite::SqliteQueryResult {
    fn rows_affected(&self) -> u64 {
        sqlx::sqlite::SqliteQueryResult::rows_affected(self)
    }
}

#[cfg(feature = "mysql")]
impl RowsAffected for sqlx::mysql::MySqlQueryResult {
    fn rows_affected(&self) -> u64 {
        sqlx::mysql::MySqlQueryResult::rows_affected(self)
    }
}

/// Error mapping used by depot operations.
pub(crate) trait DbResult<T> {
    fn db(self, operation: &'static str) -> Result<T, mttx_depot::Error>;
}

impl<T, E> DbResult<T> for Result<T, E>
where
    E: StdError + Send + Sync + 'static,
{
    fn db(self, operation: &'static str) -> Result<T, mttx_depot::Error> {
        self.map_err(|error| mttx_depot::Error::backend(operation, error))
    }
}

/// Format `column = value` assignments for a dialect UPSERT clause.
pub fn upsert_set(columns: &str, value: impl Fn(&str) -> String) -> String {
    columns
        .split(',')
        .map(str::trim)
        .map(|column| format!("{column} = {}", value(column)))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn data_error(operation: &'static str, message: String) -> mttx_depot::Error {
    mttx_depot::Error::backend(
        operation,
        std::io::Error::new(std::io::ErrorKind::InvalidData, message),
    )
}

/// Store timestamps as fixed-width UTC RFC 3339 so SQL string comparison and
/// ordering agree with chronological ordering.
pub(crate) fn encode_ts(timestamp: Timestamp) -> String {
    let mut out = String::with_capacity(40);
    let _ = write!(out, "{timestamp}");
    let body_len = if out.ends_with("+00:00") {
        out.len() - 6
    } else if out.ends_with('Z') {
        out.len() - 1
    } else {
        return out;
    };
    out.truncate(body_len);
    match out.find('.') {
        Some(dot) => {
            let fraction_len = body_len - dot - 1;
            if fraction_len > 9 {
                out.truncate(dot + 10);
            } else if fraction_len < 9 {
                const ZEROS: &str = "000000000";
                out.insert_str(body_len, &ZEROS[..9 - fraction_len]);
            }
        }
        None => out.insert_str(body_len, ".000000000"),
    }
    out.push('Z');
    out
}

pub(crate) fn decode_ts(
    value: &str,
    operation: &'static str,
) -> Result<Timestamp, mttx_depot::Error> {
    Timestamp::parse(value).db(operation)
}

pub(crate) fn opt_ts(
    value: Option<impl AsRef<str>>,
    operation: &'static str,
) -> Result<Option<Timestamp>, mttx_depot::Error> {
    value
        .map(|value| decode_ts(value.as_ref(), operation))
        .transpose()
}

/// A database backend understood by the shared SQL depot implementation.
pub trait SqlDatabase: Send + Sync + 'static {
    type Db: Database<Row: SqlRow, QueryResult: RowsAffected> + HasStatementCache;

    const KIND: &'static str;
    const BEGIN_SQL: &'static str;
    const MIGRATIONS: &'static [(i64, &'static str)];
    const SCHEMA_TABLE_SQL: &'static str;
    const AFTER_MIGRATE_SQL: Option<&'static str> = None;

    /// Encode dynamically built query parameters for this database.
    fn arguments(params: &[query::Param])
    -> Result<<Self::Db as Database>::Arguments, sqlx::Error>;

    /// Lock suffix for SELECT statements that must lock their rows.
    fn lock_clause() -> &'static str;

    /// Null-safe equality operator.
    fn null_safe_eq() -> &'static str;

    /// Column reference for the pki_state key column.
    fn pki_key() -> &'static str;

    /// Dialect UPSERT clause updating each named column from its inserted value.
    fn upsert_update(conflict_cols: &str, update_cols: &str) -> String;

    /// Dialect UPSERT clause that leaves an existing row untouched.
    fn upsert_ignore(conflict_cols: &str, noop_col: &str) -> String;

    /// Open a fresh connection pool.
    fn connect(url: &str)
    -> impl Future<Output = Result<Pool<Self::Db>, mttx_depot::Error>> + Send;
}

/// A depot backed by a SQL database with the shared query implementation.
pub struct SqlDepot<D: SqlDatabase> {
    pub(crate) pool: Pool<D::Db>,
    pub(crate) marker: PhantomData<fn() -> D>,
}

impl<D: SqlDatabase> Clone for SqlDepot<D> {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            marker: PhantomData,
        }
    }
}

impl<D: SqlDatabase> fmt::Debug for SqlDepot<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqlDepot")
            .field("kind", &D::KIND)
            .finish_non_exhaustive()
    }
}
