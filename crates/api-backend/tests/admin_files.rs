#![allow(clippy::unwrap_used)]

mod common;

use http::StatusCode;
use mttx_api::Registration;
use mttx_api_backend::blob_token::{self, BlobOp, BlobPayload, UploadPayload};
use mttx_api_backend::state::file_key;
use mttx_domain::{Sha256, TenantId};
use serde_json::json;

use common::*;

fn blob_path(url: &str) -> String {
    url.strip_prefix("http://mattrax.test")
        .unwrap_or_else(|| panic!("unexpected url {url}"))
        .to_owned()
}

fn multipart_token(app: &TestApp, tenant: &TenantId, data: &[u8]) -> String {
    let sha = Sha256::from_bytes(data);
    let payload = UploadPayload {
        kind: "upload".to_owned(),
        tenant: tenant.clone(),
        sha256: sha.clone(),
        size: data.len() as u64,
        upload_id: "upl_test_1".to_owned(),
        key: file_key(tenant, &sha),
        part_size: 5 * 1024 * 1024,
        exp: app.state.now().add_minutes(15).unix_timestamp(),
    };
    blob_token::sign_upload(&app.state.crypto, &payload).expect("sign upload token")
}

#[tokio::test]
async fn file_upload_download_blob_tokens_and_validation() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let alice = insert_access_token(
        &app,
        "alice@example.com",
        "tenants:write tenants:read files:read files:write deployments:read deployments:write",
    )
    .await;
    let bob = insert_access_token(
        &app,
        "bob@example.com",
        "tenants:write tenants:read files:read files:write deployments:read deployments:write",
    )
    .await;
    let tenant_text = create_tenant_with_token(&app, &alice, "File Tenant").await;
    let tenant = TenantId::parse(&tenant_text).unwrap();
    let uploads_path = tenant_path(&tenant_text, "/files/uploads");
    let downloads_path = tenant_path(&tenant_text, "/files/downloads");

    let first = b"hello mattRAX".to_vec();
    let first_sha = Sha256::from_bytes(&first);
    let (status, _, body) = post_auth_json(
        &app,
        &uploads_path,
        &alice,
        json!({
            "files": [
                { "sha256": first_sha.as_hex(), "size": first.len() },
                { "sha256": first_sha.as_hex(), "size": first.len() }
            ]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let uploads = json(&body);
    let targets = uploads["uploads"].as_array().expect("uploads");
    assert_eq!(
        targets.len(),
        1,
        "duplicate hashes are deduplicated: {body}"
    );
    assert_eq!(targets[0]["kind"], "single");
    assert_eq!(targets[0]["sha256"], first_sha.as_hex());
    assert_eq!(
        targets[0]["expires_at"],
        fixed_time().add_minutes(15).to_string()
    );
    let upload_url = targets[0]["url"].as_str().expect("upload url");
    let upload_path = blob_path(upload_url);
    let upload_token = upload_path
        .strip_prefix("/api/v1/blobs/")
        .expect("blob token")
        .to_owned();

    // Other tenants cannot request upload or download targets for Alice's tenant.
    for (path, body) in [
        (
            uploads_path.clone(),
            json!({ "files": [{ "sha256": first_sha.as_hex(), "size": first.len() }] }),
        ),
        (
            downloads_path.clone(),
            json!({ "sha256": [first_sha.as_hex()] }),
        ),
    ] {
        let (status, _, body) = post_auth_json(&app, &path, &bob, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(json(&body)["code"], "tenant-not-found");
    }

    // The signed blob URL is public but enforces the expected hash and size.
    let (status, _, body) = send_raw(
        &app,
        "PUT",
        &upload_path,
        &[],
        Some(b"wrong bytes".to_vec()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        body_text(&body)
    );
    assert_eq!(json(&body_text(&body))["code"], "hash-mismatch");

    let (status, _, body) = send_raw(&app, "PUT", &upload_path, &[], Some(first.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{}", body_text(&body));
    assert!(body.is_empty());

    // Once stored, the depot knows the file and stops offering an upload.
    let (status, _, body) = post_auth_json(
        &app,
        &uploads_path,
        &alice,
        json!({ "files": [{ "sha256": first_sha.as_hex(), "size": first.len() }] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["uploads"].as_array().unwrap().len(), 0);

    // Missing files are rejected, then downloads return a signed GET URL.
    let missing_sha = Sha256::from_bytes(b"not uploaded");
    let (status, _, body) = post_auth_json(
        &app,
        &downloads_path,
        &alice,
        json!({ "sha256": [missing_sha.as_hex()] }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(json(&body)["code"], "file-not-found");
    assert!(body.contains(missing_sha.as_hex()));

    let (status, _, body) = post_auth_json(
        &app,
        &downloads_path,
        &alice,
        json!({ "sha256": [first_sha.as_hex()] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let downloads = json(&body);
    let download_url = downloads["downloads"][0]["url"]
        .as_str()
        .expect("download url");
    let download_path = blob_path(download_url);
    assert_eq!(downloads["downloads"][0]["sha256"], first_sha.as_hex());

    let (status, headers, bytes) = send_raw(&app, "GET", &download_path, &[], None).await;
    assert_eq!(status, StatusCode::OK, "{}", body_text(&bytes));
    assert_eq!(bytes, first);
    assert_eq!(
        header(&headers, "content-type"),
        Some("application/octet-stream")
    );

    // Tokens are bound to their operation and reject tampering.
    let (status, _, body) = send_raw(&app, "GET", &upload_path, &[], None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{}", body_text(&body));
    assert!(body_text(&body).contains("invalid-blob-token"));
    let (status, _, body) = send_raw(&app, "PUT", &download_path, &[], Some(first.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{}", body_text(&body));
    assert!(body_text(&body).contains("invalid-blob-token"));

    let mut tampered = upload_token.clone();
    let replacement = if tampered.ends_with('a') { 'b' } else { 'a' };
    tampered.pop();
    tampered.push(replacement);
    let (status, _, body) =
        send_raw(&app, "GET", &format!("/api/v1/blobs/{tampered}"), &[], None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{}", body_text(&body));
    assert!(body_text(&body).contains("invalid-blob-token"));
    let (status, _, body) = send_raw(&app, "PUT", "/api/v1/blobs/not-a-token", &[], None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{}", body_text(&body));

    // Tokens for a tenant that no longer exists fail at the blob route.
    let ghost = TenantId::generate();
    for (op, method) in [(BlobOp::Put, "PUT"), (BlobOp::Get, "GET")] {
        let token = blob_token::sign_blob(
            &app.state.crypto,
            &BlobPayload {
                kind: "blob".to_owned(),
                op,
                tenant: ghost.clone(),
                sha256: first_sha.clone(),
                size: first.len() as u64,
                exp: app.state.now().add_minutes(15).unix_timestamp(),
            },
        )
        .unwrap();
        let body = (method == "PUT").then(|| first.clone());
        let (status, _, response) =
            send_raw(&app, method, &format!("/api/v1/blobs/{token}"), &[], body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{}", body_text(&response));
        assert!(body_text(&response).contains("tenant-not-found"));
    }

    // Oversized batch limits and invalid specs are rejected before signing.
    let too_many = vec![
        json!({
            "sha256": first_sha.as_hex(),
            "size": first.len()
        });
        1001
    ];
    let (status, _, body) =
        post_auth_json(&app, &uploads_path, &alice, json!({ "files": too_many })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(json(&body)["code"], "invalid-request");

    // A size mismatch is reported separately and the file remains absent.
    let second = b"a different payload".to_vec();
    let second_sha = Sha256::from_bytes(&second);
    let (status, _, body) = post_auth_json(
        &app,
        &uploads_path,
        &alice,
        json!({ "files": [{ "sha256": second_sha.as_hex(), "size": second.len() + 1 }] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let second_url = json(&body)["uploads"][0]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _, body) = send_raw(
        &app,
        "PUT",
        &blob_path(&second_url),
        &[],
        Some(second.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        body_text(&body)
    );
    let (status, _, body) = post_auth_json(
        &app,
        &uploads_path,
        &alice,
        json!({ "files": [{ "sha256": second_sha.as_hex(), "size": second.len() }] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["uploads"].as_array().unwrap().len(), 1);

    // Multipart endpoints validate their signed upload token and tenant.
    let token = multipart_token(&app, &tenant, &second);
    let wrong_tenant = multipart_token(&app, &TenantId::generate(), &second);
    let parts_url = tenant_path(&tenant_text, &format!("/files/uploads/{token}/parts"));
    let (status, _, body) = post_auth_json(&app, &parts_url, &alice, json!({ "parts": [2] })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(json(&body)["code"], "invalid-part");
    let (status, _, body) = post_auth_json(&app, &parts_url, &alice, json!({ "parts": [0] })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, _, body) = post_auth_json(
        &app,
        &tenant_path(
            &tenant_text,
            &format!("/files/uploads/{wrong_tenant}/parts"),
        ),
        &alice,
        json!({ "parts": [1] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(json(&body)["code"], "invalid-upload-token");

    let (status, _, body) = post_auth_json(
        &app,
        &tenant_path(
            &tenant_text,
            &format!("/files/uploads/{wrong_tenant}/complete"),
        ),
        &alice,
        json!({ "parts": [{ "part_number": 1, "etag": "etag" }] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(json(&body)["code"], "invalid-upload-token");
    let (status, _, body) = post_auth_json(
        &app,
        &tenant_path(&tenant_text, "/files/uploads/not-a-token/complete"),
        &alice,
        json!({ "parts": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(json(&body)["code"], "invalid-upload-token");

    let (status, _, body) = delete_auth(
        &app,
        &tenant_path(&tenant_text, &format!("/files/uploads/{token}")),
        &alice,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _, body) = delete_auth(
        &app,
        &tenant_path(&tenant_text, &format!("/files/uploads/{wrong_tenant}")),
        &alice,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _, body) = delete_auth(
        &app,
        &tenant_path(&tenant_text, "/files/uploads/not-a-token"),
        &alice,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(json(&body)["code"], "invalid-upload-token");

    // Signed URLs expire against the injected clock.
    app.clock.advance_seconds(16 * 60);
    let (status, _, body) = send_raw(&app, "GET", &download_path, &[], None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{}", body_text(&body));
    assert!(body_text(&body).contains("the token has expired"));
    let (status, _, body) = send_raw(&app, "PUT", &upload_path, &[], Some(first)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{}", body_text(&body));
    assert!(body_text(&body).contains("the token has expired"));
}
