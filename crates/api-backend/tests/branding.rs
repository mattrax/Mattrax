#![allow(clippy::unwrap_used)]
//! The tenant branding that public sign-in and enrollment pages show: its
//! name, icon and support contact, from the active deployment.

use mttx_testkit::{
    PUBLIC_URL, StatusCode, TestServer, TestTenant, config_json, file_ref, secret_ref,
};
use serde_json::{Value, json};

/// Bytes that start with a PNG signature.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nlogo";

/// Public pages' branding: the sign-in providers for `tenant` and its enrollment info.
async fn public_branding(server: &TestServer, tenant: &TestTenant) -> (Value, Value) {
    let providers = server
        .get(format!("/api/v1/auth/providers?tenant={}", tenant.id))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let enrollment = server
        .get(format!("/api/v1/enrollments/{}", tenant.id))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    (providers["tenant"].clone(), enrollment["tenant"].clone())
}

#[tokio::test]
async fn branding_shows_the_icon_and_support_contact_without_signing_in() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let icon = server.upload_file(&tenant, PNG).await;
    let email = server
        .create_secret_version(&tenant, "support-email", "help@acme.example")
        .await;
    let mut config = config_json(&tenant);
    config["tenant"]["icon"] = file_ref(&icon);
    config["tenant"]["support"] = json!({
        "name": "IT Help Desk",
        "email": secret_ref(&email.name, email.version.get()),
    });
    server.deploy(&tenant, &config).await;

    let (sign_in, enrollment) = public_branding(&server, &tenant).await;
    assert_eq!(sign_in["name"], "Acme");
    assert_eq!(enrollment["name"], "Acme");
    assert_eq!(sign_in, enrollment);
    assert_eq!(
        sign_in["support"],
        json!({ "name": "IT Help Desk", "email": "help@acme.example" })
    );

    let icon_url = sign_in["icon_url"].as_str().expect("icon url");
    let path = icon_url
        .strip_prefix(PUBLIC_URL)
        .expect("icon url on this server");
    let download = server.get(path).send().await.assert_status(StatusCode::OK);
    assert_eq!(download.body.as_ref(), PNG);
}

#[tokio::test]
async fn branding_leaves_out_what_the_deployment_does_not_set() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server.deploy(&tenant, &config_json(&tenant)).await;

    let (sign_in, enrollment) = public_branding(&server, &tenant).await;
    for branding in [&sign_in, &enrollment] {
        assert_eq!(branding["name"], "Acme");
        assert_eq!(branding["icon_url"], Value::Null);
        assert_eq!(branding["support"], Value::Null);
    }
}

#[tokio::test]
async fn sign_in_without_a_tenant_has_no_branding() {
    let server = TestServer::new().await;
    let providers = server
        .get("/api/v1/auth/providers")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(providers["tenant"], Value::Null);
}
