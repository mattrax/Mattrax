#![allow(clippy::unwrap_used)]

use mttx_client::transfer::download_file;
use mttx_domain::Sha256;
use mttx_testkit::{FakeHttp, FakeResponse, StatusCode, TestDir};

#[allow(deprecated)]
fn http() -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::new()
}

fn body(bytes: &'static [u8]) -> FakeResponse {
    let mut response = FakeResponse::status(StatusCode::OK);
    response.body = bytes.into();
    response
}

#[tokio::test]
async fn download_writes_content_that_matches_the_hash() {
    let upstream = FakeHttp::start().await;
    upstream.enqueue(body(b"icon bytes"));
    let dir = TestDir::new("download");
    let destination = dir.join("files/icon.png");

    let sha = Sha256::from_bytes(b"icon bytes");
    download_file(&http(), upstream.url(), &destination, &sha)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), b"icon bytes");
}

#[tokio::test]
async fn download_rejects_content_that_does_not_match_the_hash() {
    // A corrupted or tampered download would otherwise be written to disk and
    // silently become a different asset on the next deployment.
    let upstream = FakeHttp::start().await;
    upstream.enqueue(body(b"tampered"));
    let dir = TestDir::new("download");
    let destination = dir.join("icon.png");

    let sha = Sha256::from_bytes(b"icon bytes");
    let result = download_file(&http(), upstream.url(), &destination, &sha).await;
    assert!(result.is_err());
    assert!(!destination.exists());
}

#[tokio::test]
async fn download_skips_files_that_are_already_up_to_date() {
    let upstream = FakeHttp::start().await;
    let dir = TestDir::new("download");
    let destination = dir.join("icon.png");
    std::fs::write(&destination, b"icon bytes").unwrap();

    let sha = Sha256::from_bytes(b"icon bytes");
    download_file(&http(), upstream.url(), &destination, &sha)
        .await
        .unwrap();
    assert!(upstream.requests().is_empty());
}

#[tokio::test]
async fn download_reports_upstream_errors_without_writing() {
    let upstream = FakeHttp::start().await;
    upstream.enqueue(FakeResponse::status(StatusCode::FORBIDDEN));
    let dir = TestDir::new("download");
    let destination = dir.join("icon.png");

    let sha = Sha256::from_bytes(b"icon bytes");
    let result = download_file(&http(), upstream.url(), &destination, &sha).await;
    assert!(result.unwrap_err().to_string().contains("403"));
    assert!(!destination.exists());
}
