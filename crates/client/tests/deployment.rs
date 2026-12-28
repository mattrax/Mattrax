#![allow(
    clippy::unwrap_used,
    clippy::disallowed_types,
    reason = "tests fail loudly when their setup is wrong; the scripted server keeps its requests in memory"
)]

mod support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use mttx_client::deployment::create;
use mttx_client::{Client, Context, Error, Files, Mode};
use mttx_config::{AssetFile, AssetPath, Resolved};
use mttx_domain::{Deployment, DeploymentId, Sha256, TenantId, Timestamp};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use serde_json::{Value, json};
use support::{FixedEntropy, MemoryFiles, clock_at};

const SERVER: &str = "https://mattrax.test";
const UPLOAD_URL: &str = "https://storage.test/file";
const BYTES: &[u8] = b"an icon the configuration references";
const ASSET: &str = "/virtual/icon.png";
const TENANT: &str = "tnt_01K00000000000000000000000";

/// A server that answers the deployment routes from a script: each commit answers the next
/// queued reply, and refreshing a draft offers the file again. It counts what it was asked.
struct Scripted {
    commits: Mutex<Vec<(StatusCode, Value)>>,
    requests: Mutex<Vec<(Method, String)>>,
    deployment: DeploymentId,
    uploaded: AtomicUsize,
}

impl Scripted {
    fn new(commits: Vec<(StatusCode, Value)>) -> Arc<Self> {
        Arc::new(Self {
            commits: Mutex::new(commits),
            requests: Mutex::new(Vec::new()),
            deployment: DeploymentId::parse(format!("dpl_01K{}", "0".repeat(23))).unwrap(),
            uploaded: AtomicUsize::new(0),
        })
    }

    fn count(&self, method: Method, suffix: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(seen, path)| *seen == method && path.ends_with(suffix))
            .count()
    }

    fn upload(&self) -> Value {
        json!({
            "kind": "single",
            "sha256": serde_json::to_value(Sha256::from_bytes(BYTES)).unwrap(),
            "url": UPLOAD_URL,
            "headers": {},
            "expires_at": serde_json::to_value(Timestamp::from_unix_timestamp(0).unwrap()).unwrap(),
        })
    }

    fn respond(&self, method: &Method, path: &str) -> (StatusCode, Value) {
        let id = self.deployment.to_string();
        let draft = |uploads: Vec<Value>| json!({ "id": id, "existing": [], "uploads": uploads });
        match (method.as_str(), path) {
            ("GET", p) if p.ends_with("/secrets") => (StatusCode::OK, json!({ "items": [] })),
            ("POST", p) if p.ends_with("/deployments") => (StatusCode::CREATED, draft(Vec::new())),
            ("POST", p) if p.ends_with(&format!("/{id}/uploads")) => {
                (StatusCode::OK, draft(vec![self.upload()]))
            }
            ("POST", p) if p.ends_with(&format!("/{id}/commit")) => {
                let mut commits = self.commits.lock().unwrap();
                assert!(
                    !commits.is_empty(),
                    "the client committed more often than scripted"
                );
                commits.remove(0)
            }
            _ => panic!("unexpected {method} {path}"),
        }
    }
}

impl Egress for Scripted {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let method = request.method.clone();
        if request.url.as_str() == UPLOAD_URL && method == Method::PUT {
            self.uploaded.fetch_add(1, Ordering::SeqCst);
            return Box::pin(async {
                Ok(Response {
                    status: StatusCode::OK,
                    headers: HeaderMap::new(),
                    body: Bytes::new(),
                })
            });
        }
        let path = request.url.path().to_owned();
        self.requests
            .lock()
            .unwrap()
            .push((method.clone(), path.clone()));
        let (status, body) = self.respond(&method, &path);
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        Box::pin(async move {
            Ok(Response {
                status,
                headers,
                body: Bytes::from(body.to_string()),
            })
        })
    }
}

fn missing() -> (StatusCode, Value) {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        json!({ "code": "missing-files", "issues": [] }),
    )
}

fn committed(id: &DeploymentId) -> (StatusCode, Value) {
    (
        StatusCode::OK,
        json!({
            "id": id.to_string(),
            "state": "pending",
            "base": null,
            "message": null,
            "created_at": serde_json::to_value(Timestamp::from_unix_timestamp(0).unwrap()).unwrap(),
            "created_by": { "provider": "mattrax", "subject": "test" },
            "activations": [],
            "warnings": [],
        }),
    )
}

/// A configuration that references one file, which lives at `ASSET` on this machine.
fn resolved() -> Resolved {
    Resolved {
        config: serde_json::from_value(json!({
            "tenant": { "id": TENANT, "name": "Acme", "access": [] }
        }))
        .unwrap(),
        policy_paths: Vec::new(),
        secret_refs: Vec::new(),
        asset_paths: vec![AssetPath {
            path: PathBuf::from(ASSET),
            file: AssetFile {
                sha256: Sha256::from_bytes(BYTES),
                size: BYTES.len() as u64,
                name: "icon.png".to_owned(),
            },
        }],
        definition_specs: Vec::new(),
        sources: Vec::new(),
        warnings: Vec::new(),
    }
}

/// Runs `create` against a server whose commits answer `commits`.
async fn create_against(server: &Arc<Scripted>) -> Result<Deployment, Error> {
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    files
        .write(&PathBuf::from(ASSET), BYTES, Mode::Shared)
        .unwrap();
    let egress: Arc<dyn Egress> = server.clone();
    let context = Context {
        clock: clock_at(0),
        entropy: Arc::new(FixedEntropy(7)),
        egress,
        files,
        credentials_path: "/virtual/credentials.json".into(),
        oidc_token: Some("token".to_owned()),
        github_oidc: None,
        services_url: None,
    };
    let mut client = Client::new(SERVER, context);
    let tenant = TenantId::parse(TENANT).unwrap();
    create(&mut client, &tenant, &resolved(), None, 1).await
}

#[tokio::test]
async fn a_commit_that_misses_its_files_refreshes_and_converges_within_three_commits() {
    let server = Scripted::new(Vec::new());
    *server.commits.lock().unwrap() = vec![missing(), missing(), committed(&server.deployment)];
    let deployment = create_against(&server)
        .await
        .expect("the third commit succeeds");

    assert_eq!(deployment.id, server.deployment);
    assert_eq!(server.count(Method::POST, "/commit"), 3);
    assert_eq!(server.count(Method::POST, "/uploads"), 2);
    assert_eq!(server.uploaded.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn gives_up_once_three_commits_have_missed_their_files() {
    let server = Scripted::new(vec![missing(), missing(), missing()]);
    assert!(create_against(&server).await.is_err());

    assert_eq!(server.count(Method::POST, "/commit"), 3);
    assert_eq!(server.count(Method::POST, "/uploads"), 2);
}
