//! The Mattrax deployment config file: `infra/mattrax.yaml`.
//!
//! This crate owns the document's shape and splits reading it in two phases:
//!
//! 1. [`Config::load`] (or [`Config::from_yaml`]) deserialises YAML into raw
//!    values. A [`FileRef`] keeps its path exactly as written and a
//!    [`SecretRef`] keeps the reference, never the secret itself.
//! 2. [`Config::resolve`] produces a [`Resolved`] document with every path
//!    checked on disk. Secrets are loaded by [`SecretRef::load`], which is
//!    async because a store may do I/O (keychain, vault, network).
//!
//! Secrets are not part of the schema yet, so resolution is synchronous today;
//! when the first `!Secret` field lands it takes a [`SecretStore`] and becomes
//! async.
//!
//! The schema is plain `#[derive(Deserialize)]` structs with
//! `#[serde(deny_unknown_fields)]`, so a typo such as `org.support.mail` fails
//! instead of being ignored and YAML errors carry the field path and position.
//!
//! # Example
//!
//! ```no_run
//! use mattrax_config::{Config, Error};
//!
//! fn load() -> Result<(), Error> {
//!     let config = Config::load("infra/mattrax.yaml")?;
//!     let resolved = config.resolve()?;
//!
//!     println!("org: {}", resolved.org.name);
//!     if let Some(logo) = &resolved.org.logo {
//!         println!("logo: {} ({} bytes)", logo.path().display(), logo.len());
//!     }
//!
//!     Ok(())
//! }
//! ```
//!
//! Loading a secret is separate because it is async:
//!
//! ```no_run
//! use std::path::Path;
//!
//! use mattrax_config::{Environment, Error, SecretRef};
//!
//! async fn load_token() -> Result<(), Error> {
//!     let reference = SecretRef::environment("MATTRAX_TOKEN");
//!     let secret = reference.load("token", Path::new("."), &Environment).await?;
//!
//!     let _token: &str = secret.expose();
//!     Ok(())
//! }
//! ```

mod config;
mod error;
mod file;
mod secret;

pub use config::{Config, Org, Resolved, ResolvedOrg, Support};
pub use error::Error;
pub use file::{FileRef, ValidatedFile};
pub use secret::{Environment, SecretRef, SecretSource, SecretStore, SecretString};
