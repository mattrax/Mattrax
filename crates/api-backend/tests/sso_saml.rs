#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use http::StatusCode;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Clock, Email, TenantId, Timestamp};
use mttx_testkit::{PUBLIC_URL, SamlIdp, TestResponse, TestResponseExt, TestServer, unique_email};
use saml::SpDescriptor;
use serde_json::json;

const SIGNIN_COOKIE: &str = "__Host-mattrax_signin";
const SESSION_COOKIE: &str = "__Host-mattrax_session";
const ACS: &str = "/api/v1/auth/sso/acs";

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

fn set_cookie(response: &TestResponse, name: &str) -> Option<String> {
    response
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .find(|value| value.starts_with(&format!("{name}=")))
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap()
                .split_once('=')
                .unwrap()
                .1
                .to_owned()
        })
}

async fn service_provider(server: &TestServer) -> SpDescriptor {
    let xml = server
        .get("/api/v1/auth/sso/metadata")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .text();
    SpDescriptor::from_metadata_xml(xml.as_bytes()).expect("service provider metadata")
}

fn saml_provider(id: &str, metadata: &str, max_session_age: Option<&str>) -> serde_json::Value {
    let mut provider = json!({ "id": id, "name": "Acme SAML", "saml": { "metadata": metadata } });
    if let Some(age) = max_session_age {
        provider["max_session_age"] = json!(age);
    }
    provider
}

fn tenant_config(
    tenant: &TenantId,
    owner: &Email,
    providers: serde_json::Value,
    access: serde_json::Value,
) -> ResolvedConfig {
    let mut entries =
        vec![json!({ "provider": "server", "email": owner.as_str(), "role": "administrator" })];
    entries.extend(access.as_array().cloned().unwrap_or_default());
    serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "providers": providers,
            "roles": { "helpdesk": ["devices:read"] },
            "access": entries,
        },
    }))
    .expect("configuration")
}

/// Starts a sign-in through `provider` of `tenant`, has `idp` answer it for `email`, and posts the answer to the ACS.
async fn sign_in(
    server: &TestServer,
    idp: &SamlIdp,
    tenant: &TenantId,
    provider: &str,
    email: &str,
) -> TestResponse {
    let started = server
        .post("/api/v1/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": format!("{tenant}/{provider}"), "tenant": tenant, "return_to": "/" }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let binding = set_cookie(&started, SIGNIN_COOKIE).expect("binding cookie");
    let redirect = url::Url::parse(started.header("location").unwrap()).unwrap();
    let sp = service_provider(server).await;
    let answer = idp.answer(&sp, &redirect, email);
    server
        .post(ACS)
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .form(&[
            ("SAMLResponse", answer.response.as_str()),
            ("RelayState", answer.relay_state.as_str()),
        ])
        .send()
        .await
}

fn session(response: &TestResponse) -> String {
    set_cookie(response, SESSION_COOKIE).expect("session cookie")
}

fn with_valid_until(metadata: &str, valid_until: &str) -> String {
    let at = metadata
        .find("EntityDescriptor")
        .expect("entity descriptor")
        + "EntityDescriptor".len();
    let mut out = metadata.to_owned();
    out.insert_str(at, &format!(" validUntil=\"{valid_until}\""));
    out
}

fn without_declaration(metadata: &str) -> &str {
    if metadata.starts_with("<?xml") {
        metadata
            .split_once("?>")
            .map(|(_, rest)| rest.trim_start())
            .unwrap_or(metadata)
    } else {
        metadata
    }
}

#[tokio::test]
async fn saml_sign_in_grants_the_roles_the_identity_holds() {
    let server = TestServer::builder().build().await;
    let idp = SamlIdp::start();
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let config = tenant_config(
        &tenant.id,
        &tenant.owner,
        json!([saml_provider("acme-saml", &idp.metadata_xml(), None)]),
        json!([{ "provider": "acme-saml", "email": alice.as_str(), "role": "helpdesk" }]),
    );
    server.activate_config(&tenant.id, &config).await;

    let finished = sign_in(&server, &idp, &tenant.id, "acme-saml", alice.as_str()).await;
    finished.assert_status(StatusCode::SEE_OTHER);
    let cookie = format!("{SESSION_COOKIE}={}", session(&finished));
    let devices = format!("/api/v1/tenants/{}/devices", tenant.id);
    server
        .get(devices)
        .header("cookie", &cookie)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get(format!("/api/v1/tenants/{}/deployments", tenant.id))
        .header("cookie", &cookie)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
}

#[tokio::test]
async fn a_saml_response_must_finish_in_the_browser_that_started_it_and_is_accepted_once() {
    let server = TestServer::builder().build().await;
    let idp = SamlIdp::start();
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let config = tenant_config(
        &tenant.id,
        &tenant.owner,
        json!([saml_provider("acme-saml", &idp.metadata_xml(), None)]),
        json!([{ "provider": "acme-saml", "email": alice.as_str(), "role": "helpdesk" }]),
    );
    server.activate_config(&tenant.id, &config).await;

    let started = server
        .post("/api/v1/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": format!("{}/acme-saml", tenant.id), "tenant": tenant.id, "return_to": "/" }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let binding = set_cookie(&started, SIGNIN_COOKIE).expect("binding cookie");
    let redirect = url::Url::parse(started.header("location").unwrap()).unwrap();
    let answer = idp.answer(&service_provider(&server).await, &redirect, alice.as_str());
    let form = [
        ("SAMLResponse", answer.response.as_str()),
        ("RelayState", answer.relay_state.as_str()),
    ];

    server
        .post(ACS)
        .form(&form)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "sign-in-binding");

    let first = server
        .post(ACS)
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .form(&form)
        .send()
        .await;
    first.assert_status(StatusCode::SEE_OTHER);
    server
        .post(ACS)
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .form(&form)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "saml-rejected");
}

