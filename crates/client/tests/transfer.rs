#![allow(
    clippy::unwrap_used,
    clippy::disallowed_types,
    reason = "tests fail loudly when their setup is wrong; the canned egress keeps its requests in memory"
)]

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex};

use http::{HeaderMap, StatusCode};
use mttx_client::transfer::download_file;
use mttx_client::{Context, Files, Mode};
use mttx_domain::Sha256;
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use support::{FixedEntropy, MemoryFiles, clock_at};

/// Answers each request with the next queued body, and counts the requests.
#[derive(Default)]
struct Canned {
    bodies: Mutex<Vec<Vec<u8>>>,
    requests: Mutex<usize>,
}

impl Canned {
    fn enqueue(&self, body: &[u8]) {
        self.bodies.lock().unwrap().push(body.to_vec());
    }

    fn requests(&self) -> usize {
        *self.requests.lock().unwrap()
    }
}

impl Egress for Canned {
    fn send(&self, _policy: Policy, _request: Request) -> SendFuture<'_> {
        *self.requests.lock().unwrap() += 1;
        let body = {
            let mut bodies = self.bodies.lock().unwrap();
            if bodies.is_empty() {
                Vec::new()
            } else {
                bodies.remove(0)
            }
        };
        Box::pin(async move {
            Ok(Response {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: body.into(),
            })
        })
    }
}

fn context(files: Arc<MemoryFiles>, egress: Arc<Canned>) -> Context {
    Context {
        clock: clock_at(0),
        entropy: Arc::new(FixedEntropy(7)),
        egress,
        files,
        credentials_path: "/virtual/credentials.json".into(),
        oidc_token: None,
        github_oidc: None,
        services_url: None,
    }
}

const URL: &str = "https://upstream.example/icon.png";

#[tokio::test]
async fn download_writes_content_that_matches_the_hash() {
    let egress = Arc::new(Canned::default());
    egress.enqueue(b"icon bytes");
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let destination = Path::new("/virtual/files/icon.png");

    let sha = Sha256::from_bytes(b"icon bytes");
    download_file(
        &context(files.clone(), egress.clone()),
        URL,
        destination,
        &sha,
    )
    .await
    .unwrap();

    assert_eq!(files.read(destination).unwrap(), b"icon bytes");
}

#[tokio::test]
async fn download_rejects_content_that_does_not_match_the_hash() {
    // A corrupted or tampered download would otherwise be written to disk and
    // silently become a different asset on the next deployment.
    let egress = Arc::new(Canned::default());
    egress.enqueue(b"tampered");
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let destination = Path::new("/virtual/files/icon.png");

    let sha = Sha256::from_bytes(b"icon bytes");
    let result = download_file(&context(files.clone(), egress), URL, destination, &sha).await;

    assert!(result.is_err());
    assert!(files.read(destination).is_err());
}

#[tokio::test]
async fn an_existing_file_with_the_right_hash_is_not_downloaded_again() {
    let egress = Arc::new(Canned::default());
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let destination = Path::new("/virtual/files/icon.png");
    files
        .write(destination, b"icon bytes", Mode::Shared)
        .unwrap();

    let sha = Sha256::from_bytes(b"icon bytes");
    download_file(
        &context(files.clone(), egress.clone()),
        URL,
        destination,
        &sha,
    )
    .await
    .unwrap();

    assert_eq!(egress.requests(), 0);
    assert_eq!(files.read(destination).unwrap(), b"icon bytes");
}
