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

macro_rules! param_from {
    ($($ty:ty => |$v:ident| $body:expr),* $(,)?) => {$(
        impl From<$ty> for Param {
            fn from($v: $ty) -> Self {
                $body
            }
        }
        impl Bind for $ty {
            fn bind_into(self, params: &mut Vec<Param>) {
                params.push(self.into());
            }
        }
    )*};
}

param_from!(
    &str => |v| Self::Text(v.to_owned()),
    String => |v| Self::Text(v),
    &String => |v| Self::Text(v.clone()),
    Text => |v| Self::Text(v.into_string()),
    &Text => |v| Self::Text(v.as_str().to_owned()),
    Option<&str> => |v| Self::OptText(v.map(str::to_owned)),
    Option<String> => |v| Self::OptText(v),
    Option<Text> => |v| Self::OptText(v.map(Text::into_string)),
    Option<&String> => |v| Self::OptText(v.cloned()),
    &[u8] => |v| Self::Bytes(v.to_vec()),
    Vec<u8> => |v| Self::Bytes(v),
    &Vec<u8> => |v| Self::Bytes(v.clone()),
    Option<&[u8]> => |v| Self::OptBytes(v.map(<[u8]>::to_vec)),
    Option<Vec<u8>> => |v| Self::OptBytes(v),
    i64 => |v| Self::Int(v),
    i32 => |v| Self::Int(i64::from(v)),
    u32 => |v| Self::Int(i64::from(v)),
    Option<i64> => |v| Self::OptInt(v),
    bool => |v| Self::Int(i64::from(v)),
    &Option<String> => |v| Self::OptText(v.clone()),
    &Option<Text> => |v| Self::OptText(v.as_ref().map(Text::as_str).map(str::to_owned)),
    &mttx_domain::TenantId => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::Email => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::Sha256 => |v| Self::Text(v.as_hex().to_owned()),
    &mttx_domain::SecretName => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::SessionId => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::TokenId => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::LoginId => |v| Self::Text(v.as_str().to_owned()),
    &android_dm_declarations::DeclarationId => |v| Self::Text(v.as_str().to_owned()),
    &android_dm_declarations::PolicyId => |v| Self::Text(v.as_str().to_owned()),
    &android_dm_protocol::DeviceId => |v| Self::Text(v.as_str().to_owned()),
    &android_dm_protocol::CertificateId => |v| Self::Text(v.as_str().to_owned()),
    &android_dm_protocol::EnrollmentSessionId => |v| Self::Text(v.as_str().to_owned()),
    &android_dm_protocol::CommandId => |v| Self::Text(v.as_str().to_owned()),
    &android_dm_policy::ManagementMode => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::SessionKind => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::SessionPrincipal => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::OAuthClientSource => |v| Self::Text(v.as_str().to_owned()),
    &mttx_domain::OAuthRequestStatus => |v| Self::Text(v.as_str().to_owned()),
    &mttx_depot::DevicePlatform => |v| Self::Text(v.as_str().to_owned()),
    &mttx_depot::DeviceState => |v| Self::Text(v.as_str().to_owned()),
    &mttx_depot::CertificateKind => |v| Self::Text(v.as_str().to_owned()),
    &[u8; 32] => |v| Self::Bytes(v.to_vec()),
    &mttx_domain::Timestamp => |v| Self::Text(crate::encode_ts(*v)),
    &bool => |v| Self::Int(i64::from(*v)),
    &u32 => |v| Self::Int(i64::from(*v)),
    &i64 => |v| Self::Int(*v),
    &Option<Vec<u8>> => |v| Self::OptBytes(v.clone()),
    &Option<[u8; 32]> => |v| Self::OptBytes(v.map(|v| v.to_vec())),
    &Option<u32> => |v| Self::OptInt(v.map(i64::from)),
    &Option<mttx_domain::Timestamp> => |v| Self::OptText(v.map(|t| crate::encode_ts(t))),
    &Option<mttx_domain::Email> => |v| Self::OptText(v.as_ref().map(mttx_domain::Email::as_str).map(str::to_owned)),
    &Option<mttx_domain::Sha256> => |v| Self::OptText(v.as_ref().map(mttx_domain::Sha256::as_hex).map(str::to_owned)),
    &Option<android_dm_protocol::DeviceId> => |v| Self::OptText(v.as_ref().map(android_dm_protocol::DeviceId::as_str).map(str::to_owned)),
    &Option<android_dm_protocol::CertificateId> => |v| Self::OptText(v.as_ref().map(android_dm_protocol::CertificateId::as_str).map(str::to_owned)),
    &Option<android_dm_policy::ManagementMode> => |v| Self::OptText(v.map(android_dm_policy::ManagementMode::as_str).map(str::to_owned)),
    &mttx_domain::Actor => |v| Self::Text(serde_json::to_string(v).expect("actor serializes")),
    &Option<i64> => |v| Self::OptInt(*v),
    &android_dm_policy::DeviceFacts => |v| Self::Text(serde_json::to_string(v).expect("device facts serialize")),
    &Vec<android_dm_declarations::DeclarationStatus> => |v| Self::Text(serde_json::to_string(v).expect("statuses serialize")),
    &u64 => |v| Self::Int(i64::try_from(*v).unwrap_or(0)),
    Option<&[u8; 32]> => |v| Self::OptBytes(v.map(|v| v.to_vec())),
    Option<&mttx_domain::Sha256> => |v| Self::OptText(v.map(|v| mttx_domain::Sha256::as_hex(v).to_owned())),
    Option<mttx_domain::Timestamp> => |v| Self::OptText(v.map(crate::encode_ts)),
);

