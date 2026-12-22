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

impl FromRow for Row {
    fn from_row(row: Row) -> Result<Self, Error> {
        Ok(row)
    }
}

macro_rules! tuple_from_row {
    ($($name:ident),+) => {
        impl<$($name: FromValue),+> FromRow for ($($name,)+) {
            fn from_row(row: Row) -> Result<Self, Error> {
                let mut values = row.values.into_iter();
                Ok(($(
                    $name::from_value(
                        values
                            .next()
                            .ok_or_else(|| Error::decode("row has too few columns"))?,
                    )?,
                )+))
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
