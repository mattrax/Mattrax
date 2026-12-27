#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Uploading and downloading files through signed blob URLs on filesystem
//! storage.

#![allow(clippy::unwrap_used)]

use mttx_api_backend::blob_token::{self, Token};
use mttx_domain::{Email, FileInfo, Sha256};
use mttx_testkit::{
    PUBLIC_URL, StatusCode, TestResponse, TestResponseExt as _, TestServer, TestTenant, file_ref,
    minimal_config, unique_email,
};
use serde_json::{Value, json};

fn info(bytes: &[u8]) -> FileInfo {
    FileInfo {
        sha256: Sha256::from_bytes(bytes),
        size: bytes.len() as u64,
    }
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

/// Deploys the owner's configuration with custom `roles` and one access entry
/// per `(email, role)` grant.
async fn deploy_with_roles(
    server: &TestServer,
    tenant: &TestTenant,
    roles: Value,
    grants: &[(&Email, &str)],
) {
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    config["tenant"]["roles"] = roles;
    let access = config["tenant"]["access"].as_array_mut().unwrap();
    for (email, role) in grants {
        access.push(json!({ "provider": "mattrax", "email": email.as_str(), "role": role }));
    }
    server.deploy(tenant, &config).await;
}

#[tokio::test]
async fn uploaded_file_downloads_with_the_same_bytes() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = b"installer contents";

    let file = server.upload_file(&tenant, bytes).await;
    let url = server.download_url(&tenant, &file.sha256).await;
    let download = server.get(url).send().await.assert_status(StatusCode::OK);

    assert_eq!(download.body.as_ref(), bytes);
    assert_eq!(
        download.header("content-type"),
        Some("application/octet-stream")
    );
}

#[tokio::test]
async fn empty_file_can_be_uploaded() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;

    let file = server.upload_file(&tenant, b"").await;
    let url = server.download_url(&tenant, &file.sha256).await;
    let download = server.get(url).send().await.assert_status(StatusCode::OK);
    assert!(download.body.is_empty());
}

#[tokio::test]
async fn upload_skips_files_the_tenant_already_has() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let new = info(b"new");

    let response = request_uploads(
        &server,
        &tenant,
        json!([
            { "sha256": stored.sha256.as_hex(), "size": stored.size },
            { "sha256": new.sha256.as_hex(), "size": new.size },
            { "sha256": new.sha256.as_hex(), "size": new.size },
        ]),
    )
    .await;

    let hashes: Vec<&str> = response["uploads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|upload| upload["sha256"].as_str().unwrap())
        .collect();
    assert_eq!(hashes, [new.sha256.as_hex()]);
    assert_eq!(
        response["existing"],
        json!([{ "sha256": stored.sha256.as_hex(), "size": stored.size }])
    );
}

#[tokio::test]
async fn upload_with_different_content_is_rejected_and_not_recorded() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let expected = info(b"expected");
    let url = server.upload_url(&tenant, &expected).await.unwrap();

    for body in [&b"tampered"[..], b"expecte", b"expected!"] {
        server
            .put(&url)
            .body(body.to_vec())
            .send()
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "hash-mismatch");
    }

    assert!(server.upload_url(&tenant, &expected).await.is_some());
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", tenant.id),
            &tenant.token,
        )
        .json(json!({ "sha256": [expected.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "file-not-found");

    server
        .put(&url)
        .body(b"expected".to_vec())
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    assert!(server.upload_url(&tenant, &expected).await.is_none());
}

#[tokio::test]
async fn files_are_stored_per_tenant() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    let file = server.upload_file(&acme, b"acme only").await;

    server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", globex.id),
            &globex.token,
        )
        .json(json!({ "sha256": [file.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "file-not-found");
    assert!(server.upload_url(&globex, &file).await.is_some());
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", acme.id),
            &globex.token,
        )
        .json(json!({ "sha256": [file.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
}

#[tokio::test]
async fn download_fails_if_any_requested_file_is_missing() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let missing = info(b"missing");

    let problem = server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", tenant.id),
            &tenant.token,
        )
        .json(json!({ "sha256": [stored.sha256.as_hex(), missing.sha256.as_hex()] }))
        .send()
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
async fn blob_tokens_only_allow_the_operation_they_were_signed_for() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let download = server.download_url(&tenant, &stored.sha256).await;
    let upload = server.upload_url(&tenant, &info(b"pending")).await.unwrap();

    server
        .put(&download)
        .body(b"stored".to_vec())
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-blob-token");
    server
        .get(&upload)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-blob-token");

    let multipart = blob_token::sign(
        &server.state.crypto,
        &Token::Part {
            tenant: tenant.id.clone(),
            sha256: Sha256::from_bytes(b"pending"),
            size: 7,
            upload_id: "upl_wrong_route".to_owned(),
            part_number: 1,
            part_size: 7,
            exp: server.state.now().add_minutes(15).unix_timestamp(),
        },
    )
    .unwrap();
    server
        .get(format!("/api/v1/blobs/{multipart}"))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-blob-token");
    server
        .put(format!("/api/v1/blobs/{multipart}"))
        .body(b"pending".to_vec())
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "upload-not-found");
}

#[tokio::test]
async fn tampered_or_garbage_blob_tokens_are_rejected() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let download = server.download_url(&tenant, &stored.sha256).await;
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
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "invalid-blob-token");
    }
}

