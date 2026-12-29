//! Shared client library for Mattrax applications.
//!
//! This crate owns the HTTP API client, DPoP keys and credential storage, and
//! the high-level operations that clients such as the CLI need: sign-in,
//! the Mattrax account, choosing a credential for a tenant, setup secrets,
//! deployment creation and export, asset transfer and secrets. Terminal or GUI
//! interaction stays in the application.

pub mod account;
pub mod audit;
pub mod auth;
pub mod client;
pub mod context;
pub mod credentials;
pub mod definitions;
pub mod deployment;
pub mod dpop;
pub mod error;
pub mod files;
pub mod init;
pub mod machines;
pub mod secret;
pub mod select;
pub mod services;
pub mod setup_secret;
pub mod signin;
pub mod sse;
pub mod tenants;
pub mod transfer;
mod transport;

pub use audit::AuditStream;
pub use auth::{Stored, sign_out, sign_out_account};
pub use client::{CLOUD_URL, Client};
pub use context::{Context, GithubOidc};
pub use credentials::{Credentials, StoredAccount, StoredCredential, StoredKey};
pub use dpop::{DpopKey, HardwareProtection, KeyProtection, KeyStore, create_key, create_key_with};
pub use error::{CallError, Error};
pub use files::{Files, Mode};
pub use mttx_config_schema::ProviderIdentity;
pub use transport::normalise_server;
