//! Backend-independent row decoding primitives.

use std::fmt;
use std::ops::Deref;

use sqlx::error::BoxDynError;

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

macro_rules! impl_sql_row {
    ($row:path) => {
        impl SqlRow for $row {
            fn text(&self, index: usize) -> Result<&str, sqlx::Error> {
                use sqlx::Row as _;
                self.try_get_unchecked::<&str, _>(index)
            }

            fn opt_text(&self, index: usize) -> Result<Option<&str>, sqlx::Error> {
                use sqlx::Row as _;
                self.try_get_unchecked::<Option<&str>, _>(index)
            }

            fn int(&self, index: usize) -> Result<i64, sqlx::Error> {
                use sqlx::Row as _;
                self.try_get_unchecked(index)
            }

            fn opt_int(&self, index: usize) -> Result<Option<i64>, sqlx::Error> {
                use sqlx::Row as _;
                self.try_get_unchecked(index)
            }

            fn bytes(&self, index: usize) -> Result<Vec<u8>, sqlx::Error> {
                use sqlx::Row as _;
                self.try_get_unchecked(index)
            }

            fn opt_bytes(&self, index: usize) -> Result<Option<Vec<u8>>, sqlx::Error> {
                use sqlx::Row as _;
                self.try_get_unchecked(index)
            }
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

impl SqlColumn for Text {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error> {
        Ok(Self(row.text(index)?.to_owned()))
    }
}

impl SqlColumn for Option<Text> {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error> {
        Ok(row.opt_text(index)?.map(|value| Text(value.to_owned())))
    }
}

impl SqlColumn for String {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error> {
        Ok(row.text(index)?.to_owned())
    }
}

impl SqlColumn for Option<String> {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error> {
        Ok(row.opt_text(index)?.map(str::to_owned))
    }
}

impl SqlColumn for i64 {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error> {
        row.int(index)
    }
}

impl SqlColumn for Option<i64> {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error> {
        row.opt_int(index)
    }
}

impl SqlColumn for Vec<u8> {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error> {
        row.bytes(index)
    }
}

impl SqlColumn for Option<Vec<u8>> {
    fn from_column<R: SqlRow>(row: &R, index: usize) -> Result<Self, sqlx::Error> {
        row.opt_bytes(index)
    }
}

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

scalar_from_row!(
    Text,
    Option<Text>,
    String,
    Option<String>,
    i64,
    Option<i64>,
    Vec<u8>,
    Option<Vec<u8>>
);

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
