//! Shared client library for Mattrax applications.
//!
//! This crate owns the HTTP API client, credential storage and the high-level
//! operations that clients such as the CLI and GUI need: authentication,
//! deployment creation and export, asset transfer, secrets and configuration
//! discovery. Terminal or GUI interaction stays in the application.

pub mod auth;
pub mod client;
pub mod config;
pub mod context;
pub mod credentials;
pub mod deployment;
pub mod error;
pub mod files;
pub mod secret;
pub mod transfer;

pub use client::{CLOUD_URL, Client, DeviceAuthorization, DeviceTokenOutcome, normalise_server};
pub use context::{Context, GithubOidc};
pub use credentials::{Credentials, StoredCredential};
pub use error::{ApiError, Error};
pub use files::{Files, Mode};
