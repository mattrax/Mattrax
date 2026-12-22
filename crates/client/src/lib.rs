//! Shared client library for Mattrax applications.
//!
//! This crate owns the HTTP API client, DPoP keys and credential storage, and
//! the high-level operations that clients such as the CLI need: sign-in,
//! deployment creation and export, asset transfer and secrets. Terminal or GUI
//! interaction stays in the application.

pub mod auth;
pub mod client;
pub mod context;
pub mod credentials;
pub mod deployment;
pub mod dpop;
pub mod error;
pub mod files;
pub mod secret;
pub mod transfer;

pub use client::{
    CLOUD_URL, Client, DeviceAuthorization, DeviceGrant, DeviceTokenOutcome, SessionInfo,
    normalise_server,
};
pub use context::{Context, GithubOidc};
pub use credentials::{Credentials, StoredCredential, StoredKey};
pub use dpop::DpopKey;
pub use error::{ApiError, Error};
pub use files::{Files, Mode};
