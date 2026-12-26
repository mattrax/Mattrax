use crate::{Decode, Error, FromValue, Value};

/// One row of a result, owning its values.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    values: Vec<Value>,
}

impl Row {
    #[cfg(any(feature = "sqlite", feature = "mysql"))]
    pub(crate) fn new(values: Vec<Value>) -> Self {
        Self { values }
    }

    /// Consumes the row into its values, in column order.
    pub fn into_values(self) -> impl Iterator<Item = Value> {
        self.values.into_iter()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Decodes the column at `index`.
    pub fn get<'r, T: Decode<'r>>(&'r self, index: usize) -> Result<T, Error> {
        let value = self
            .values
            .get(index)
            .ok_or_else(|| Error::decode(format!("column {index} is out of range")))?;
        T::decode(value)
    }

    pub(crate) fn into_first<T: FromValue>(self) -> Result<T, Error> {
        let value = self
            .values
            .into_iter()
            .next()
            .ok_or_else(|| Error::decode("row has no columns"))?;
        T::from_value(value)
    }
}

/// A type built from a whole row, such as a tuple of column values.
pub trait FromRow: Sized {
    fn from_row(row: Row) -> Result<Self, Error>;
}

/// Takes the next column of a row being decoded by a [`FromRow`] impl.
#[doc(hidden)]
pub fn take_value<T: FromValue>(values: &mut impl Iterator<Item = Value>) -> Result<T, Error> {
    let value = values
        .next()
        .ok_or_else(|| Error::decode("row has too few columns"))?;
    T::from_value(value)
}

impl FromRow for Row {
    fn from_row(row: Row) -> Result<Self, Error> {
        Ok(row)
    }
}

macro_rules! tuple_from_row {
    ($($name:ident),+) => {
        impl<$($name: FromValue),+> FromRow for ($($name,)+) {
            fn from_row(row: Row) -> Result<Self, Error> {
                let mut values = row.into_values();
                Ok(($(take_value::<$name>(&mut values)?,)+))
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
tuple_from_row!(A, B, C, D, E, F, G, H, I, J);
tuple_from_row!(A, B, C, D, E, F, G, H, I, J, K);
tuple_from_row!(A, B, C, D, E, F, G, H, I, J, K, L);
tuple_from_row!(A, B, C, D, E, F, G, H, I, J, K, L, M);
tuple_from_row!(A, B, C, D, E, F, G, H, I, J, K, L, M, N);
tuple_from_row!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O);
tuple_from_row!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P);

/// Declares a row struct whose fields are its columns, read by position.
///
/// The struct gets a `FromRow` impl that reads the columns in declaration order
/// and a `COLUMNS` constant listing them for `SELECT`. A field marked
/// `#[sql = "expr"]` is read from that SQL expression, aliased to the field name.
#[macro_export]
macro_rules! sql_row {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $(
                $(#[sql = $expr:literal])?
                $field_vis:vis $field:ident : $ty:ty
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        $vis struct $name {
            $($field_vis $field: $ty,)*
        }

        impl $crate::FromRow for $name {
            fn from_row(row: $crate::Row) -> ::core::result::Result<Self, $crate::Error> {
                let mut values = row.into_values();
                ::core::result::Result::Ok(Self {
                    $($field: $crate::take_value(&mut values)?,)*
                })
            }
        }

        impl $name {
            /// The columns to select, in the order `from_row` reads them.
            pub const COLUMNS: &'static str = $crate::__sql_join!(
                $($crate::__sql_column!($field $(, $expr)?),)*
            );
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __sql_column {
    ($field:ident) => {
        stringify!($field)
    };
    ($field:ident, $expr:literal) => {
        concat!($expr, " AS ", stringify!($field))
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __sql_join {
    ($only:expr $(,)?) => {
        $only
    };
    ($first:expr, $($rest:expr),+ $(,)?) => {
        concat!($first, ", ", $crate::__sql_join!($($rest),+))
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    sql_row! {
        #[derive(Debug, PartialEq)]
        struct Sample {
            id: i64,
            #[sql = "upper(name)"]
            name: String,
            active: bool,
        }
    }

    #[test]
    fn sql_row_reads_columns_in_declaration_order() {
        assert_eq!(Sample::COLUMNS, "id, upper(name) AS name, active");
        let row = Row {
            values: vec![Value::Int(7), Value::Text("a".into()), Value::Int(1)],
        };
        assert_eq!(
            Sample::from_row(row).expect("sample row"),
            Sample {
                id: 7,
                name: "a".into(),
                active: true,
            }
        );
    }

    #[test]
    fn sql_row_rejects_a_short_row() {
        let row = Row {
            values: vec![Value::Int(7)],
        };
        assert_eq!(
            Sample::from_row(row).expect_err("short row").kind(),
            ErrorKind::Decode
        );
    }
}
