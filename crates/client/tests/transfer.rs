#![allow(
    clippy::unwrap_used,
    clippy::disallowed_types,
    reason = "tests fail loudly when their setup is wrong; the canned egress keeps its requests in memory"
)]

mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use http::header::ETAG;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_api::CreateFileUploadsResponse;
use mttx_client::transfer::{FileDownload, download_file, download_files, upload_assets};
use mttx_client::{Client, Context, Error, Files, Mode};
use mttx_config::{AssetFile, AssetPath};
use mttx_domain::{
    FileInfo, MultipartUpload, PartUpload, Sha256, TenantId, Timestamp, UploadTarget,
};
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

fn context(files: Arc<MemoryFiles>, egress: Arc<dyn Egress>) -> Context {
    Context {
        clock: clock_at(0),
        entropy: Arc::new(FixedEntropy(7)),
        egress,
        files,
        credentials_path: "/virtual/credentials.json".into(),
        oidc_token: Some("token".to_owned()),
        github_oidc: None,
        services_url: None,
    }
}

const URL: &str = "https://upstream.example/icon.png";

/// Serves each URL its body, and answers any other URL with 404.
#[derive(Default)]
struct ByUrl(Mutex<BTreeMap<String, Vec<u8>>>);

impl Egress for ByUrl {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let found = self
            .0
            .lock()
            .unwrap()
            .get(&request.url.to_string())
            .cloned();
        Box::pin(async move {
            let (status, body) = match found {
                Some(body) => (StatusCode::OK, body),
                None => (StatusCode::NOT_FOUND, Vec::new()),
            };
            Ok(Response {
                status,
                headers: HeaderMap::new(),
                body: body.into(),
            })
        })
    }
}

fn file_download(name: &str, body: &[u8]) -> FileDownload {
    FileDownload {
        url: format!("https://files.example/{name}"),
        destination: Path::new("/virtual/files").join(name),
        sha256: Sha256::from_bytes(body),
    }
}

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

/// Answers each request with `answer`.
struct Scripted<F>(F);

impl<F: Fn(&Request) -> Response + Send + Sync + 'static> Egress for Scripted<F> {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let response = (self.0)(&request);
        Box::pin(async move { Ok(response) })
    }
}

const TENANT: &str = "tnt_01J0000000000000000000000Z";
const UPLOAD_ID: &str = "up";
const CONTENT: &[u8] = b"abcdef";

fn reply(status: StatusCode, headers: HeaderMap, body: Vec<u8>) -> Response {
    Response {
        status,
        headers,
        body: body.into(),
    }
}

fn presigned(part_number: u32) -> PartUpload {
    PartUpload {
        part_number,
        url: format!("https://upstream.example/part/{part_number}"),
        headers: Default::default(),
        expires_at: Timestamp::from_unix_timestamp(0).unwrap(),
    }
}

/// The API answers a two-part upload of `CONTENT`; part 1 is answered from
/// `part_one` (500 once it runs out) and part 2 always succeeds.
fn answer(
    request: &Request,
    part_one: &[u16],
    part_one_puts: &AtomicUsize,
    aborted: &AtomicBool,
) -> Response {
    let path = request.url.path();
    let sha256 = Sha256::from_bytes(CONTENT);
    match request.method {
        Method::PUT if path == "/part/1" => {
            let attempt = part_one_puts.fetch_add(1, Ordering::SeqCst);
            let status =
                StatusCode::from_u16(part_one.get(attempt).copied().unwrap_or(500)).unwrap();
            let mut headers = HeaderMap::new();
            headers.insert(ETAG, HeaderValue::from_static("\"e1\""));
            reply(status, headers, b"part one failed".to_vec())
        }
        Method::PUT if path == "/part/2" => {
            let mut headers = HeaderMap::new();
            headers.insert(ETAG, HeaderValue::from_static("\"e2\""));
            reply(StatusCode::OK, headers, Vec::new())
        }
        Method::POST if path.ends_with("/complete") => reply(
            StatusCode::OK,
            HeaderMap::new(),
            serde_json::to_vec(&FileInfo { sha256, size: 6 }).unwrap(),
        ),
        Method::POST => reply(
            StatusCode::OK,
            HeaderMap::new(),
            serde_json::to_vec(&CreateFileUploadsResponse {
                uploads: vec![UploadTarget::Multipart(MultipartUpload {
                    sha256,
                    size: 6,
                    upload_id: UPLOAD_ID.to_owned(),
                    part_size: 3,
                    part_count: 2,
                    parts: vec![presigned(1), presigned(2)],
                    expires_at: Timestamp::from_unix_timestamp(0).unwrap(),
                })],
            })
            .unwrap(),
        ),
        Method::DELETE => {
            aborted.store(true, Ordering::SeqCst);
            reply(StatusCode::NO_CONTENT, HeaderMap::new(), Vec::new())
        }
        _ => reply(StatusCode::NOT_FOUND, HeaderMap::new(), Vec::new()),
    }
}