/// Encode dynamic parameters into a backend argument buffer.
#[macro_export]
macro_rules! encode_arguments {
    ($args:ty, $params:expr) => {{
        let mut args = <$args as Default>::default();
        for param in $params {
            let result = match param {
                $crate::query::Param::Text(value) => {
                    sqlx::Arguments::add(&mut args, value.as_str())
                }
                $crate::query::Param::OptText(value) => {
                    sqlx::Arguments::add(&mut args, value.as_deref())
                }
                $crate::query::Param::Int(value) => sqlx::Arguments::add(&mut args, *value),
                $crate::query::Param::OptInt(value) => sqlx::Arguments::add(&mut args, *value),
                $crate::query::Param::Bytes(value) => {
                    sqlx::Arguments::add(&mut args, value.as_slice())
                }
                $crate::query::Param::OptBytes(value) => {
                    sqlx::Arguments::add(&mut args, value.as_deref())
                }
            };
            result.map_err(sqlx::Error::Encode)?;
        }
        Ok::<$args, sqlx::Error>(args)
    }};
}

/// One value or a flat tuple of values accepted by [`Query::bind_all`].
pub trait Bind {
    fn bind_into(self, params: &mut Vec<Param>);
}

impl Bind for () {
    fn bind_into(self, _params: &mut Vec<Param>) {}
}

macro_rules! impl_bind_tuple {
    ($($name:ident),+) => {
        impl<$($name: Bind),+> Bind for ($($name,)+) {
            #[allow(non_snake_case)]
            fn bind_into(self, params: &mut Vec<Param>) {
                let ($($name,)+) = self;
                $($name.bind_into(params);)+
            }
        }
    };
}

macro_rules! bind_tuples {
    () => {};
    ($head:ident $(, $tail:ident)*) => {
        impl_bind_tuple!($head $(, $tail)*);
        bind_tuples!($($tail),*);
    };
}
bind_tuples!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P);

/// Text source accepted by the query builders.
pub trait SqlText<'q> {
    fn into_cow(self) -> Cow<'q, str>;
}

macro_rules! sql_text {
    ($($ty:ty => |$v:ident| $body:expr),* $(,)?) => {$(
        impl<'q> SqlText<'q> for $ty {
            fn into_cow(self) -> Cow<'q, str> {
                let $v = self;
                $body
            }
        }
    )*};
}

sql_text! {
    &'q str => |v| Cow::Borrowed(v),
    String => |v| Cow::Owned(v),
    &'q String => |v| Cow::Borrowed(v),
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

macro_rules! fetch_methods {
    ($($name:ident -> $ret:ty),* $(,)?) => {$(
        pub async fn $name<'e, E>(self, executor: E) -> Result<$ret, sqlx::Error>
        where
            E: Executor<'e, Database = D::Db>,
        {
            let args = self.arguments()?;
            let query = sqlx::query_with::<D::Db, _>(sqlx::AssertSqlSafe(self.sql.as_ref()), args);
            query.$name(executor).await
        }
    )*};
}

impl<'q, D: SqlDatabase> Query<'q, D>
where
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
{
    pub fn bind(mut self, value: impl Into<Param>) -> Self {
        self.params.push(value.into());
        self
    }

    pub fn bind_all(mut self, values: impl Bind) -> Self {
        values.bind_into(&mut self.params);
        self
    }

    pub fn bind_each<I>(mut self, values: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<Param>,
    {
        self.params.extend(values.into_iter().map(Into::into));
        self
    }

    fn arguments(&self) -> Result<<D::Db as Database>::Arguments, sqlx::Error> {
        D::arguments(&self.params)
    }

    pub async fn execute<'e, E>(self, executor: E) -> Result<ExecResult, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
    {
        let args = self.arguments()?;
        let result = sqlx::query_with::<D::Db, _>(sqlx::AssertSqlSafe(self.sql.as_ref()), args)
            .execute(executor)
            .await?;
        Ok(ExecResult {
            rows: RowsAffected::rows_affected(&result),
        })
    }

    fetch_methods! {
        fetch_optional -> Option<<D::Db as Database>::Row>,
        fetch_all -> Vec<<D::Db as Database>::Row>,
        fetch_one -> <D::Db as Database>::Row,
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
    <D::Db as Database>::Arguments: sqlx::IntoArguments<D::Db>,
    <D::Db as Database>::QueryResult: RowsAffected,
    for<'c> &'c mut <D::Db as Database>::Connection: Executor<'c, Database = D::Db>,
{
    pub fn bind(mut self, value: impl Into<Param>) -> Self {
        self.inner = self.inner.bind(value);
        self
    }

    pub fn bind_all(mut self, values: impl Bind) -> Self {
        self.inner = self.inner.bind_all(values);
        self
    }

    pub fn bind_each<I>(mut self, values: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<Param>,
    {
        self.inner = self.inner.bind_each(values);
        self
    }

    pub async fn fetch_optional<'e, E>(self, executor: E) -> Result<Option<T>, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
    {
        let row = self.inner.fetch_optional(executor).await?;
        row.map(|row| T::from_sql_row(&row)).transpose()
    }

    pub async fn fetch_one<'e, E>(self, executor: E) -> Result<T, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
    {
        let row = self.inner.fetch_one(executor).await?;
        T::from_sql_row(&row)
    }

    pub async fn fetch_all<'e, E>(self, executor: E) -> Result<Vec<T>, sqlx::Error>
    where
        E: Executor<'e, Database = D::Db>,
    {
        let rows = self.inner.fetch_all(executor).await?;
        rows.iter().map(|row| T::from_sql_row(row)).collect()
    }
}
