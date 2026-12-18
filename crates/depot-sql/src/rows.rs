//! Backend-independent row decoding primitives.

use std::fmt;
use std::ops::Deref;

use sqlx::error::BoxDynError;

use crate::{DbResult, decode_ts, opt_ts as decode_opt_ts};

/// A database text value that decodes correctly from both SQLite TEXT and
/// MySQL's binary-collated VARCHAR columns.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Text(String);

impl Text {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl From<String> for Text {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for Text {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

#[cfg(feature = "sqlite")]
impl sqlx::Type<sqlx::Sqlite> for Text {
    fn type_info() -> sqlx::sqlite::SqliteTypeInfo {
        <String as sqlx::Type<sqlx::Sqlite>>::type_info()
    }

    fn compatible(ty: &sqlx::sqlite::SqliteTypeInfo) -> bool {
        <String as sqlx::Type<sqlx::Sqlite>>::compatible(ty)
    }
}

#[cfg(feature = "sqlite")]
impl<'r> sqlx::Decode<'r, sqlx::Sqlite> for Text {
    fn decode(value: sqlx::sqlite::SqliteValueRef<'r>) -> Result<Self, BoxDynError> {
        Ok(Self(<String as sqlx::Decode<'r, sqlx::Sqlite>>::decode(
            value,
        )?))
    }
}

#[cfg(feature = "mysql")]
impl sqlx::Type<sqlx::MySql> for Text {
    fn type_info() -> sqlx::mysql::MySqlTypeInfo {
        <String as sqlx::Type<sqlx::MySql>>::type_info()
    }

    fn compatible(_ty: &sqlx::mysql::MySqlTypeInfo) -> bool {
        true
    }
}

#[cfg(feature = "mysql")]
impl<'r> sqlx::Decode<'r, sqlx::MySql> for Text {
    fn decode(value: sqlx::mysql::MySqlValueRef<'r>) -> Result<Self, BoxDynError> {
        let bytes = <Vec<u8> as sqlx::Decode<'r, sqlx::MySql>>::decode(value)?;
        Ok(Self(String::from_utf8(bytes)?))
    }
}

/// Typed column access shared by backend rows.
pub trait SqlRow {
    fn text(&self, index: usize) -> Result<&str, sqlx::Error>;
    fn opt_text(&self, index: usize) -> Result<Option<&str>, sqlx::Error>;
    fn int(&self, index: usize) -> Result<i64, sqlx::Error>;
    fn opt_int(&self, index: usize) -> Result<Option<i64>, sqlx::Error>;
    fn bytes(&self, index: usize) -> Result<Vec<u8>, sqlx::Error>;
    fn opt_bytes(&self, index: usize) -> Result<Option<Vec<u8>>, sqlx::Error>;
}

macro_rules! sql_row_fn {
    ($name:ident -> $ty:ty) => {
        fn $name(&self, index: usize) -> Result<$ty, sqlx::Error> {
            use sqlx::Row as _;
            self.try_get_unchecked(index)
        }
    };
}

macro_rules! impl_sql_row {
    ($row:path) => {
        impl SqlRow for $row {
            sql_row_fn! { text -> &str }
            sql_row_fn! { opt_text -> Option<&str> }
            sql_row_fn! { int -> i64 }
            sql_row_fn! { opt_int -> Option<i64> }
            sql_row_fn! { bytes -> Vec<u8> }
            sql_row_fn! { opt_bytes -> Option<Vec<u8>> }
        }
    };
}

#[cfg(feature = "sqlite")]
impl_sql_row!(sqlx::sqlite::SqliteRow);
#[cfg(feature = "mysql")]
impl_sql_row!(sqlx::mysql::MySqlRow);

/// Decode one column of a row.
pub trait SqlColumn: Sized {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error>;
}

macro_rules! column_from_row {
    ($($ty:ty => |$row:ident, $index:ident| $body:expr),* $(,)?) => {$(
        impl SqlColumn for $ty {
            fn from_column<R: SqlRow>($row: &R, $index: usize) -> Result<Self, sqlx::Error> {
                $body
            }
        }
    )*};
}

column_from_row!(
    Text => |row, index| Ok(Text(row.text(index)?.to_owned())),
    Option<Text> => |row, index| Ok(row.opt_text(index)?.map(|value| Text(value.to_owned()))),
    String => |row, index| Ok(row.text(index)?.to_owned()),
    Option<String> => |row, index| Ok(row.opt_text(index)?.map(str::to_owned)),
    i64 => |row, index| row.int(index),
    Option<i64> => |row, index| row.opt_int(index),
    Vec<u8> => |row, index| row.bytes(index),
    Option<Vec<u8>> => |row, index| row.opt_bytes(index),
);

/// Decode a query result (a scalar or tuple of columns).
pub trait FromSqlRow: Sized {
    fn from_sql_row<R: SqlRow>(row: &R) -> Result<Self, sqlx::Error>;
}

macro_rules! scalar_from_row {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl FromSqlRow for $ty {
                fn from_sql_row<R: SqlRow>(row: &R) -> Result<Self, sqlx::Error> {
                    <$ty as SqlColumn>::from_column(row, 0)
                }
            }
        )+
    };
}

