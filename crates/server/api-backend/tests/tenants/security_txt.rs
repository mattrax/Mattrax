#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The server publishes its security contact per RFC 9116.

use mttx_api_backend::app::SECURITY_TXT;
use mttx_testkit::{StatusCode, TestServer};

#[tokio::test]
async fn security_txt_points_at_the_shared_policy_and_contact() {
    let server = TestServer::new().await;
    let response = server
        .get("/.well-known/security.txt")
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(
        response.header("content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(response.text(), SECURITY_TXT);
    assert!(SECURITY_TXT.contains("Contact: mailto:security@mattrax.app"));
    assert!(SECURITY_TXT.contains("Policy: https://mattrax.app/legal/security"));
    assert!(SECURITY_TXT.contains("Canonical: https://mattrax.app/.well-known/security.txt"));
}
