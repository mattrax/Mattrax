//! Shared client library for Mattrax applications.
//!
//! This crate owns the HTTP API client, DPoP keys and credential storage, and
//! the high-level operations that clients such as the CLI need: sign-in,
//! the Mattrax account, choosing a credential for a tenant, setup secrets,
//! deployment creation and export, asset transfer and secrets. Terminal or GUI
//! interaction stays in the application.

pub mod account;
pub mod auth;
pub mod config;
pub mod error;
pub mod host;
pub mod init;
pub mod machines;
pub mod remote;
pub mod select;
pub mod setup_secret;
pub mod signin;
pub mod tenants;

pub use config::{definitions, deployment, secret};
pub use host::{context, credentials, dpop, files};
pub use remote::{audit, client, services, sse, transfer};

pub use auth::{Stored, sign_out, sign_out_account};
pub use error::{CallError, Error};
pub use host::context::{Context, GithubOidc};
pub use host::credentials::{Credentials, StoredAccount, StoredCredential, StoredKey};
pub use host::dpop::{
    DpopKey, HardwareProtection, KeyProtection, KeyStore, create_key, create_key_with,
};
pub use host::files::{Files, Mode};
pub use mttx_config_schema::ProviderIdentity;
pub use remote::audit::AuditStream;
pub use remote::client::{CLOUD_URL, Client};
pub use remote::transport::normalise_server;
