#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The access declarations of the routes every harness and `mattrax serve` mount.

use mttx_api_backend::validate_app_access;
use mttx_testkit::TestServer;

#[tokio::test]
async fn mounted_routes_declare_access_control() {
    let server = TestServer::new().await;
    validate_app_access(server.state.clone(), server.authority()).unwrap();
}