scalar_from_row! { Text, Option<Text>, String, Option<String>, i64, Option<i64>, Vec<u8>, Option<Vec<u8>> }

macro_rules! tuple_from_row {
    ($($ty:ident),+) => {
        impl<$($ty: SqlColumn),+> FromSqlRow for ($($ty,)+) {
            #[allow(unused_assignments)]
            fn from_sql_row<R: SqlRow>(row: &R) -> Result<Self, sqlx::Error> {
                #[allow(unused_mut, unused_variables)]
                let mut index = 0usize;
                Ok(($($ty::from_column(row, { let i = index; index += 1; i })?,)+))
            }
        }
    };
}

tuple_from_row!(A);
tuple_from_row!(A, B);
tuple_from_row!(A, B, C);
tuple_from_row!(A, B, C, D);
tuple_from_row!(A, B, C, D, E);
tuple_from_row!(A, B, C, D, E, F);
tuple_from_row!(A, B, C, D, E, F, G);
tuple_from_row!(A, B, C, D, E, F, G, H);
tuple_from_row!(A, B, C, D, E, F, G, H, I);

/// Backend-independent row reader that maps column errors with the operation
/// name and decodes common domain primitives with exhaustive validation.
pub struct SqlRecord<'a, R: SqlRow> {
    row: &'a R,
    operation: &'static str,
}

macro_rules! record_getter {
    ($name:ident -> $ret:ty, |$r:ident, $i:ident| $body:expr) => {
        pub fn $name(&self, index: usize) -> Result<$ret, mttx_depot::Error> {
            let $r = self;
            let $i = index;
            $body
        }
    };
}

impl<'a, R: SqlRow> SqlRecord<'a, R> {
    pub fn new(row: &'a R, operation: &'static str) -> Self {
        Self { row, operation }
    }

    record_getter! { text -> &'a str, |r, i| r.row.text(i).db(r.operation) }
    record_getter! { opt_text -> Option<&'a str>, |r, i| r.row.opt_text(i).db(r.operation) }
    record_getter! { string -> String, |r, i| Ok(r.text(i)?.to_owned()) }
    record_getter! { opt_string -> Option<String>, |r, i| Ok(r.opt_text(i)?.map(str::to_owned)) }
    record_getter! { int -> i64, |r, i| r.row.int(i).db(r.operation) }
    record_getter! { opt_int -> Option<i64>, |r, i| r.row.opt_int(i).db(r.operation) }
    record_getter! { bytes -> Vec<u8>, |r, i| r.row.bytes(i).db(r.operation) }
    record_getter! { opt_bytes -> Option<Vec<u8>>, |r, i| r.row.opt_bytes(i).db(r.operation) }
    record_getter! { tenant_id -> mttx_domain::TenantId, |r, i| mttx_domain::TenantId::parse(r.text(i)?).db(r.operation) }
    record_getter! { email -> mttx_domain::Email, |r, i| mttx_domain::Email::parse(r.text(i)?).db(r.operation) }
    record_getter! { opt_email -> Option<mttx_domain::Email>, |r, i| r.opt_text(i)?.map(|value| mttx_domain::Email::parse(value).db(r.operation)).transpose() }
    record_getter! { sha256 -> mttx_domain::Sha256, |r, i| mttx_domain::Sha256::from_hex(r.text(i)?).db(r.operation) }
    record_getter! { opt_sha256 -> Option<mttx_domain::Sha256>, |r, i| r.opt_text(i)?.map(|value| mttx_domain::Sha256::from_hex(value).db(r.operation)).transpose() }
    record_getter! { ts -> mttx_domain::Timestamp, |r, i| decode_ts(r.text(i)?, r.operation) }
    record_getter! { opt_ts -> Option<mttx_domain::Timestamp>, |r, i| decode_opt_ts(r.opt_text(i)?, r.operation) }
}
