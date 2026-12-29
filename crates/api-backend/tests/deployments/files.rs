#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Uploading and downloading a deployment's files: drafts, commits and signed blob URLs on
//! filesystem storage.

#![allow(clippy::unwrap_used)]

use mttx_api_backend::deploy::blob_token::{self, Token};
use mttx_domain::{DeploymentId, Email, FileInfo, Sha256};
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

/// The owner's minimal configuration, with `tenant.icon` referencing `file`.
fn config_with_file(tenant: &TestTenant, file: &FileInfo) -> Value {
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    config["tenant"]["icon"] = file_ref(file);
    config
}

/// Creates a draft of `config` and returns the response body, which carries its ID and uploads.
async fn draft_json(server: &TestServer, tenant: &TestTenant, config: &Value) -> Value {
    server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &tenant.token,
        )
        .json(json!({ "config": config, "message": "change" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()
}

fn id_of(draft: &Value) -> DeploymentId {
    serde_json::from_value(draft["id"].clone()).unwrap()
}

async fn refresh(server: &TestServer, tenant: &TestTenant, deployment: &DeploymentId) -> Value {
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{deployment}/uploads",
                tenant.id
            ),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()
}

async fn commit(
    server: &TestServer,
    tenant: &TestTenant,
    deployment: &DeploymentId,
) -> TestResponse {
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{deployment}/commit",
                tenant.id
            ),
            &tenant.token,
        )
        .send()
        .await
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
    let file = server.stage_file(&tenant, bytes);
    let deployment = server
        .create_deployment(&tenant, &config_with_file(&tenant, &file))
        .await;

    let url = server
        .download_url(&tenant, &deployment.id, &file.sha256)
        .await;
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
    let file = server.stage_file(&tenant, b"");
    let deployment = server
        .create_deployment(&tenant, &config_with_file(&tenant, &file))
        .await;

    let url = server
        .download_url(&tenant, &deployment.id, &file.sha256)
        .await;
    let download = server.get(url).send().await.assert_status(StatusCode::OK);
    assert!(download.body.is_empty());
}

#[tokio::test]
async fn draft_uploads_only_the_files_the_server_lacks() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.stage_file(&tenant, b"stored");
    server
        .create_deployment(&tenant, &config_with_file(&tenant, &stored))
        .await;
    let new = server.stage_file(&tenant, b"new");

    let draft = draft_json(&server, &tenant, &config_with_file(&tenant, &stored)).await;
    assert_eq!(
        draft["existing"],
        json!([{ "sha256": stored.sha256.as_hex(), "size": stored.size }])
    );
    assert_eq!(draft["uploads"], json!([]));

    let draft = draft_json(&server, &tenant, &config_with_file(&tenant, &new)).await;
    assert_eq!(draft["existing"], json!([]));
    let hashes: Vec<&str> = draft["uploads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|upload| upload["sha256"].as_str().unwrap())
        .collect();
    assert_eq!(hashes, [new.sha256.as_hex()]);
}

#[tokio::test]
async fn commit_fails_until_every_file_is_uploaded_with_its_hash() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let expected = info(b"expected");
    let draft = draft_json(&server, &tenant, &config_with_file(&tenant, &expected)).await;
    let id = id_of(&draft);
    let url = draft["uploads"][0]["url"]
        .as_str()
        .unwrap()
        .replace(PUBLIC_URL, "");

    for body in [&b"tampered"[..], b"expecte", b"expected!"] {
        server
            .put(&url)
            .body(body.to_vec())
            .send()
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "hash-mismatch");
    }
    commit(&server, &tenant, &id)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files");

    let refreshed = refresh(&server, &tenant, &id).await;
    assert_eq!(refreshed["uploads"][0]["sha256"], expected.sha256.as_hex());
    let url = refreshed["uploads"][0]["url"]
        .as_str()
        .unwrap()
        .replace(PUBLIC_URL, "");
    server
        .put(&url)
        .body(b"expected".to_vec())
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);

    let committed: Value = commit(&server, &tenant, &id)
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(committed["id"], draft["id"]);
    assert_eq!(committed["state"], "pending");
}

