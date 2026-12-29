#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Signed blob URLs and the tokens that authorise them, through deployments.

use std::sync::{Arc, Mutex};

use mttx_api_backend::deploy::blob_token::{self, Token};
use mttx_domain::{Clock, DeploymentId, FileInfo, Sha256, TenantId, Timestamp};
use mttx_testkit::{
    PUBLIC_URL, StatusCode, TestResponseExt as _, TestServer, TestTenant, file_ref, minimal_config,
    new_id, now, unique_email,
};
use serde_json::{Value, json};

struct ManualClock(Mutex<Timestamp>);

impl ManualClock {
    fn advance_seconds(&self, seconds: i64) {
        let mut current = self.0.lock().unwrap();
        *current = current.add_seconds(seconds);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().unwrap()
    }
}

async fn server_with_clock() -> (TestServer, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock(Mutex::new(now())));
    let server = TestServer::builder().clock(clock.clone()).build().await;
    (server, clock)
}

fn info(bytes: &[u8]) -> FileInfo {
    FileInfo {
        sha256: Sha256::from_bytes(bytes),
        size: bytes.len() as u64,
    }
}

fn blob_path(url: &str) -> String {
    url.strip_prefix(PUBLIC_URL)
        .unwrap_or_else(|| panic!("unexpected URL {url}"))
        .to_owned()
}

/// The owner's minimal configuration, with `tenant.icon` referencing `file`.
fn config_with_file(tenant: &TestTenant, file: &FileInfo) -> Value {
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    config["tenant"]["icon"] = file_ref(file);
    config
}

/// Creates a draft of `config` and returns its response body: its ID and uploads.
async fn draft(server: &TestServer, tenant: &TestTenant, config: &Value) -> Value {
    server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &tenant.token,
        )
        .json(json!({ "config": config }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()
}

fn id_of(draft: &Value) -> DeploymentId {
    serde_json::from_value(draft["id"].clone()).unwrap()
}

#[tokio::test]
async fn uploaded_bytes_must_match_the_size_and_hash_they_were_started_with() {
    let (server, _clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let bytes = b"hello mattRAX".to_vec();
    let expected = info(&bytes);

    let wrong_size = FileInfo {
        sha256: expected.sha256.clone(),
        size: expected.size + 1,
    };
    let wrong = draft(&server, &tenant, &config_with_file(&tenant, &wrong_size)).await;
    let url = blob_path(wrong["uploads"][0]["url"].as_str().unwrap());
    server
        .put(&url)
        .body(bytes.clone())
        .send()
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);

    let right = draft(&server, &tenant, &config_with_file(&tenant, &expected)).await;
    assert_eq!(right["uploads"][0]["kind"], "single");
    let url = blob_path(right["uploads"][0]["url"].as_str().unwrap());
    server
        .put(&url)
        .body(b"wrong bytes".to_vec())
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "hash-mismatch");
    server
        .put(&url)
        .body(bytes.clone())
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);

    let id = id_of(&right);
    let committed = server
        .post_as(
            format!("/api/v1/tenants/{}/deployments/{id}/commit", tenant.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(committed["id"], right["id"]);
    let download = server.download_url(&tenant, &id, &expected.sha256).await;
    let downloaded = server
        .get(download)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(downloaded.body.as_ref(), bytes.as_slice());
}

#[tokio::test]
async fn blob_tokens_for_an_unknown_tenant_are_not_found() {
    let server = TestServer::new().await;
    let ghost = new_id::<TenantId>();
    let bytes = b"ghost bytes".to_vec();
    let sha = Sha256::from_bytes(&bytes);
    let exp = server.state.now().add_minutes(15).unix_timestamp();
    let get = blob_token::sign(
        &server.state.secrets.crypto,
        &Token::Get {
            tenant: ghost.clone(),
            sha256: sha.clone(),
            exp,
        },
    )
    .unwrap();
    let put = blob_token::sign(
        &server.state.secrets.crypto,
        &Token::Put {
            tenant: ghost.clone(),
            sha256: sha.clone(),
            size: bytes.len() as u64,
            exp,
        },
    )
    .unwrap();
    let part = blob_token::sign(
        &server.state.secrets.crypto,
        &Token::Part {
            tenant: ghost,
            sha256: sha,
            size: bytes.len() as u64,
            upload_id: "upl_ghost".to_owned(),
            part_number: 1,
            part_size: bytes.len() as u64,
            exp,
        },
    )
    .unwrap();

    server
        .get(format!("/internal/blobs/{get}"))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    server
        .put(format!("/internal/blobs/{put}"))
        .body(bytes.clone())
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    server
        .put(format!("/internal/blobs/{part}"))
        .body(bytes)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
}

#[tokio::test]
async fn download_tokens_expire_after_fifteen_minutes_and_upload_tokens_after_an_hour() {
    let (server, clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let stored = server.stage_file(&tenant, b"stored");
    let deployment = server
        .create_deployment(&tenant, &config_with_file(&tenant, &stored))
        .await;
    let download = server
        .download_url(&tenant, &deployment.id, &stored.sha256)
        .await;
    let pending = draft(
        &server,
        &tenant,
        &config_with_file(&tenant, &info(b"pending")),
    )
    .await;
    let upload = blob_path(pending["uploads"][0]["url"].as_str().unwrap());
    let stale = draft(
        &server,
        &tenant,
        &config_with_file(&tenant, &info(b"stale")),
    )
    .await;
    let stale_upload = blob_path(stale["uploads"][0]["url"].as_str().unwrap());

    clock.advance_seconds(16 * 60);
    let expired = server
        .get(&download)
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert!(expired.text().contains("the token has expired"));
    server
        .put(&upload)
        .body(b"pending".to_vec())
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);

    clock.advance_seconds(45 * 60);
    let expired = server
        .put(&stale_upload)
        .body(b"stale".to_vec())
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert!(expired.text().contains("the token has expired"));
}

#[tokio::test]
async fn strangers_cannot_use_a_tenants_deployment_routes() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stranger = server.session_for(&unique_email("stranger")).await;
    let deployment = server
        .create_deployment(
            &tenant,
            &serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap(),
        )
        .await;

    server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &stranger,
        )
        .json(json!({ "config": serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap() }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/downloads",
                tenant.id, deployment.id
            ),
            &stranger,
        )
        .json(json!({ "sha256": [] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
}
