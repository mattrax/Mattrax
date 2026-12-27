use crate::{Error, ErrorKind};

/// A value bound to a statement or read from a row.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "NULL",
            Value::Int(_) => "integer",
            Value::Real(_) => "real",
            Value::Text(_) => "text",
            Value::Blob(_) => "blob",
        }
    }

    fn mismatch<T>(&self, expected: &str) -> Result<T, Error> {
        Err(Error::decode(format!(
            "cannot decode {} as {expected}",
            self.type_name()
        )))
    }
}

/// A Rust value that can be bound to a `?` placeholder.
///
/// Encoding fails only for values with no SQL form, such as a JSON value that
/// serde cannot serialise. The error surfaces when the statement runs.
pub trait Encode {
    fn encode(self) -> Result<Value, Error>;
}

impl Encode for Value {
    fn encode(self) -> Result<Value, Error> {
        Ok(self)
    }
}

macro_rules! encode_int {
    ($($ty:ty),*) => {$(
        impl Encode for $ty {
            fn encode(self) -> Result<Value, Error> {
                Ok(Value::Int(i64::from(self)))
            }
        }
        impl Encode for &$ty {
            fn encode(self) -> Result<Value, Error> {
                Ok(Value::Int(i64::from(*self)))
            }
        }
    )*};
}

encode_int!(i64, i32, i16, i8, u32, u16, u8, bool);

impl Encode for u64 {
    fn encode(self) -> Result<Value, Error> {
        i64::try_from(self)
            .map(Value::Int)
            .map_err(|_| Error::new(ErrorKind::Other, format!("{self} does not fit in i64")))
    }
}

impl Encode for f64 {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Real(self))
    }
}

impl Encode for String {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Text(self))
    }
}

impl Encode for &String {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Text(self.clone()))
    }
}

impl Encode for &str {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Text(self.to_owned()))
    }
}

impl Encode for Vec<u8> {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Blob(self))
    }
}

impl Encode for &Vec<u8> {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Blob(self.clone()))
    }
}

impl Encode for &[u8] {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Blob(self.to_vec()))
    }
}

impl<const N: usize> Encode for &[u8; N] {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Blob(self.to_vec()))
    }
}

impl<T: Encode> Encode for Option<T> {
    fn encode(self) -> Result<Value, Error> {
        match self {
            Some(value) => value.encode(),
            None => Ok(Value::Null),
        }
    }
}

impl<'a, T> Encode for &'a Option<T>
where
    &'a T: Encode,
{
    fn encode(self) -> Result<Value, Error> {
        match self {
            Some(value) => value.encode(),
            None => Ok(Value::Null),
        }
    }
}

/// A Rust value that can be taken out of a row.
pub trait FromValue: Sized {
    fn from_value(value: Value) -> Result<Self, Error>;
}

impl FromValue for i64 {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Int(value) => Ok(value),
            other => other.mismatch("i64"),
        }
    }
}

impl FromValue for u32 {
    fn from_value(value: Value) -> Result<Self, Error> {
        let value = i64::from_value(value)?;
        u32::try_from(value).map_err(|_| Error::decode(format!("{value} does not fit in u32")))
    }
}

impl FromValue for u64 {
    fn from_value(value: Value) -> Result<Self, Error> {
        let value = i64::from_value(value)?;
        u64::try_from(value).map_err(|_| Error::decode(format!("{value} does not fit in u64")))
    }
}

impl FromValue for i32 {
    fn from_value(value: Value) -> Result<Self, Error> {
        let value = i64::from_value(value)?;
        i32::try_from(value).map_err(|_| Error::decode(format!("{value} does not fit in i32")))
    }
}

impl FromValue for bool {
    fn from_value(value: Value) -> Result<Self, Error> {
        Ok(i64::from_value(value)? != 0)
    }
}

impl FromValue for f64 {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Real(value) => Ok(value),
            #[expect(
                clippy::cast_precision_loss,
                reason = "SQL REAL columns may hold integers"
            )]
            Value::Int(value) => Ok(value as f64),
            other => other.mismatch("f64"),
        }
    }
}

impl FromValue for String {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Text(value) => Ok(value),
            Value::Blob(value) => {
                String::from_utf8(value).map_err(|error| Error::new(ErrorKind::Decode, error))
            }
            other => other.mismatch("text"),
        }
    }
}

impl FromValue for Vec<u8> {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Blob(value) => Ok(value),
            Value::Text(value) => Ok(value.into_bytes()),
            other => other.mismatch("blob"),
        }
    }
}

impl<T: FromValue> FromValue for Option<T> {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Null => Ok(None),
            value => T::from_value(value).map(Some),
        }
    }
}
