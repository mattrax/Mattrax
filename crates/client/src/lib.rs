//! Shared client library for Mattrax applications.
//!
//! This crate owns the HTTP API client, DPoP keys and credential storage, and
//! the high-level operations that clients such as the CLI need: sign-in,
//! the Mattrax account, choosing a credential for a tenant, setup secrets,
//! deployment creation and export, asset transfer and secrets. Terminal or GUI
//! interaction stays in the application.

pub mod account;
pub mod auth;
pub mod client;
pub mod context;
pub mod credentials;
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
pub mod tenants;
pub mod transfer;
mod transport;
pub mod wait;

pub use auth::{
    AccountSignOut, SignOut, SignedOut, Stored, parse_duration, sign_out, sign_out_account,
    store_account, store_sign_in,
};
pub use client::{CLOUD_URL, Client, DeviceGrant, DeviceTokenOutcome, Session, normalise_server};
pub use context::{Context, GithubOidc};
pub use credentials::{Credentials, StoredAccount, StoredCredential, StoredKey};
pub use deployment::ApproveDeploymentError;
pub use dpop::{DpopKey, KeyProtection, KeyStore, NewKey, create_key, create_key_with};
pub use error::{ApiError, ApiFailure, CallError, Error};
pub use files::{Files, Mode};
pub use wait::Polled;
