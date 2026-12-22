//! Platform-key signing headers, canonical string and generated Cloud methods.

#![allow(clippy::unwrap_used, reason = "test code")]
#![allow(
    clippy::disallowed_methods,
    reason = "the test server runs beside the client on the test runtime"
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_domain::{Clock, Entropy, Timestamp};
use mttx_egress::ReqwestEgress;
use mttx_services_sdk::signing::{body_sha256, canonical_request, verify_ml_dsa_65};
use mttx_services_sdk::{SignedClient, SigningKey, Transport, types};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_timestamp(1_800_000_000).unwrap()
    }
}

struct FixedEntropy;

impl Entropy for FixedEntropy {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(0x5a);
    }
}

#[allow(deprecated, reason = "the workspace uses the ring TLS provider")]
fn transport() -> Transport {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Transport {
        clock: Arc::new(FixedClock),
        entropy: Arc::new(FixedEntropy),
        egress: Arc::new(ReqwestEgress::new().unwrap()),
    }
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32]).unwrap()
}

struct Captured {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

async fn one_response(
    status: &'static str,
    response_body: &'static str,
    extra_headers: &'static str,
) -> (String, tokio::task::JoinHandle<Captured>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = Vec::new();
        let mut read = [0u8; 4096];
        let header_end = loop {
            let n = socket.read(&mut read).await.unwrap();
            assert!(n > 0);
            buffer.extend_from_slice(&read[..n]);
            if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break index + 4;
            }
        };
        let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
        let mut lines = head.lines();
        let mut request_line = lines.next().unwrap().split_whitespace();
        let method = request_line.next().unwrap().to_owned();
        let target = request_line.next().unwrap().to_owned();
        let mut headers = BTreeMap::new();
        let mut content_length = 0usize;
        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_owned();
            if name == "content-length" {
                content_length = value.parse().unwrap();
            }
            headers.insert(name, value);
        }
        while buffer.len() < header_end + content_length {
            let n = socket.read(&mut read).await.unwrap();
            assert!(n > 0);
            buffer.extend_from_slice(&read[..n]);
        }
        let body = buffer[header_end..header_end + content_length].to_vec();
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{extra_headers}connection: close\r\n\r\n{response_body}",
            response_body.len(),
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
        Captured {
            method,
            target,
            headers,
            body,
        }
    });
    (url, handle)
}

#[tokio::test]
async fn platform_client_signs_cloud_methods_with_platform_key_id() {
    let key = key(1);
    let body = types::ReportHostedUsageRequest {
        period_start: 1_800_000_000,
        active_devices: 7,
    };
    let (url, server) = one_response(
        "200 OK",
        r#"{"period_start":1800000000,"period_end":1802592000}"#,
        "mattrax-billing-status: active\r\n",
    )
    .await;
    let client = SignedClient::for_platform(
        &url,
        key.clone(),
        "platform:1",
        Some("1.2.3".to_owned()),
        transport(),
    );
    let response = client
        .report_hosted_usage("tl_example", Some("req_fixed"), &body)
        .await
        .unwrap();
    assert_eq!(response.billing_status.as_deref(), Some("active"));
    assert_eq!(response.value.period_start, 1_800_000_000);
    assert_eq!(response.value.period_end, 1_802_592_000);
    let request = server.await.unwrap();

    assert_eq!(request.method, "PUT");
    assert_eq!(
        request.target,
        "/services/api/v1/internal/cloud/tenants/tl_example/usage"
    );
    assert_eq!(
        request.headers.get("x-mattrax-key-id").map(String::as_str),
        Some("platform:1")
    );
    assert_eq!(
        request
            .headers
            .get("x-mattrax-request-id")
            .map(String::as_str),
        Some("req_fixed")
    );
    assert_eq!(
        request
            .headers
            .get("x-mattrax-server-version")
            .map(String::as_str),
        Some("1.2.3")
    );
    let timestamp = request.headers.get("x-mattrax-timestamp").unwrap();
    let authorization = request.headers.get("authorization").unwrap();
    let signature = authorization
        .strip_prefix("Mattrax-Signature ml-dsa-65=")
        .unwrap();
    let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
    assert_eq!(
        body_sha256(&request.body),
        body_sha256(serde_json::to_vec(&body).unwrap().as_slice())
    );
    let canonical = canonical_request(
        "PUT",
        &request.target,
        timestamp,
        "req_fixed",
        &body_sha256(&request.body),
        "platform:1",
    );
    verify_ml_dsa_65(&key.public_key_raw(), canonical.as_bytes(), &signature).unwrap();
}

#[tokio::test]
async fn platform_client_calls_checkout_and_portal_without_bodies() {
    for (method, path, body, check) in [
        (
            "POST",
            "/services/api/v1/internal/cloud/tenants/tl_abc/checkout",
            r#"{"checkout_url":"https://checkout.stripe.test/session"}"#,
            "checkout",
        ),
        (
            "POST",
            "/services/api/v1/internal/cloud/tenants/tl_abc/portal",
            r#"{"url":"https://billing.stripe.test/portal"}"#,
            "portal",
        ),
    ] {
        let key = key(2);
        let (url, server) = one_response("200 OK", body, "mattrax-billing-status: free\r\n").await;
        let client = SignedClient::for_platform(&url, key.clone(), "platform:2", None, transport());
        let (captured, value) = if check == "checkout" {
            let response = client.create_hosted_checkout("tl_abc", None).await.unwrap();
            (server.await.unwrap(), response.value.checkout_url)
        } else {
            let response = client.create_hosted_portal("tl_abc", None).await.unwrap();
            (server.await.unwrap(), response.value.url)
        };
        assert!(!value.is_empty());
        assert_eq!(captured.method, method);
        assert_eq!(captured.target, path);
        assert!(captured.body.is_empty());
        assert_eq!(
            captured.headers.get("x-mattrax-key-id").map(String::as_str),
            Some("platform:2")
        );
        let canonical = canonical_request(
            "POST",
            &captured.target,
            captured.headers.get("x-mattrax-timestamp").unwrap(),
            captured.headers.get("x-mattrax-request-id").unwrap(),
            &body_sha256(&[]),
            "platform:2",
        );
        let signature = captured
            .headers
            .get("authorization")
            .unwrap()
            .strip_prefix("Mattrax-Signature ml-dsa-65=")
            .unwrap();
        let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
        verify_ml_dsa_65(&key.public_key_raw(), canonical.as_bytes(), &signature).unwrap();
    }
}

#[test]
fn pkcs8_base64_roundtrip() {
    let key = key(3);
    let encoded = key.to_pkcs8_base64().unwrap();
    let loaded = SigningKey::from_pkcs8_base64(&encoded).unwrap();
    assert_eq!(loaded.public_key_raw(), key.public_key_raw());
    assert!(SigningKey::from_pkcs8_base64("not base64").is_err());
}