struct Upload {
    result: Result<(), Error>,
    part_one_puts: usize,
    aborted: bool,
}

async fn upload_with_part_one(part_one: Vec<u16>) -> Upload {
    let part_one_puts = Arc::new(AtomicUsize::new(0));
    let aborted = Arc::new(AtomicBool::new(false));
    let egress = Arc::new(Scripted({
        let part_one_puts = part_one_puts.clone();
        let aborted = aborted.clone();
        move |request: &Request| answer(request, &part_one, &part_one_puts, &aborted)
    }));
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let path = Path::new("/virtual/files/big.bin");
    files.write(path, CONTENT, Mode::Shared).unwrap();
    let asset = AssetPath {
        path: path.to_path_buf(),
        file: AssetFile {
            sha256: Sha256::from_bytes(CONTENT),
            size: 6,
            name: "big.bin".to_owned(),
        },
    };
    let tenant = TenantId::parse(TENANT).unwrap();
    let mut client = Client::new("https://mdm.example", context(files, egress));
    let result = upload_assets(&mut client, &tenant, &[asset], 1).await;
    Upload {
        result,
        part_one_puts: part_one_puts.load(Ordering::SeqCst),
        aborted: aborted.load(Ordering::SeqCst),
    }
}

#[tokio::test(start_paused = true)]
async fn a_part_that_fails_with_a_server_error_is_retried_and_the_upload_completes() {
    let upload = upload_with_part_one(vec![500, 200]).await;

    assert!(upload.result.is_ok());
    assert_eq!(upload.part_one_puts, 2);
    assert!(!upload.aborted);
}

#[tear_pbt::test]
fn a_part_is_put_at_most_three_times_and_the_upload_completes_only_when_an_attempt_within_budget_succeeds(
    outcomes: Vec<u8>,
) {
    const STATUSES: [u16; 4] = [200, 500, 503, 404];
    let part_one: Vec<u16> = outcomes
        .iter()
        .map(|outcome| STATUSES[usize::from(*outcome) % STATUSES.len()])
        .collect();
    let attempts: Vec<u16> = (0..3)
        .map(|index| part_one.get(index).copied().unwrap_or(500))
        .collect();
    let first_final = attempts
        .iter()
        .position(|status| !(500..600).contains(status));
    let expected_puts = first_final.map_or(3, |index| index + 1);
    let expected_ok = first_final.is_some_and(|index| attempts[index] / 100 == 2);

    let upload = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(upload_with_part_one(part_one));

    assert_eq!(upload.part_one_puts, expected_puts);
    assert_eq!(upload.result.is_ok(), expected_ok);
    assert_eq!(upload.aborted, !expected_ok);
}

#[tokio::test]
async fn every_file_is_downloaded_to_its_destination_across_several_jobs() {
    let bodies: Vec<(String, Vec<u8>)> = (0..5)
        .map(|index| {
            (
                format!("file-{index}.bin"),
                format!("body {index}").into_bytes(),
            )
        })
        .collect();
    let egress = Arc::new(ByUrl::default());
    for (name, body) in &bodies {
        egress
            .0
            .lock()
            .unwrap()
            .insert(format!("https://files.example/{name}"), body.clone());
    }
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let downloads = bodies
        .iter()
        .map(|(name, body)| file_download(name, body))
        .collect();

    download_files(&context(files.clone(), egress), 2, downloads)
        .await
        .unwrap();

    for (name, body) in &bodies {
        let destination = Path::new("/virtual/files").join(name);
        assert_eq!(files.read(&destination).unwrap(), *body);
    }
}

#[tokio::test]
async fn a_failed_download_is_reported_after_the_others_finish() {
    let egress = Arc::new(ByUrl::default());
    egress.0.lock().unwrap().insert(
        "https://files.example/good.bin".to_owned(),
        b"good".to_vec(),
    );
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    let downloads = vec![
        file_download("missing.bin", b"missing"),
        file_download("good.bin", b"good"),
    ];

    let result = download_files(&context(files.clone(), egress), 2, downloads).await;

    assert!(result.is_err());
    assert_eq!(
        files.read(Path::new("/virtual/files/good.bin")).unwrap(),
        b"good"
    );
}