#[tokio::test]
async fn files_are_stored_per_tenant() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    let file = server.stage_file(&acme, b"acme only");
    let acme_deployment = server
        .create_deployment(&acme, &config_with_file(&acme, &file))
        .await;

    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/downloads",
                globex.id, acme_deployment.id
            ),
            &globex.token,
        )
        .json(json!({ "sha256": [file.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");

    let globex_draft = draft_json(&server, &globex, &config_with_file(&globex, &file)).await;
    assert_eq!(globex_draft["existing"], json!([]));
    assert_eq!(globex_draft["uploads"][0]["sha256"], file.sha256.as_hex());

    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/downloads",
                acme.id, acme_deployment.id
            ),
            &globex.token,
        )
        .json(json!({ "sha256": [file.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
}

#[tokio::test]
async fn download_fails_if_a_requested_file_is_not_referenced_by_the_deployment() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.stage_file(&tenant, b"stored");
    let deployment = server
        .create_deployment(&tenant, &config_with_file(&tenant, &stored))
        .await;
    let other = info(b"not referenced");

    let problem = server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/downloads",
                tenant.id, deployment.id
            ),
            &tenant.token,
        )
        .json(json!({ "sha256": [stored.sha256.as_hex(), other.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "file-not-found")
        .json_value();
    assert!(
        problem["detail"]
            .as_str()
            .unwrap()
            .contains(other.sha256.as_hex()),
        "{problem}"
    );
}

#[tokio::test]
async fn drafts_cannot_be_downloaded_from_and_are_never_listed() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let file = server.stage_file(&tenant, b"draft only");
    let draft = draft_json(&server, &tenant, &config_with_file(&tenant, &file)).await;
    let id = id_of(&draft);

    server
        .post_as(
            format!("/api/v1/tenants/{}/deployments/{id}/downloads", tenant.id),
            &tenant.token,
        )
        .json(json!({ "sha256": [file.sha256.as_hex()] }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
    let listed: Value = server
        .get_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let listed_ids: Vec<&Value> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["id"])
        .collect();
    assert!(!listed_ids.contains(&&draft["id"]), "{listed}");

    commit(&server, &tenant, &id)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files");
    refresh(&server, &tenant, &id).await;
}

#[tokio::test]
async fn committing_twice_and_refreshing_a_committed_draft_are_refused() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let file = server.stage_file(&tenant, b"committed twice");
    let deployment = server
        .create_deployment(&tenant, &config_with_file(&tenant, &file))
        .await;

    commit(&server, &tenant, &deployment.id)
        .await
        .assert_error(StatusCode::CONFLICT, "already-committed");
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/uploads",
                tenant.id, deployment.id
            ),
            &tenant.token,
        )
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
}

#[tokio::test]
async fn blob_tokens_only_allow_the_operation_they_were_signed_for() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.stage_file(&tenant, b"stored");
    let deployment = server
        .create_deployment(&tenant, &config_with_file(&tenant, &stored))
        .await;
    let download = server
        .download_url(&tenant, &deployment.id, &stored.sha256)
        .await;
    let pending = draft_json(
        &server,
        &tenant,
        &config_with_file(&tenant, &info(b"pending")),
    )
    .await;
    let upload = pending["uploads"][0]["url"]
        .as_str()
        .unwrap()
        .replace(PUBLIC_URL, "");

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
        &server.state.secrets.crypto,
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
        .get(format!("/internal/blobs/{multipart}"))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-blob-token");
    server
        .put(format!("/internal/blobs/{multipart}"))
        .body(b"pending".to_vec())
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "upload-not-found");
}

#[tokio::test]
async fn tampered_or_garbage_blob_tokens_are_rejected() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.stage_file(&tenant, b"stored");
    let deployment = server
        .create_deployment(&tenant, &config_with_file(&tenant, &stored))
        .await;
    let download = server
        .download_url(&tenant, &deployment.id, &stored.sha256)
        .await;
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
            .get(format!("/internal/blobs/{token}"))
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "invalid-blob-token");
    }
}

