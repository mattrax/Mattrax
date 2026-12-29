//! Policy definitions: data describing every setting Mattrax can lint and
//! author, for operating systems and third-party apps alike.
//!
//! A definition source is a directory with a `definitions.yaml` manifest and one
//! definition per file, or the same content processed into a single JSON
//! bundle.

mod check;
mod json_schema;
mod load;
mod model;
mod schema;

pub use check::{Problem, check_definition, check_source};
pub use json_schema::settings_from_json_schema;
pub use load::{Loaded, bundle, load, load_bundle, load_dir, read_dir};
pub use model::*;
pub use schema::{definition_schema, manifest_schema};
