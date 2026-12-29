//! JSON Schema for definition files, for editors and CI outside Rust.

use serde_json::Value;

use crate::model::{Definition, Manifest};

/// JSON Schema for one definition file.
pub fn definition_schema() -> Value {
    schemars::schema_for!(Definition).to_value()
}

/// JSON Schema for the `definitions.yaml` manifest.
pub fn manifest_schema() -> Value {
    schemars::schema_for!(Manifest).to_value()
}