#[tokio::test]
async fn blob_urls_stop_working_when_the_tenant_is_deleted() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let stored = server.stage_file(&tenant, b"stored");
    let deployment = server
        .create_deployment(&tenant, &config_with_file(&tenant, &stored))
        .await;
    let download = server
        .download_url(&tenant, &deployment.id, &stored.sha256)
        .await;
    let pending = draft_json(
        &server,
        &tenant,
        &config_with_file(&tenant, &info(b"pending")),
    )
    .await;
    let upload = pending["uploads"][0]["url"]
        .as_str()
        .unwrap()
        .replace(PUBLIC_URL, "");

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
async fn deployment_routes_need_deployment_permissions() {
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
    let deployment = server
        .create_deployment(
            &tenant,
            &serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap(),
        )
        .await;

    server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &reader_token,
        )
        .json(json!({ "config": config_with_file(&tenant, &file) }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/downloads",
                tenant.id, deployment.id
            ),
            &secrets_token,
        )
        .json(json!({ "sha256": [] }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/downloads",
                tenant.id, deployment.id
            ),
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

/// The draft for `bytes` as the owner's configuration references it, with its multipart upload.
async fn multipart_draft(
    server: &TestServer,
    tenant: &TestTenant,
    bytes: &[u8],
) -> (Value, FileInfo) {
    let file = info(bytes);
    let draft = draft_json(server, tenant, &config_with_file(tenant, &file)).await;
    assert_eq!(draft["existing"], json!([]));
    assert_eq!(draft["uploads"][0]["kind"], "multipart");
    assert_eq!(draft["uploads"][0]["part_count"], 3);
    (draft, file)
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

#[tokio::test]
async fn large_file_uploads_in_parts_and_is_downloadable_once_committed() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = large_payload();
    let (draft, file) = multipart_draft(&server, &tenant, &bytes).await;
    let id = id_of(&draft);
    assert_eq!(draft["uploads"][0]["parts"].as_array().unwrap().len(), 3);

    upload_parts(&server, &draft["uploads"][0], &bytes, None, None).await;
    commit(&server, &tenant, &id)
        .await
        .assert_status(StatusCode::OK);

    let url = server.download_url(&tenant, &id, &file.sha256).await;
    let downloaded = server.get(url).send().await.assert_status(StatusCode::OK);
    assert_eq!(downloaded.body.len(), bytes.len());
    assert!(downloaded.body.as_ref() == bytes.as_slice());
}

#[tokio::test]
async fn a_wrong_byte_in_a_part_fails_the_commit_with_hash_mismatch() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = large_payload();
    let (draft, _) = multipart_draft(&server, &tenant, &bytes).await;
    let id = id_of(&draft);
    upload_parts(&server, &draft["uploads"][0], &bytes, None, Some(2)).await;

    commit(&server, &tenant, &id)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "hash-mismatch");

    let retry = refresh(&server, &tenant, &id).await;
    upload_parts(&server, &retry["uploads"][0], &bytes, None, None).await;
    commit(&server, &tenant, &id)
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn a_missing_part_leaves_the_file_missing_at_commit() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = large_payload();
    let (draft, _) = multipart_draft(&server, &tenant, &bytes).await;
    let id = id_of(&draft);
    upload_parts(&server, &draft["uploads"][0], &bytes, Some(2), None).await;

    commit(&server, &tenant, &id)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files");
}

#[tokio::test]
async fn refreshing_uploads_discards_an_incomplete_upload() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bytes = large_payload();
    let (draft, _) = multipart_draft(&server, &tenant, &bytes).await;
    let id = id_of(&draft);
    upload_parts(&server, &draft["uploads"][0], &bytes, Some(2), None).await;

    let refreshed = refresh(&server, &tenant, &id).await;
    assert_ne!(
        draft["uploads"][0]["parts"][1]["url"],
        refreshed["uploads"][0]["parts"][1]["url"]
    );
    server
        .put(blob_path(
            draft["uploads"][0]["parts"][1]["url"].as_str().unwrap(),
        ))
        .body(bytes[4 * 1024 * 1024..8 * 1024 * 1024].to_vec())
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "upload-not-found");

    upload_parts(&server, &refreshed["uploads"][0], &bytes, None, None).await;
    commit(&server, &tenant, &id)
        .await
        .assert_status(StatusCode::OK);
}
