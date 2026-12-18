//! Dynamic, dialect-neutral query helpers.

use std::borrow::Cow;
use std::marker::PhantomData;

use sqlx::{Database, Executor};

use crate::{FromSqlRow, RowsAffected, SqlDatabase, Text};

/// A bound parameter value, owned so query chains stay ergonomic.
#[derive(Debug, Clone)]
pub enum Param {
    Text(String),
    OptText(Option<String>),
    Int(i64),
    OptInt(Option<i64>),
    Bytes(Vec<u8>),
    OptBytes(Option<Vec<u8>>),
}

impl From<&str> for Param {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Param {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&String> for Param {
    fn from(value: &String) -> Self {
        Self::Text(value.clone())
    }
}

impl From<Text> for Param {
    fn from(value: Text) -> Self {
        Self::Text(value.into_string())
    }
}

impl From<&Text> for Param {
    fn from(value: &Text) -> Self {
        Self::Text(value.as_str().to_owned())
    }
}

impl From<Option<&str>> for Param {
    fn from(value: Option<&str>) -> Self {
        Self::OptText(value.map(str::to_owned))
    }
}

impl From<Option<String>> for Param {
    fn from(value: Option<String>) -> Self {
        Self::OptText(value)
    }
}

impl From<Option<Text>> for Param {
    fn from(value: Option<Text>) -> Self {
        Self::OptText(value.map(Text::into_string))
    }
}

impl From<Option<&String>> for Param {
    fn from(value: Option<&String>) -> Self {
        Self::OptText(value.cloned())
    }
}

impl From<&[u8]> for Param {
    fn from(value: &[u8]) -> Self {
        Self::Bytes(value.to_vec())
    }
}

impl From<Vec<u8>> for Param {
    fn from(value: Vec<u8>) -> Self {
        Self::Bytes(value)
    }
}

impl From<&Vec<u8>> for Param {
    fn from(value: &Vec<u8>) -> Self {
        Self::Bytes(value.clone())
    }
}

impl From<Option<&[u8]>> for Param {
    fn from(value: Option<&[u8]>) -> Self {
        Self::OptBytes(value.map(<[u8]>::to_vec))
    }
}

impl From<Option<Vec<u8>>> for Param {
    fn from(value: Option<Vec<u8>>) -> Self {
        Self::OptBytes(value)
    }
}

impl From<i64> for Param {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<i32> for Param {
    fn from(value: i32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<u32> for Param {
    fn from(value: u32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<Option<i64>> for Param {
    fn from(value: Option<i64>) -> Self {
        Self::OptInt(value)
    }
}

impl From<bool> for Param {
    fn from(value: bool) -> Self {
        Self::Int(i64::from(value))
    }
}

/// Text source accepted by the query builders.
pub trait SqlText<'q> {
    fn into_cow(self) -> Cow<'q, str>;
}

impl<'q> SqlText<'q> for &'q str {
    fn into_cow(self) -> Cow<'q, str> {
        Cow::Borrowed(self)
    }
}

impl<'q> SqlText<'q> for String {
    fn into_cow(self) -> Cow<'q, str> {
        Cow::Owned(self)
    }
}

impl<'q> SqlText<'q> for &'q String {
    fn into_cow(self) -> Cow<'q, str> {
        Cow::Borrowed(self)
    }
}

impl<'q> SqlText<'q> for sqlx::AssertSqlSafe<&'q str> {
    fn into_cow(self) -> Cow<'q, str> {
        Cow::Borrowed(self.0)
    }
}

impl<'q> SqlText<'q> for sqlx::AssertSqlSafe<String> {
    fn into_cow(self) -> Cow<'q, str> {
        Cow::Owned(self.0)
    }
}

/// Result of executing a statement.
#[derive(Clone, Copy, Debug)]
pub struct ExecResult {
    rows: u64,
}

impl ExecResult {
    pub fn rows_affected(&self) -> u64 {
        self.rows
    }
}

/// A dynamically-bound query returning raw backend rows.
pub struct Query<'q, D: SqlDatabase> {
    sql: Cow<'q, str>,
    params: Vec<Param>,
    marker: PhantomData<fn() -> D>,
}

pub fn query<'q, D: SqlDatabase>(sql: impl SqlText<'q>) -> Query<'q, D> {
    Query {
        sql: sql.into_cow(),
        params: Vec::new(),
        marker: PhantomData,
    }
}

