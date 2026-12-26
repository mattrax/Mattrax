#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Windows MDM discovery: `Discovery.svc` answers probes, and a `DiscoverRequest` gets a
//! SOAP fault naming the tenant that resolved, or none.

use mttx_testkit::{StatusCode, TestResponse, TestServer, TestTenant, minimal_config};
use serde_json::json;

const PATH: &str = "/EnrollmentServer/Discovery.svc";
const TEMPLATE: &str = "https://{tenant}.manage.mattrax.test";
const MESSAGE_ID: &str = "urn:uuid:748132ec-a575-4329-b01b-6171a9cf8478";
const SOAP: &str = "application/soap+xml; charset=utf-8";
const RECEIVER_REASON: &str = "Windows enrollment isn't available on this Mattrax server yet.";
const SENDER_REASON: &str = "No Mattrax tenant enrolls devices for this domain.";

async fn server() -> TestServer {
    TestServer::builder()
        .fake_oidc()
        .management_url(TEMPLATE)
        .trusted_domains(&["acme.example"])
        .build()
        .await
}

/// A DiscoverRequest for `email`, shaped like Windows sends it.
fn discover(email: &str) -> String {
    format!(
        r#"<?xml version="1.0"?>
<s:Envelope xmlns:a="http://www.w3.org/2005/08/addressing" xmlns:s="http://www.w3.org/2003/05/soap-envelope">
  <s:Header>
    <a:Action s:mustUnderstand="1">http://schemas.microsoft.com/windows/management/2012/01/enrollment/IDiscoveryService/Discover</a:Action>
    <a:MessageID>{MESSAGE_ID}</a:MessageID>
    <a:ReplyTo><a:Address>http://www.w3.org/2005/08/addressing/anonymous</a:Address></a:ReplyTo>
  </s:Header>
  <s:Body>
    <Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment/">
      <request xmlns:i="http://www.w3.org/2001/XMLSchema-instance">
        <EmailAddress>{email}</EmailAddress>
        <RequestVersion>3.0</RequestVersion>
        <DeviceType>WindowsPhone</DeviceType>
      </request>
    </Discover>
  </s:Body>
</s:Envelope>"#
    )
}

async fn post(server: &TestServer, host: Option<&str>, body: impl Into<String>) -> TestResponse {
    let mut request = server.post(PATH);
    if let Some(host) = host {
        request = request.header("host", host);
    }
    request.body(body.into()).send().await
}

/// Deploy a configuration that claims `domain` for `tenant`.
async fn claim(server: &TestServer, tenant: &TestTenant, domain: &str) {
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    config["tenant"]["domain"] = json!(domain);
    server.deploy(tenant, &config).await;
}

fn assert_soap(response: &TestResponse, status: StatusCode) {
    assert_eq!(response.status, status);
    assert_eq!(response.header("content-type"), Some(SOAP));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let length: usize = response
        .header("content-length")
        .expect("explicit content length")
        .parse()
        .unwrap();
    assert_eq!(length, response.text().len());
}

#[tokio::test]
async fn a_probe_gets_an_empty_html_page() {
    let server = server().await;
    let response = server.get(PATH).send().await.assert_status(StatusCode::OK);
    assert_eq!(response.header("content-type"), Some("text/html"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert!(response.text().is_empty());
}

#[tokio::test]
async fn the_enterprise_enrollment_host_of_a_tenant_domain_resolves_the_tenant() {
    let server = server().await;
    let tenant = server.tenant().await;
    claim(&server, &tenant, "acme.example").await;

    let response = post(
        &server,
        Some("enterpriseenrollment.acme.example"),
        discover("user@acme.example"),
    )
    .await;
    assert_soap(&response, StatusCode::INTERNAL_SERVER_ERROR);
    let body = response.text();
    assert!(body.contains("<s:Value>s:Receiver</s:Value>"), "{body}");
    assert!(body.contains(RECEIVER_REASON), "{body}");
    assert!(
        body.contains(&format!("<a:RelatesTo>{MESSAGE_ID}</a:RelatesTo>")),
        "{body}"
    );
    assert!(body.contains(
        "<a:Action s:mustUnderstand=\"1\">http://www.w3.org/2005/08/addressing/soap/fault</a:Action>"
    ));
}

#[tokio::test]
async fn the_public_host_resolves_the_tenant_by_email_domain() {
    let server = server().await;
    let tenant = server.tenant().await;
    claim(&server, &tenant, "acme.example").await;

    let response = post(&server, None, discover("User@ACME.example")).await;
    assert_soap(&response, StatusCode::INTERNAL_SERVER_ERROR);
    let body = response.text();
    assert!(body.contains("<s:Value>s:Receiver</s:Value>"), "{body}");
    assert!(body.contains(RECEIVER_REASON), "{body}");
}

#[tokio::test]
async fn an_unknown_domain_gets_a_sender_fault() {
    let server = server().await;
    let tenant = server.tenant().await;
    claim(&server, &tenant, "acme.example").await;

    let response = post(&server, None, discover("user@globex.example")).await;
    assert_soap(&response, StatusCode::INTERNAL_SERVER_ERROR);
    let body = response.text();
    assert!(body.contains("<s:Value>s:Sender</s:Value>"), "{body}");
    assert!(body.contains(SENDER_REASON), "{body}");
}

#[tokio::test]
async fn a_body_that_is_not_a_discover_request_is_refused() {
    let server = server().await;
    let response = post(&server, None, "not xml at all").await;
    assert_soap(&response, StatusCode::BAD_REQUEST);
    let body = response.text();
    assert!(body.contains("<s:Value>s:Sender</s:Value>"), "{body}");
    assert!(
        body.contains("The discovery request isn't a valid DiscoverRequest."),
        "{body}"
    );
    assert!(!body.contains("RelatesTo"), "{body}");
}

#[tokio::test]
async fn a_body_over_64_kib_is_refused() {
    let server = server().await;
    let padding = "x".repeat(64 * 1024);
    let body = discover("user@acme.example").replace(
        "<RequestVersion>",
        &format!("<Padding>{padding}</Padding><RequestVersion>"),
    );
    let response = post(&server, None, body).await;
    response.assert_status(StatusCode::PAYLOAD_TOO_LARGE);
}
