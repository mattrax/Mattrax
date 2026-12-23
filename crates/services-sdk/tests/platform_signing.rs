//! Platform attestation and the signed tenant-link calls, against a local HTTP server.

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
use mttx_services_sdk::attestation::{AttestedFields, attest, attestation_message};
use mttx_services_sdk::signing::{body_sha256, canonical_request, verify_ml_dsa_65};
use mttx_services_sdk::{ErrorCode, SignedClient, SignedError, SigningKey, Transport, types};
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

#[test]
fn attestation_signs_the_domain_and_every_completion_field() {
    let platform = key(7);
    let fields = AttestedFields {
        code: "code-1",
        origin: "https://manage.mattrax.app",
        tenant_id: "01HZTENANT",
        public_key: "cHVibGljLWtleQ==",
    };
    let attestation = attest(&platform, fields, &FixedEntropy).unwrap();
    assert_eq!(attestation.key_id, platform.fingerprint());

    let signature = URL_SAFE_NO_PAD.decode(&attestation.signature).unwrap();
    let message = attestation_message(fields);
    assert_eq!(
        message,
        "MATTRAX-PLATFORM-ATTEST-V1\ncode-1\nhttps://manage.mattrax.app\n01HZTENANT\ncHVibGljLWtleQ=="
    );
    verify_ml_dsa_65(&platform.public_key_raw(), message.as_bytes(), &signature).unwrap();

    let tampered = AttestedFields {
        origin: "https://other.example",
        ..fields
    };
    assert!(
        verify_ml_dsa_65(
            &platform.public_key_raw(),
            attestation_message(tampered).as_bytes(),
            &signature
        )
        .is_err()
    );
}

#[tokio::test]
async fn complete_is_signed_by_the_new_key_with_its_fingerprint() {
    let (url, handle) = one_response(
        "200 OK",
        r#"{"link_id":"tl_0123456789abcdef","organization_id":"org_1","hosted":false,"approver":{"user_id":"usr_1","email":"a@example.com"}}"#,
        "",
    )
    .await;
    let link_key = key(3);
    let client = SignedClient::for_new_key(&url, link_key.clone(), None, transport());
    let body = types::CompleteBody {
        attestation: None,
        code: "code-1".to_owned(),
        origin: "http://127.0.0.1".to_owned(),
        public_key: link_key.public_key_base64(),
        tenant_id: "01HZTENANT".to_owned(),
    };
    let response = client.complete(&body).await.unwrap();
    assert_eq!(response.link_id, "tl_0123456789abcdef");
    assert!(!response.hosted);

    let captured = handle.await.unwrap();
    assert_eq!(captured.method, "POST");
    assert_eq!(captured.target, "/services/api/v1/tenant-links/complete");
    assert_eq!(captured.headers["x-mattrax-key-id"], link_key.fingerprint());
    let canonical = canonical_request(
        "POST",
        &captured.target,
        &captured.headers["x-mattrax-timestamp"],
        &captured.headers["x-mattrax-request-id"],
        &body_sha256(&captured.body),
        &link_key.fingerprint(),
    );
    let signature = captured.headers["authorization"]
        .strip_prefix("Mattrax-Signature ml-dsa-65=")
        .unwrap();
    let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
    verify_ml_dsa_65(&link_key.public_key_raw(), canonical.as_bytes(), &signature).unwrap();
}

#[tokio::test]
async fn payment_required_carries_the_billing_url() {
    let (url, handle) = one_response(
        "402 Payment Required",
        r#"{"code":"billing_required","message":"billing is lapsed","billing_url":"https://mattrax.app/services/billing"}"#,
        "",
    )
    .await;
    let client = SignedClient::for_link(&url, key(4), "tl_0123456789abcdef", None, transport());
    let error = client
        .sign_apns_csr(&types::SignApnsBody {
            csr: "MIIB".to_owned(),
        })
        .await
        .unwrap_err();
    assert!(error.is_payment_required());
    assert_eq!(error.code(), Some(&ErrorCode::BillingRequired));
    assert_eq!(
        error.billing_url(),
        Some("https://mattrax.app/services/billing")
    );
    let captured = handle.await.unwrap();
    assert_eq!(
        captured.target,
        "/services/api/v1/tenant-links/me/apns/sign"
    );
    assert_eq!(captured.headers["x-mattrax-key-id"], "tl_0123456789abcdef");
    assert!(matches!(error, SignedError::Api { .. }));
}

#[tokio::test]
async fn unlink_deletes_the_link_and_accepts_an_empty_response() {
    let (url, handle) = one_response("204 No Content", "", "").await;
    let client = SignedClient::for_link(&url, key(5), "tl_0123456789abcdef", None, transport());
    client.unlink().await.unwrap();
    let captured = handle.await.unwrap();
    assert_eq!(captured.method, "DELETE");
    assert_eq!(captured.target, "/services/api/v1/tenant-links/me");
}
