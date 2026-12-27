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
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test fixtures read the wall clock and OS randomness, and spawn fake servers"
)]

mod admin;
mod android;
mod apple;
mod auth;
mod cloud;
mod creator;
mod dpop;
mod fake_http;
mod oidc;
mod response;
mod saml;
mod server;
mod storage;
mod util;
mod web;

pub use admin::{config_json, file_ref, secret_ref};
pub use android::{
    AndroidDevice, DeviceKey, EnrollmentStart, MdmRequest, MdmResponse, android_config,
    android_domain, android_policy, camera_policy,
};
pub use apple::{
    APPLE_TOPIC, ApnsIdentity, AppleCommand, AppleDevice, AppleDeviceIdentity, AppleTenant,
    CHECKIN_CONTENT_TYPE, EnrollmentProfile, MDM_PATH, ProfileService, RESULT_CONTENT_TYPE,
    ScepClient, ScepReply, fake_apple_device_ca, mdm_signature, plist_xml, pstr,
};
pub use auth::{Browser, Credential};
pub use cloud::{CloudSocket, FakeCloud};
pub use creator::{GRANT_TYPE, TestSetupSecret, sign_es256};
pub use dpop::DpopKey;
pub use fake_http::{FakeHttp, FakeResponse, RecordedRequest};
pub use oidc::{CLIENT_SECRET, GithubActions, GithubJob, OidcIssuer, sign_test_token, test_jwks};
pub use response::TestResponseExt;
pub use ruse::test::{TestRequest, TestResponse};
pub use saml::{IDP_ENTITY_ID, IDP_SSO_URL, SamlIdp, SamlPost};
pub use server::{PUBLIC_URL, TestServer, TestServerBuilder, TestTenant, unique_email};
pub use storage::RefusingPuts;
pub use util::{TestClock, TestDir, eventually, minimal_config, new_id, new_ulid, now, test_rng};
pub use web::{DNS_URL, FakeWeb};

pub use http::{Method, StatusCode};
