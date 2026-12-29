#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use http::StatusCode;
use mttx_api_backend::identity::sessions;
use mttx_api_backend::identity::sign_in;
use mttx_api_backend::identity::sign_in::Origin;
use mttx_testkit::{PUBLIC_URL, TestResponseExt, TestServer, unique_email};
use serde_json::json;

async fn cookie_session(server: &TestServer, email: &str) -> String {
    let claims = json!({ "sub": email, "email": email, "email_verified": true });
    let identity = sign_in::identity_from_claims(&server.mattrax_identity(), email, &claims);
    sessions::create(
        &server.state.env(),
        &sign_in::SignIn {
            identity,
            origin: Origin::Mattrax,
            idp_refresh_token: None,
        },
        None,
    )
    .await
    .expect("session")
}

#[tokio::test]
async fn cookie_requests_that_change_state_must_come_from_the_servers_origin() {
    let server = TestServer::builder().build().await;
    let alice = unique_email("alice");
    let secret = cookie_session(&server, alice.as_str()).await;
    let cookie = format!("__Host-mattrax_session={secret}");

    server
        .get("/api/v1/auth/session")
        .header("cookie", &cookie)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .delete("/api/v1/auth/session")
        .header("cookie", &cookie)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");
    server
        .delete("/api/v1/auth/session")
        .header("cookie", &cookie)
        .header("origin", "https://evil.example")
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");
    server
        .get("/api/v1/auth/session")
        .header("cookie", &cookie)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .delete("/api/v1/auth/session")
        .header("cookie", &cookie)
        .header("origin", PUBLIC_URL)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server
        .get("/api/v1/auth/session")
        .header("cookie", &cookie)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-revoked");
}

#[tokio::test]
async fn dpop_requests_need_no_origin_because_no_browser_sends_them() {
    let server = TestServer::builder().build().await;
    let owner = server.tenant().await;
    server
        .delete_as("/api/v1/auth/session", &owner.token)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn sign_in_starts_and_handoff_decisions_need_the_origin_even_with_a_cookie() {
    let server = TestServer::builder().build().await;
    let alice = unique_email("alice");
    let secret = cookie_session(&server, alice.as_str()).await;
    let cookie = format!("__Host-mattrax_session={secret}");
    let start = json!({ "provider": "mattrax", "return_to": "/" });

    server
        .post("/internal/auth/sso/start")
        .json(&start)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");
    server
        .post("/internal/auth/sso/start")
        .header("cookie", &cookie)
        .header("origin", "https://evil.example")
        .json(&start)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");
    server
        .post("/internal/handoffs/anything/confirm")
        .header("cookie", &cookie)
        .json(json!({ "user_code": "ABCD" }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");
}

#[tokio::test]
async fn form_posted_sign_in_starts_need_the_origin_too() {
    let server = TestServer::builder().build().await;
    let fields = [("provider", "mattrax"), ("return_to", "/")];
    server
        .post("/internal/auth/sso/start")
        .form(&fields)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");
    server
        .post("/internal/auth/sso/start")
        .header("origin", "https://evil.example")
        .form(&fields)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");
    server
        .post("/internal/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .header("content-type", "text/plain")
        .body("provider=server&return_to=/")
        .send()
        .await
        .assert_status(StatusCode::UNSUPPORTED_MEDIA_TYPE);
}
