//! Uploading and downloading files through signed blob URLs on filesystem
//! storage.

#![allow(clippy::unwrap_used)]

use mttx_domain::{FileInfo, Sha256};
use mttx_testkit::{StatusCode, TestResponse, TestServer, TestTenant};
use serde_json::{Value, json};

fn info(bytes: &[u8]) -> FileInfo {
    FileInfo {
        sha256: Sha256::from_bytes(bytes),
        size: bytes.len() as u64,
    }
}

fn file_json(file: &FileInfo) -> Value {
    json!({ "sha256": file.sha256.as_hex(), "size": file.size })
}

fn tenant_path(tenant: &TestTenant, kind: &str) -> String {
    format!("/api/v1/tenants/{}/files/{kind}", tenant.id)
}

async fn uploads(
    server: &TestServer,
    tenant: &TestTenant,
    files: impl IntoIterator<Item = Value>,
) -> TestResponse {
    let files: Vec<_> = files.into_iter().collect();
    tenant
        .post(server, tenant_path(tenant, "uploads"))
        .json(&json!({ "files": files }))
        .send()
        .await
}

async fn downloads(server: &TestServer, tenant: &TestTenant, files: &[FileInfo]) -> TestResponse {
    let hashes: Vec<_> = files.iter().map(|file| file.sha256.as_hex()).collect();
    tenant
        .post(server, tenant_path(tenant, "downloads"))
        .json(&json!({ "sha256": hashes }))
        .send()
        .await
}

#[tokio::test]
async fn uploaded_file_downloads_with_the_same_bytes() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;

    for bytes in [b"installer contents".as_slice(), b"".as_slice()] {
        let file = server.upload_file(&tenant, bytes).await;
        let url = server.download_url(&tenant, &file.sha256).await;
        let download = server.get(url).status(StatusCode::OK).await;
        assert_eq!(download.body.as_ref(), bytes);
        assert_eq!(
            download.header("content-type"),
            Some("application/octet-stream")
        );
    }
}

#[tokio::test]
async fn upload_skips_files_the_tenant_already_has() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let new = info(b"new");

    let response = uploads(&server, &tenant, [&stored, &new, &new].map(file_json))
        .await
        .ok()
        .json_value();
    let hashes: Vec<&str> = response["uploads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|upload| upload["sha256"].as_str().unwrap())
        .collect();
    assert_eq!(hashes, [new.sha256.as_hex()]);
}

#[tokio::test]
async fn upload_with_different_content_is_rejected_and_not_recorded() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let expected = info(b"expected");
    let url = server.upload_url(&tenant, &expected).await.unwrap();

    for body in ["tampered", "expecte", "expected!"] {
        server
            .put(&url)
            .body(body.as_bytes().to_vec())
            .error(StatusCode::UNPROCESSABLE_ENTITY, "hash-mismatch")
            .await;
    }
    assert!(server.upload_url(&tenant, &expected).await.is_some());
    downloads(&server, &tenant, &[expected.clone()])
        .await
        .assert_error(StatusCode::NOT_FOUND, "file-not-found");

    // The same URL still accepts the right content afterwards.
    server
        .put(&url)
        .body(b"expected".to_vec())
        .status(StatusCode::NO_CONTENT)
        .await;
    assert!(server.upload_url(&tenant, &expected).await.is_none());
}

#[tokio::test]
async fn files_are_stored_per_tenant() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    let file = server.upload_file(&acme, b"acme only").await;

    downloads(&server, &globex, std::slice::from_ref(&file))
        .await
        .assert_error(StatusCode::NOT_FOUND, "file-not-found");
    // Globex has to upload the bytes itself.
    assert!(server.upload_url(&globex, &file).await.is_some());
    // And cannot ask for upload or download URLs in Acme.
    globex
        .post(&server, tenant_path(&acme, "downloads"))
        .json(&json!({ "sha256": [file.sha256.as_hex()] }))
        .status(StatusCode::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn download_fails_if_any_requested_file_is_missing() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let missing = info(b"missing");
    let problem = downloads(&server, &tenant, &[stored, missing.clone()])
        .await
        .assert_error(StatusCode::NOT_FOUND, "file-not-found")
        .json_value();
    assert!(
        problem["detail"]
            .as_str()
            .unwrap()
            .contains(missing.sha256.as_hex()),
        "{problem}"
    );
}

#[tokio::test]
async fn blob_tokens_are_scoped_tamper_evident_and_revoked_with_the_tenant() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let download = server.download_url(&tenant, &stored.sha256).await;
    let upload = server.upload_url(&tenant, &info(b"pending")).await.unwrap();

    // Tokens only allow the operation they were signed for.
    server
        .put(&download)
        .body(b"stored".to_vec())
        .error(StatusCode::FORBIDDEN, "invalid-blob-token")
        .await;
    server
        .get(&upload)
        .error(StatusCode::FORBIDDEN, "invalid-blob-token")
        .await;

    // Tampered or garbage tokens are rejected.
    let token = download.rsplit('/').next().unwrap();
    let (payload, mac) = token.split_once('.').unwrap();
    let mut tampered_payload = payload.to_owned();
    let last = tampered_payload.pop().unwrap();
    tampered_payload.push(if last == 'A' { 'B' } else { 'A' });
    for token in [
        format!("{tampered_payload}.{mac}"),
        format!("{payload}."),
        payload.to_owned(),
        "garbage".to_owned(),
    ] {
        server
            .get(format!("/api/v1/blobs/{token}"))
            .error(StatusCode::FORBIDDEN, "invalid-blob-token")
            .await;
    }

    // URLs stop working when the tenant is deleted.
    tenant
        .delete(&server, format!("/api/v1/tenants/{}", tenant.id))
        .status(StatusCode::OK)
        .await;
    server.get(&download).status(StatusCode::NOT_FOUND).await;
    server
        .put(&upload)
        .body(b"pending".to_vec())
        .status(StatusCode::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn at_most_1000_files_per_upload_request() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let files: Vec<Value> = (0..1001)
        .map(|index| file_json(&info(format!("file {index}").as_bytes())))
        .collect();
    uploads(&server, &tenant, files[..1000].iter().cloned())
        .await
        .ok();
    uploads(&server, &tenant, files)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
}

#[tokio::test]
async fn multipart_endpoints_reject_unsigned_upload_ids() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let base = format!("/api/v1/tenants/{}/files/uploads/not-a-token", tenant.id);
    for (method, path, body) in [
        ("POST", format!("{base}/parts"), json!({ "parts": [1] })),
        ("POST", format!("{base}/complete"), json!({ "parts": [] })),
        ("DELETE", base, Value::Null),
    ] {
        let request = if method == "POST" {
            tenant.post(&server, path)
        } else {
            tenant.delete(&server, path)
        };
        let request = if body.is_null() {
            request
        } else {
            request.json(&body)
        };
        request
            .error(StatusCode::FORBIDDEN, "invalid-upload-token")
            .await;
    }
}

#[tokio::test]
async fn file_routes_need_deployment_scopes() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let reader = server.token_for(&tenant.owner, "deployments:read").await;
    let file = info(b"bytes");
    server
        .post(tenant_path(&tenant, "uploads"))
        .bearer(&reader)
        .json(&json!({ "files": [file_json(&file)] }))
        .status(StatusCode::FORBIDDEN)
        .await;
    let secrets_only = server.token_for(&tenant.owner, "secrets:read").await;
    server
        .post(tenant_path(&tenant, "downloads"))
        .bearer(&secrets_only)
        .json(&json!({ "sha256": [] }))
        .status(StatusCode::FORBIDDEN)
        .await;
}