#[tokio::test]
async fn blob_urls_stop_working_when_the_tenant_is_deleted() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.upload_file(&tenant, b"stored").await;
    let download = server.download_url(&tenant, &stored.sha256).await;
    let upload = server.upload_url(&tenant, &info(b"pending")).await.unwrap();

    server
        .delete_as(format!("/api/v1/tenants/{}", tenant.id), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    server
        .get(&download)
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .put(&upload)
        .body(b"pending".to_vec())
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn at_most_1000_files_per_upload_request() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let files: Vec<Value> = (0..1001)
        .map(|index| {
            let file = info(format!("file {index}").as_bytes());
            json!({ "sha256": file.sha256.as_hex(), "size": file.size })
        })
        .collect();

    request_uploads(&server, &tenant, json!(files[..1000])).await;
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/uploads", tenant.id),
            &tenant.token,
        )
        .json(json!({ "files": files }))
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
}

#[tokio::test]
async fn file_routes_need_deployment_permissions() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let reader = unique_email("files-reader");
    let secrets_reader = unique_email("secrets-reader");
    deploy_with_roles(
        &server,
        &tenant,
        json!({
            "files-reader": ["deployments:read"],
            "secrets-reader": ["secrets:read"],
        }),
        &[
            (&reader, "files-reader"),
            (&secrets_reader, "secrets-reader"),
        ],
    )
    .await;
    let reader_token = server.session_for(&reader).await;
    let secrets_token = server.session_for(&secrets_reader).await;
    let file = info(b"bytes");

    server
        .post_as(
            format!("/api/v1/tenants/{}/files/uploads", tenant.id),
            &reader_token,
        )
        .json(json!({ "files": [{ "sha256": file.sha256.as_hex(), "size": file.size }] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", tenant.id),
            &secrets_token,
        )
        .json(json!({ "sha256": [] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", tenant.id),
            &reader_token,
        )
        .json(json!({ "sha256": [] }))
        .send()
        .await
        .assert_status(StatusCode::OK);
}

/// Bytes large enough that memory storage splits them into three parts.
fn large_payload() -> Vec<u8> {
    (0..9 * 1024 * 1024)
        .map(|index| (index % 251) as u8)
        .collect()
}

async fn manifest_for(server: &TestServer, tenant: &TestTenant, bytes: &[u8]) -> Value {
    let file = info(bytes);
    let response = request_uploads(
        server,
        tenant,
        json!([{ "sha256": file.sha256.as_hex(), "size": file.size }]),
    )
    .await;
    assert_eq!(response["existing"], json!([]));
    assert_eq!(response["uploads"][0]["kind"], "multipart");
    response["uploads"][0].clone()
}

/// PUTs each part of a multipart target for `bytes`, last part first. `skip`
/// leaves one part out and `damage` flips a byte in one part.
async fn upload_parts(
    server: &TestServer,
    upload: &Value,
    bytes: &[u8],
    skip: Option<u64>,
    damage: Option<u64>,
) {
    let part_size = upload["part_size"].as_u64().unwrap() as usize;
    for part in upload["parts"].as_array().unwrap().iter().rev() {
        let number = part["part_number"].as_u64().unwrap();
        if Some(number) == skip {
            continue;
        }
        let start = (number as usize - 1) * part_size;
        let end = (start + part_size).min(bytes.len());
        let mut body = bytes[start..end].to_vec();
        if Some(number) == damage {
            body[0] ^= 0xff;
        }
        server
            .put(blob_path(part["url"].as_str().unwrap()))
            .body(body)
            .send()
            .await
            .assert_status(StatusCode::NO_CONTENT);
    }
}

fn blob_path(url: &str) -> String {
    url.strip_prefix(PUBLIC_URL)
        .unwrap_or_else(|| panic!("unexpected URL {url}"))
        .to_owned()
}

async fn deployment_referencing(
    server: &TestServer,
    tenant: &TestTenant,
    file: &FileInfo,
) -> TestResponse {
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    config["tenant"]["icon"] = file_ref(file);
    server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &tenant.token,
        )
        .json(json!({ "config": config, "message": "change" }))
        .send()
        .await
}

#[tokio::test]
async fn large_file_uploads_in_parts_and_is_stored_when_a_deployment_references_it() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = large_payload();
    let file = info(&bytes);
    let upload = manifest_for(&server, &tenant, &bytes).await;
    assert_eq!(upload["part_count"], 3);
    assert_eq!(upload["parts"].as_array().unwrap().len(), 3);

    upload_parts(&server, &upload, &bytes, None, None).await;
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", tenant.id),
            &tenant.token,
        )
        .json(json!({ "sha256": [file.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "file-not-found");

    deployment_referencing(&server, &tenant, &file)
        .await
        .assert_status(StatusCode::CREATED);
    let download = server.download_url(&tenant, &file.sha256).await;
    let downloaded = server
        .get(download)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(downloaded.body.len(), bytes.len());
    assert!(downloaded.body.as_ref() == bytes.as_slice());
}

#[tokio::test]
async fn a_wrong_byte_in_a_part_fails_the_deployment_with_hash_mismatch() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = large_payload();
    let file = info(&bytes);
    let upload = manifest_for(&server, &tenant, &bytes).await;
    upload_parts(&server, &upload, &bytes, None, Some(2)).await;

    deployment_referencing(&server, &tenant, &file)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "hash-mismatch");
    server
        .post_as(
            format!("/api/v1/tenants/{}/files/downloads", tenant.id),
            &tenant.token,
        )
        .json(json!({ "sha256": [file.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "file-not-found");

    let retry = manifest_for(&server, &tenant, &bytes).await;
    upload_parts(&server, &retry, &bytes, None, None).await;
    deployment_referencing(&server, &tenant, &file)
        .await
        .assert_status(StatusCode::CREATED);
}

#[tokio::test]
async fn a_missing_part_leaves_the_file_missing_when_a_deployment_references_it() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = large_payload();
    let file = info(&bytes);
    let upload = manifest_for(&server, &tenant, &bytes).await;
    upload_parts(&server, &upload, &bytes, Some(2), None).await;

    deployment_referencing(&server, &tenant, &file)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files");
}

#[tokio::test]
async fn requesting_the_manifest_again_discards_an_incomplete_upload() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = large_payload();
    let file = info(&bytes);
    let first = manifest_for(&server, &tenant, &bytes).await;
    upload_parts(&server, &first, &bytes, Some(2), None).await;

    let second = manifest_for(&server, &tenant, &bytes).await;
    assert_ne!(first["parts"][1]["url"], second["parts"][1]["url"]);
    server
        .put(blob_path(first["parts"][1]["url"].as_str().unwrap()))
        .body(bytes[4 * 1024 * 1024..8 * 1024 * 1024].to_vec())
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "upload-not-found");

    upload_parts(&server, &second, &bytes, None, None).await;
    deployment_referencing(&server, &tenant, &file)
        .await
        .assert_status(StatusCode::CREATED);
}