#[tokio::test]
async fn unsolicited_saml_responses_are_refused() {
    let server = TestServer::builder().build().await;
    server
        .post(ACS)
        .form(&[("SAMLResponse", "PHNhbWw+"), ("RelayState", "not-a-state")])
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-state");
    server
        .post(ACS)
        .form(&[("SAMLResponse", "PHNhbWw+")])
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-response");
}

#[tokio::test]
async fn a_saml_identity_outside_the_tenants_grants_is_refused() {
    let server = TestServer::builder().build().await;
    let idp = SamlIdp::start();
    let tenant = server.tenant().await;
    let config = tenant_config(
        &tenant.id,
        &tenant.owner,
        json!([saml_provider("acme-saml", &idp.metadata_xml(), None)]),
        json!([]),
    );
    server.activate_config(&tenant.id, &config).await;
    let stranger = unique_email("stranger");
    sign_in(&server, &idp, &tenant.id, "acme-saml", stranger.as_str())
        .await
        .assert_error(StatusCode::FORBIDDEN, "not-granted");
}

#[tokio::test]
async fn the_same_saml_identity_is_accepted_by_every_tenant_that_declares_it() {
    let server = TestServer::builder().build().await;
    let idp = SamlIdp::start();
    let metadata = idp.metadata_xml();
    let alice = unique_email("alice");
    let first = server.tenant_named("First").await;
    let second = server.tenant_named("Second").await;
    for tenant in [&first, &second] {
        let config = tenant_config(
            &tenant.id,
            &tenant.owner,
            json!([saml_provider("acme-saml", &metadata, None)]),
            json!([{ "provider": "acme-saml", "email": alice.as_str(), "role": "helpdesk" }]),
        );
        server.activate_config(&tenant.id, &config).await;
    }

    let finished = sign_in(&server, &idp, &first.id, "acme-saml", alice.as_str()).await;
    finished.assert_status(StatusCode::SEE_OTHER);
    let cookie = format!("{SESSION_COOKIE}={}", session(&finished));
    server
        .get(format!("/api/v1/tenants/{}/devices", second.id))
        .header("cookie", cookie)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn a_saml_session_lasts_its_tenants_provider_max_session_age() {
    let clock = TestClock::start();
    let server = TestServer::builder().clock(clock.clone()).build().await;
    let idp = SamlIdp::start();
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let config = tenant_config(
        &tenant.id,
        &tenant.owner,
        json!([saml_provider("acme-saml", &idp.metadata_xml(), Some("1h"))]),
        json!([{ "provider": "acme-saml", "email": alice.as_str(), "role": "helpdesk" }]),
    );
    server.activate_config(&tenant.id, &config).await;
    let finished = sign_in(&server, &idp, &tenant.id, "acme-saml", alice.as_str()).await;
    finished.assert_status(StatusCode::SEE_OTHER);
    let cookie = format!("{SESSION_COOKIE}={}", session(&finished));
    let devices = format!("/api/v1/tenants/{}/devices", tenant.id);

    clock.advance(3600);
    server
        .get(devices.clone())
        .header("cookie", &cookie)
        .send()
        .await
        .assert_status(StatusCode::OK);
    clock.advance(1);
    server
        .get(devices)
        .header("cookie", &cookie)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired");
}

#[tokio::test]
async fn metadata_past_its_valid_until_or_in_an_aggregate_is_refused() {
    let server = TestServer::builder().build().await;
    let idp = SamlIdp::start();
    let metadata = idp.metadata_xml();
    let tenant = server.tenant().await;

    let stale = with_valid_until(&metadata, "2001-01-01T00:00:00Z");
    let stale_config = tenant_config(
        &tenant.id,
        &tenant.owner,
        json!([saml_provider("stale", &stale, None)]),
        json!([]),
    );
    assert!(
        server
            .state
            .compile_access(&stale_config, &Default::default())
            .is_err(),
        "expired metadata was accepted"
    );

    let body = without_declaration(&metadata);
    let aggregate = format!(
        "<EntitiesDescriptor xmlns=\"urn:oasis:names:tc:SAML:2.0:metadata\">{body}{body}</EntitiesDescriptor>"
    );
    let aggregate_config = tenant_config(
        &tenant.id,
        &tenant.owner,
        json!([saml_provider("aggregate", &aggregate, None)]),
        json!([]),
    );
    assert!(
        server
            .state
            .compile_access(&aggregate_config, &Default::default())
            .is_err(),
        "an aggregate was accepted"
    );
}

#[tokio::test]
async fn the_acs_the_identity_provider_posts_to_is_served_by_this_server() {
    let server = TestServer::builder().build().await;
    let idp = SamlIdp::start();
    let tenant = server.tenant().await;
    let config = tenant_config(
        &tenant.id,
        &tenant.owner,
        json!([saml_provider("acme-saml", &idp.metadata_xml(), None)]),
        json!([]),
    );
    server.activate_config(&tenant.id, &config).await;
    let started = server
        .post("/api/v1/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": format!("{}/acme-saml", tenant.id), "tenant": tenant.id, "return_to": "/" }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let redirect = url::Url::parse(started.header("location").unwrap()).unwrap();
    let answer = idp.answer(
        &service_provider(&server).await,
        &redirect,
        tenant.owner.as_str(),
    );
    let action = url::Url::parse(&answer.action).unwrap();
    let response = server.post(action.path().to_owned()).send().await;
    assert_ne!(
        response.status,
        StatusCode::NOT_FOUND,
        "{} isn't routed; the identity provider would post to a dead URL",
        action.path()
    );
}
