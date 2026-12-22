#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Signed blob URLs, the tokens that authorise them, and multipart upload IDs.

use std::sync::{Arc, Mutex};

use mttx_api_backend::blob_token::{self, BlobOp, BlobPayload, UploadPayload};
use mttx_api_backend::state::file_key;
use mttx_domain::{Clock, FileInfo, Sha256, TenantId, Timestamp};
use mttx_testkit::{
    PUBLIC_URL, StatusCode, TestResponseExt as _, TestServer, TestTenant, new_id, now, unique_email,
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

async fn request_uploads(server: &TestServer, tenant: &TestTenant, files: Value) -> Value {
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/uploads", tenant.id),
            &tenant.token,
        )
        .json(json!({ "files": files }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()
}

fn multipart_token(server: &TestServer, tenant: &TenantId, data: &[u8]) -> String {
    let sha = Sha256::from_bytes(data);
    let payload = UploadPayload {
        kind: "upload".to_owned(),
        tenant: tenant.clone(),
        sha256: sha.clone(),
        size: data.len() as u64,
        upload_id: "upl_test_1".to_owned(),
        key: file_key(tenant, &sha),
        part_size: 5 * 1024 * 1024,
        exp: server.state.now().add_minutes(15).unix_timestamp(),
    };
    blob_token::sign_upload(&server.state.crypto, &payload).expect("sign upload token")
}

#[tokio::test]
async fn uploaded_bytes_must_match_the_size_and_hash_they_were_started_with() {
    let (server, _clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let bytes = b"hello mattRAX".to_vec();
    let sha = Sha256::from_bytes(&bytes);

    let wrong_size = request_uploads(
        &server,
        &tenant,
        json!([{ "sha256": sha.as_hex(), "size": bytes.len() + 1 }]),
    )
    .await;
    let url = blob_path(wrong_size["uploads"][0]["url"].as_str().unwrap());
    server
        .put(&url)
        .body(bytes.clone())
        .send()
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);

    let upload = request_uploads(
        &server,
        &tenant,
        json!([{ "sha256": sha.as_hex(), "size": bytes.len() }]),
    )
    .await;
    assert_eq!(upload["uploads"][0]["kind"], "single");
    let url = blob_path(upload["uploads"][0]["url"].as_str().unwrap());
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

    let download = server.download_url(&tenant, &sha).await;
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
    let token_for = |op: BlobOp| {
        blob_token::sign_blob(
            &server.state.crypto,
            &BlobPayload {
                kind: "blob".to_owned(),
                op,
                tenant: ghost.clone(),
                sha256: sha.clone(),
                size: bytes.len() as u64,
                exp: server.state.now().add_minutes(15).unix_timestamp(),
            },
        )
        .unwrap()
    };

    server
        .get(format!("/api/v1/blobs/{}", token_for(BlobOp::Get)))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    server
        .put(format!("/api/v1/blobs/{}", token_for(BlobOp::Put)))
        .body(bytes)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
}

#[tokio::test]
async fn multipart_upload_ids_must_be_signed_for_this_tenant() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let other = new_id::<TenantId>();
    let data = b"second payload";
    let token = multipart_token(&server, &tenant.id, data);
    let foreign = multipart_token(&server, &other, data);
    let base = format!("/api/v1/tenants/{}/files/uploads", tenant.id);

    server
        .post_as(format!("{base}/{token}/parts"), &tenant.token)
        .json(json!({ "parts": [2] }))
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-part");
    server
        .post_as(format!("{base}/{token}/parts"), &tenant.token)
        .json(json!({ "parts": [0] }))
        .send()
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    server
        .post_as(format!("{base}/{foreign}/parts"), &tenant.token)
        .json(json!({ "parts": [1] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-upload-token");
    server
        .post_as(format!("{base}/{foreign}/complete"), &tenant.token)
        .json(json!({ "parts": [{ "part_number": 1, "etag": "etag" }] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-upload-token");
    server
        .post_as(format!("{base}/not-a-token/complete"), &tenant.token)
        .json(json!({ "parts": [] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-upload-token");
    server
        .delete_as(format!("{base}/{foreign}"), &tenant.token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-upload-token");
    server
        .delete_as(format!("{base}/not-a-token"), &tenant.token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-upload-token");
    server
        .delete_as(format!("{base}/{token}"), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn blob_tokens_expire_after_fifteen_minutes() {
    let (server, clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let download = server.download_url(&tenant, &stored.sha256).await;
    let upload = server.upload_url(&tenant, &info(b"pending")).await.unwrap();

    clock.advance_seconds(16 * 60);
    let expired = server
        .get(&download)
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert!(expired.text().contains("the token has expired"));
    let expired = server
        .put(&upload)
        .body(b"pending".to_vec())
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert!(expired.text().contains("the token has expired"));
}

#[tokio::test]
async fn strangers_cannot_use_a_tenants_file_routes() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stranger = server.session_for(&unique_email("stranger")).await;

    server
        .post_as(
            format!("/api/v1/tenants/{}/files/uploads", tenant.id),
            &stranger,
        )
        .json(json!({ "files": [] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", tenant.id),
            &stranger,
        )
        .json(json!({ "sha256": [] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
}
