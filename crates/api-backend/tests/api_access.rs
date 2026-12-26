#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use http::{Method, StatusCode};
use mttx_api_backend::access::Origin;
use mttx_api_backend::sessions;
use mttx_domain::{Clock, TenantId, Timestamp};
use mttx_testkit::{
    PUBLIC_URL, TestResponseExt, TestServer, TestSetupSecret, minimal_config, new_id, unique_email,
};
use serde_json::{Value, json};

struct TestClock(Mutex<i64>);

impl TestClock {
    fn start() -> Arc<Self> {
        Arc::new(Self(Mutex::new(mttx_testkit::now().unix_timestamp())))
    }

    fn advance(&self, seconds: i64) {
        *self.0.lock().unwrap() += seconds;
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_timestamp(*self.0.lock().unwrap()).unwrap()
    }
}

async fn cookie_session(server: &TestServer, email: &str) -> String {
    let claims = json!({ "sub": email, "email": email, "email_verified": true });
    let identity = sessions::identity_from_claims(&server.mattrax_identity(), email, &claims);
    sessions::create(&server.state, &identity, &Origin::Mattrax, None, None)
        .await
        .expect("session")
}

fn fill_path(template: &str, tenant: &TenantId) -> String {
    template
        .split('/')
        .map(|segment| match segment {
            ":tenant" => tenant.to_string(),
            other if other.starts_with(':') => "missing".to_owned(),
            other => other.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[tokio::test]
async fn routes_for_removed_features_are_not_served() {
    let server = TestServer::builder().build().await;
    for (method, path) in [
        (Method::GET, "/api/v1/me"),
        (Method::GET, "/auth/sso/providers?email=alice@acme.example"),
        (Method::GET, "/auth/sso/okta/start"),
        (Method::POST, "/auth/email/code"),
        (Method::POST, "/auth/passkey/register/start"),
        (Method::GET, "/oauth/authorize"),
        (Method::POST, "/oauth/register"),
        (Method::POST, "/oauth/revoke"),
        (Method::GET, "/auth/requests/ABCD-EFGH"),
    ] {
        server
            .request(method.clone(), path)
            .send()
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn every_non_public_route_refuses_requests_without_a_credential() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let protected: Vec<_> = server
        .router
        .endpoints()
        .iter()
        .filter(|endpoint| endpoint.path().starts_with("/api/v1/"))
        .filter(|endpoint| !endpoint.middleware().any(|name| name.ends_with("::Public")))
        .collect();
    assert!(
        protected.len() >= 25,
        "found {} protected routes",
        protected.len()
    );

    for endpoint in protected {
        let method: Method = endpoint.method().as_str().parse().unwrap();
        let path = fill_path(endpoint.path(), &tenant.id);
        let response = server.request(method.clone(), path.clone()).send().await;
        assert_eq!(
            response.status,
            StatusCode::UNAUTHORIZED,
            "{method} {path}: {}",
            response.text()
        );
        assert!(
            response.header("www-authenticate").is_some(),
            "{method} {path} has no challenge"
        );
    }
}

#[tokio::test]
async fn bearer_tokens_are_refused_where_only_sessions_or_token_providers_can_answer() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let session = server.session_for(&alice).await;
    let devices = format!("/api/v1/tenants/{}/devices", tenant.id);

    let unsigned = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ4IiwiaXNzIjoiaHR0cHM6Ly9pZHAudGVzdCJ9.c2ln";
    server
        .get("/auth/session")
        .bearer(unsigned)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    server
        .get(devices.clone())
        .bearer(unsigned)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");

    server
        .get(devices)
        .bearer(&session.secret)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
}

#[tokio::test]
async fn tenant_lifecycle_enforces_deletion_restore_and_ownership() {
    let clock = TestClock::start();
    let creator = TestSetupSecret::generate();
    let server = TestServer::builder()
        .tenant_creators(creator.creators_value())
        .clock(clock.clone())
        .build()
        .await;
    let alice = unique_email("alice");
    let bob = unique_email("bob");
    let alice_session = server.session_for(&alice).await;
    let bob_session = server.session_for(&bob).await;

    let mut tenants = Vec::new();
    for index in 0..5 {
        let tenant_id = new_id::<TenantId>();
        let created = server
            .post("/api/v1/tenants")
            .json(json!({
                "tenant_id": tenant_id,
                "name": format!("Tenant {index}"),
                "setup_secret": creator.secret(),
                "config": minimal_config(&tenant_id, &alice),
            }))
            .send()
            .await
            .assert_status(StatusCode::CREATED)
            .json_value();
        tenants.push(
            created["tenant"]["id"]
                .as_str()
                .expect("tenant id")
                .to_owned(),
        );
    }

    let deleted = tenants[0].clone();
    let body = server
        .delete_as(format!("/api/v1/tenants/{deleted}"), &alice_session)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(body["deleted_at"], json!(clock.now().to_string()));
    assert_eq!(
        body["restore_by"],
        json!(clock.now().add_days(30).to_string())
    );

    let active = server
        .get_as("/api/v1/tenants", &alice_session)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(active["items"].as_array().unwrap().len(), 4);
    assert!(
        active["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["tenant"]["id"] != json!(deleted))
    );
    let deleted_list = server
        .get_as("/api/v1/tenants?deleted=true", &alice_session)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(deleted_list["items"].as_array().unwrap().len(), 1);
    assert!(
        deleted_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["tenant"]["id"] == json!(deleted)
                && entry["tenant"]["deleted_at"].is_string())
    );

    server
        .get_as(format!("/api/v1/tenants/{deleted}"), &bob_session)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    server
        .post_as(format!("/api/v1/tenants/{deleted}/restore"), &bob_session)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");

    let restored = server
        .post_as(format!("/api/v1/tenants/{deleted}/restore"), &alice_session)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(restored["deleted_at"], Value::Null);
    server
        .post_as(format!("/api/v1/tenants/{deleted}/restore"), &alice_session)
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "not-deleted");

    let missing = new_id::<TenantId>();
    server
        .delete_as(format!("/api/v1/tenants/{missing}"), &alice_session)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    server
        .get_as("/api/v1/tenants/not-a-tenant", &alice_session)
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-tenant");

    let expiring = tenants[1].clone();
    server
        .delete_as(format!("/api/v1/tenants/{expiring}"), &alice_session)
        .send()
        .await
        .assert_status(StatusCode::OK);
    clock.advance(30 * 24 * 60 * 60 + 1);
    let cookie = cookie_session(&server, alice.as_str()).await;
    server
        .post(format!("/api/v1/tenants/{expiring}/restore"))
        .header("cookie", format!("__Host-mattrax_session={cookie}"))
        .header("origin", PUBLIC_URL)
        .send()
        .await
        .assert_error(StatusCode::GONE, "tenant-expired");
}
