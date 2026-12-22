#![allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]

mod support;

use std::path::Path;
use std::sync::Arc;

use mttx_client::transfer::download_file;
use mttx_client::{Context, Files, Mode};
use mttx_domain::Sha256;
use mttx_egress::ReqwestEgress;
use mttx_testkit::{FakeHttp, FakeResponse, StatusCode};
use support::{FixedEntropy, MemoryFiles, clock_at};

#[allow(deprecated)]
fn context(files: Arc<MemoryFiles>) -> Context {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Context {
        clock: clock_at(0),
        entropy: Arc::new(FixedEntropy(7)),
        egress: Arc::new(ReqwestEgress::new().unwrap()),
        files,
        credentials_path: "/virtual/credentials.json".into(),
        env_token: None,
        github_oidc: None,
    }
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
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let destination = Path::new("/virtual/files/icon.png");

    let sha = Sha256::from_bytes(b"icon bytes");
    download_file(&context(files.clone()), upstream.url(), destination, &sha)
        .await
        .unwrap();
    assert_eq!(files.read(destination).unwrap(), b"icon bytes");
}

#[tokio::test]
async fn download_rejects_content_that_does_not_match_the_hash() {
    // A corrupted or tampered download would otherwise be written to disk and
    // silently become a different asset on the next deployment.
    let upstream = FakeHttp::start().await;
    upstream.enqueue(body(b"tampered"));
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let destination = Path::new("/virtual/files/icon.png");

    let sha = Sha256::from_bytes(b"icon bytes");
    let result = download_file(&context(files.clone()), upstream.url(), destination, &sha).await;
    assert!(result.is_err());
    assert!(files.read(destination).is_err());
}

#[tokio::test]
async fn an_existing_file_with_the_right_hash_is_not_downloaded_again() {
    let upstream = FakeHttp::start().await;
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let destination = Path::new("/virtual/files/icon.png");
    files
        .write(destination, b"icon bytes", Mode::Shared)
        .unwrap();

    let sha = Sha256::from_bytes(b"icon bytes");
    download_file(&context(files.clone()), upstream.url(), destination, &sha)
        .await
        .unwrap();
    assert_eq!(files.read(destination).unwrap(), b"icon bytes");
}
