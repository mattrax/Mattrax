use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Encode, Error, ErrorKind, FromValue, Value};

/// A value stored as JSON text. Decoding accepts text or a blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Json<T>(pub T);

impl<T: Serialize> Encode for Json<T> {
    fn encode(self) -> Result<Value, Error> {
        serde_json::to_string(&self.0)
            .map(Value::Text)
            .map_err(|error| Error::new(ErrorKind::Other, error))
    }
}

impl<T: DeserializeOwned> FromValue for Json<T> {
    fn from_value(value: Value) -> Result<Self, Error> {
        let bytes = Vec::<u8>::from_value(value)?;
        serde_json::from_slice(&bytes)
            .map(Json)
            .map_err(|error| Error::new(ErrorKind::Decode, error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_decodes_from_text_or_blob() {
        let text = Value::Text(r#"{"a":1}"#.to_owned());
        let blob = Value::Blob(br#"{"a":1}"#.to_vec());
        let from_text = Json::<serde_json::Value>::from_value(text).expect("text");
        let from_blob = Json::<serde_json::Value>::from_value(blob).expect("blob");
        assert_eq!(from_text, from_blob);
        assert_eq!(
            Json(from_text.0).encode().expect("encode"),
            Value::Text(r#"{"a":1}"#.to_owned())
        );
    }
}
