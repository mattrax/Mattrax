#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use std::net::IpAddr;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, StatusCode};
use mttx_api_backend::identity::sessions;
use mttx_api_backend::identity::sign_in;
use mttx_api_backend::identity::sign_in::Origin;
use mttx_api_backend::identity::sign_in::SignIn;
use mttx_domain::audit::{AuditEvent, AuditFilter, AuditKind, RequestOrigin};
use mttx_domain::{Email, TenantId};
use mttx_egress::{Egress, Policy, Request, ReqwestEgress, Response};
use mttx_testkit::{TestServer, TestSetupSecret, minimal_config, new_id, unique_email};
use serde_json::{Value, json};
use url::Url;

const SESSION_COOKIE: &str = "__Host-mattrax_session";
const FORWARDED_CLIENT: &str = "203.0.113.7";

async fn send(
    server: &TestServer,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Response {
    let url = Url::parse(&format!("{}{path}", server.base_url())).unwrap();
    let mut request = Request::new(method, url);
    for (name, value) in headers {
        request.headers.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    if let Some(body) = body {
        request.headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        request.body = Bytes::from(body.to_string());
    }
    ReqwestEgress::new("mattrax-test")
        .unwrap()
        .send(Policy::Trusted, request)
        .await
        .unwrap()
}

async fn proxied_server(secret: &TestSetupSecret, trusted: Option<&str>) -> TestServer {
    let mut builder = TestServer::builder()
        .listening()
        .tenant_creators(secret.creators_value())
        .client_location_headers("country=CF-IPCountry");
    if let Some(proxies) = trusted {
        builder = builder.trusted_proxies(proxies);
    }
    builder.build().await
}

async fn create_tenant(
    server: &TestServer,
    secret: &TestSetupSecret,
    headers: &[(&str, &str)],
) -> (TenantId, Email) {
    let tenant = new_id::<TenantId>();
    let owner = unique_email("owner");
    let body = json!({
        "tenant_id": tenant,
        "name": "Acme",
        "setup_secret": secret.secret(),
        "config": minimal_config(&tenant, &owner),
    });
    let response = send(server, Method::POST, "/api/v1/tenants", headers, Some(body)).await;
    assert_eq!(response.status, StatusCode::CREATED);
    (tenant, owner)
}

async fn events(server: &TestServer, tenant: &TenantId, kind: AuditKind) -> Vec<AuditEvent> {
    server
        .depot()
        .audit_list(tenant, &AuditFilter::All, None, 500)
        .await
        .expect("audit list")
        .items
        .into_iter()
        .filter(|event| event.data.kind() == kind)
        .collect()
}

fn only_origin(events: Vec<AuditEvent>) -> Option<RequestOrigin> {
    assert_eq!(events.len(), 1);
    events.into_iter().next().unwrap().origin
}

#[tokio::test]
async fn a_tenant_creation_is_recorded_with_the_client_a_trusted_proxy_names_and_its_location() {
    let secret = TestSetupSecret::generate();
    let server = proxied_server(&secret, Some("127.0.0.1")).await;

    let (tenant, _) = create_tenant(
        &server,
        &secret,
        &[
            ("x-forwarded-for", FORWARDED_CLIENT),
            ("cf-ipcountry", "AU"),
        ],
    )
    .await;

    let origin =
        only_origin(events(&server, &tenant, AuditKind::TenantCreated).await).expect("an origin");
    assert_eq!(
        origin.ip.addr(),
        FORWARDED_CLIENT.parse::<IpAddr>().unwrap()
    );
    assert_eq!(
        origin.location.and_then(|location| location.country),
        Some("AU".to_owned())
    );
}

#[tokio::test]
async fn an_untrusted_peer_is_the_client_and_its_forwarding_headers_are_ignored() {
    let secret = TestSetupSecret::generate();
    let server = proxied_server(&secret, None).await;

    let (tenant, _) = create_tenant(
        &server,
        &secret,
        &[
            ("x-forwarded-for", FORWARDED_CLIENT),
            ("cf-ipcountry", "AU"),
        ],
    )
    .await;

    let origin =
        only_origin(events(&server, &tenant, AuditKind::TenantCreated).await).expect("an origin");
    assert_eq!(origin.ip.addr(), "127.0.0.1".parse::<IpAddr>().unwrap());
    assert_eq!(origin.location, None);
}

#[tokio::test]
async fn a_tenant_request_through_a_trusted_proxy_records_the_client_and_its_location() {
    let secret = TestSetupSecret::generate();
    let server = proxied_server(&secret, Some("127.0.0.1")).await;
    let (tenant, owner) = create_tenant(&server, &secret, &[]).await;

    let identity = sign_in::identity_from_claims(
        &server.mattrax_identity(),
        owner.as_str(),
        &json!({ "sub": owner.as_str(), "email": owner.as_str(), "email_verified": true }),
    );
    let session = sessions::create(
        &server.state.env(),
        &SignIn {
            identity,
            origin: Origin::Mattrax,
            idp_refresh_token: None,
        },
        None,
    )
    .await
    .expect("session");
    let cookie = format!("{SESSION_COOKIE}={session}");

    let response = send(
        &server,
        Method::GET,
        &format!("/api/v1/tenants/{tenant}/devices"),
        &[
            ("cookie", cookie.as_str()),
            ("x-forwarded-for", FORWARDED_CLIENT),
            ("cf-ipcountry", "AU"),
        ],
        None,
    )
    .await;
    assert_eq!(response.status, StatusCode::OK);

    let origin =
        only_origin(events(&server, &tenant, AuditKind::AuthSessionUsed).await).expect("an origin");
    assert_eq!(
        origin.ip.addr(),
        FORWARDED_CLIENT.parse::<IpAddr>().unwrap()
    );
    assert_eq!(
        origin.location.and_then(|location| location.country),
        Some("AU".to_owned())
    );
}
