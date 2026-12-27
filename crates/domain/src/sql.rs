//! SQL values for the domain types. Text columns hold each type's canonical
//! text, and decoding parses that text back, so a value read from the database
//! is always one the domain could have produced.

use mttx_sql::{Encode, Error, FromValue, Value};

use crate::{
    DeploymentVersion, DevicePlatform, DeviceState, Email, ParseError, SecretName, SecretVersion,
    Sha256, TenantId, Timestamp,
};

fn decode_error(error: ParseError) -> Error {
    Error::decode(error.to_string())
}

macro_rules! sql_text {
    ($($ty:ty),*) => {$(
        impl Encode for $ty {
            fn encode(self) -> Result<Value, Error> {
                Ok(Value::Text(self.to_string()))
            }
        }

        impl FromValue for $ty {
            fn from_value(value: Value) -> Result<Self, Error> {
                let text = String::from_value(value)?;
                <$ty>::parse(&text).map_err(decode_error)
            }
        }
    )*};
}

sql_text!(TenantId, Email, SecretName);

macro_rules! sql_stored {
    ($($ty:ty),*) => {$(
        impl Encode for $ty {
            fn encode(self) -> Result<Value, Error> {
                Ok(Value::Text(self.as_str().to_owned()))
            }
        }

        impl FromValue for $ty {
            fn from_value(value: Value) -> Result<Self, Error> {
                let text = String::from_value(value)?;
                <$ty>::parse(&text)
                    .ok_or_else(|| Error::decode(format!("invalid {} '{text}'", stringify!($ty))))
            }
        }
    )*};
}

sql_stored!(DevicePlatform, DeviceState);

macro_rules! sql_by_ref {
    ($($ty:ty),*) => {$(
        impl Encode for &$ty {
            fn encode(self) -> Result<Value, Error> {
                self.clone().encode()
            }
        }
    )*};
}

sql_by_ref!(
    TenantId,
    Email,
    SecretName,
    Sha256,
    Timestamp,
    DeploymentVersion
);

impl Encode for Sha256 {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Text(self.as_hex().to_owned()))
    }
}

impl FromValue for Sha256 {
    fn from_value(value: Value) -> Result<Self, Error> {
        let text = String::from_value(value)?;
        Sha256::from_hex(text).map_err(decode_error)
    }
}

impl Encode for Timestamp {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Text(self.to_sql_text()))
    }
}

impl FromValue for Timestamp {
    fn from_value(value: Value) -> Result<Self, Error> {
        let text = String::from_value(value)?;
        Timestamp::parse(&text).map_err(decode_error)
    }
}

impl Encode for DeploymentVersion {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Int(i64::from(self.get())))
    }
}

impl Encode for SecretVersion {
    fn encode(self) -> Result<Value, Error> {
        Ok(Value::Int(i64::from(self.get())))
    }
}

impl FromValue for SecretVersion {
    fn from_value(value: Value) -> Result<Self, Error> {
        let number = i64::from_value(value)?;
        let version = u32::try_from(number)
            .map_err(|_| Error::decode(format!("invalid secret version {number}")))?;
        SecretVersion::new(version).map_err(decode_error)
    }
}

impl FromValue for DeploymentVersion {
    fn from_value(value: Value) -> Result<Self, Error> {
        let number = i64::from_value(value)?;
        let version = u32::try_from(number)
            .map_err(|_| Error::decode(format!("invalid deployment version {number}")))?;
        DeploymentVersion::new(version).map_err(decode_error)
    }
}
