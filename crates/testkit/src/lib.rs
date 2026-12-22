//! Shared fixtures for Mattrax integration tests.
//!
//! Tests should read like a description of the behaviour they check, so the
//! setup they all need lives here:
//!
//! ```ignore
//! let server = TestServer::new().await;
//! let tenant = server.tenant().await;
//! let devices = server
//!     .get(format!("/api/v1/tenants/{}/devices", tenant.id))
//!     .bearer(&tenant.token)
//!     .send()
//!     .await
//!     .assert_status(StatusCode::OK)
//!     .json::<serde_json::Value>();
//! ```
//!
//! Everything a test creates gets unique identifiers and its own temporary
//! directory, so tests can run in parallel.

#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]

mod admin;
mod android;
mod apple;
mod auth;
mod fake_http;
mod github;
mod response;
mod server;
mod util;

pub use admin::{config_json, file_ref, secret_ref};
pub use android::{
    AndroidDevice, DeviceKey, EnrollmentStart, MdmRequest, MdmResponse, android_config,
    android_domain, android_policy, camera_policy, pkce_challenge,
};
pub use apple::{
    APPLE_TOPIC, ApnsIdentity, AppleCommand, AppleDevice, AppleDeviceIdentity, AppleTenant,
    CHECKIN_CONTENT_TYPE, EnrollmentProfile, MDM_PATH, ProfileService, RESULT_CONTENT_TYPE,
    ScepClient, ScepReply, fake_apple_device_ca, mdm_signature, plist_xml, pstr,
};
pub use auth::{
    AuthorizedCode, Browser, IssuedTokens, OAuthClient, Pkce, authorize_path, query_param,
};
pub use fake_http::{FakeHttp, FakeResponse, RecordedRequest};
pub use github::{GithubActions, GithubJob};
pub use response::TestResponseExt;
pub use ruse::test::{TestRequest, TestResponse};
pub use server::{CapturedMail, MailBox, TestServer, TestServerBuilder, TestTenant, unique_email};
pub use util::{TestDir, all_scopes, eventually, minimal_config};

pub use http::{Method, StatusCode};