impl<'q, D: SqlDatabase> Query<'q, D> {
    pub fn bind(mut self, value: impl Into<Param>) -> Self {
        self.params.push(value.into());
        self
    }

    fn arguments(&self) -> Result<<D::Db as Database>::Arguments, sqlx::Error> {
        D::arguments(&self.params)
    }

    pub async fn execute<'e, E>(self, executor: E) -> Result<ExecResult, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        let args = self.arguments()?;
        let result = sqlx::query_with::<D::Db, _>(sqlx::AssertSqlSafe(self.sql.as_ref()), args)
            .execute(executor)
            .await?;
        Ok(ExecResult {
            rows: RowsAffected::rows_affected(&result),
        })
    }

    pub async fn fetch_optional<'e, E>(
        self,
        executor: E,
    ) -> Result<Option<<D::Db as Database>::Row>, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        let args = self.arguments()?;
        sqlx::query_with::<D::Db, _>(sqlx::AssertSqlSafe(self.sql.as_ref()), args)
            .fetch_optional(executor)
            .await
    }

    pub async fn fetch_all<'e, E>(
        self,
        executor: E,
    ) -> Result<Vec<<D::Db as Database>::Row>, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        let args = self.arguments()?;
        sqlx::query_with::<D::Db, _>(sqlx::AssertSqlSafe(self.sql.as_ref()), args)
            .fetch_all(executor)
            .await
    }

    pub async fn fetch_one<'e, E>(
        self,
        executor: E,
    ) -> Result<<D::Db as Database>::Row, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        let args = self.arguments()?;
        sqlx::query_with::<D::Db, _>(sqlx::AssertSqlSafe(self.sql.as_ref()), args)
            .fetch_one(executor)
            .await
    }
}

/// A query decoded into a typed result.
pub struct QueryAs<'q, D: SqlDatabase, T> {
    inner: Query<'q, D>,
    marker: PhantomData<fn() -> T>,
}

pub fn query_as<'q, D: SqlDatabase, T>(sql: impl SqlText<'q>) -> QueryAs<'q, D, T> {
    QueryAs {
        inner: query::<D>(sql),
        marker: PhantomData,
    }
}

impl<'q, D: SqlDatabase, T> QueryAs<'q, D, T>
where
    T: FromSqlRow,
{
    pub fn bind(mut self, value: impl Into<Param>) -> Self {
        self.inner = self.inner.bind(value);
        self
    }

    pub async fn fetch_optional<'e, E>(self, executor: E) -> Result<Option<T>, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        let row = self.inner.fetch_optional(executor).await?;
        row.map(|row| T::from_sql_row(&row)).transpose()
    }

    pub async fn fetch_one<'e, E>(self, executor: E) -> Result<T, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        let row = self.inner.fetch_one(executor).await?;
        T::from_sql_row(&row)
    }

    pub async fn fetch_all<'e, E>(self, executor: E) -> Result<Vec<T>, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        let rows = self.inner.fetch_all(executor).await?;
        rows.iter().map(|row| T::from_sql_row(row)).collect()
    }
}

/// A query decoded into one scalar value.
pub struct QueryScalar<'q, D: SqlDatabase, T> {
    inner: QueryAs<'q, D, T>,
}

pub fn query_scalar<'q, D: SqlDatabase, T>(sql: impl SqlText<'q>) -> QueryScalar<'q, D, T> {
    QueryScalar {
        inner: query_as::<D, T>(sql),
    }
}

impl<'q, D: SqlDatabase, T> QueryScalar<'q, D, T>
where
    T: FromSqlRow,
{
    pub fn bind(mut self, value: impl Into<Param>) -> Self {
        self.inner = self.inner.bind(value);
        self
    }

    pub async fn fetch_optional<'e, E>(self, executor: E) -> Result<Option<T>, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        self.inner.fetch_optional(executor).await
    }

    pub async fn fetch_one<'e, E>(self, executor: E) -> Result<T, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        self.inner.fetch_one(executor).await
    }

    pub async fn fetch_all<'e, E>(self, executor: E) -> Result<Vec<T>, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
        for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
        <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
        <D::Db as Database>::QueryResult: RowsAffected,
    {
        self.inner.fetch_all(executor).await
    }
}

impl From<&Option<String>> for Param {
    fn from(value: &Option<String>) -> Self {
        Self::OptText(value.clone())
    }
}

impl From<&Option<Text>> for Param {
    fn from(value: &Option<Text>) -> Self {
        Self::OptText(value.as_ref().map(Text::as_str).map(str::to_owned))
    }
}
