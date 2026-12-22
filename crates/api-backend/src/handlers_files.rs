//! File upload, download and blob route handlers.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt as _;
use mttx_api::{
    ABORT_FILE_UPLOAD, COMPLETE_FILE_UPLOAD, CREATE_FILE_DOWNLOADS, CREATE_FILE_UPLOAD_PARTS,
    CREATE_FILE_UPLOADS, CompleteFileUploadRequest, CreateFileDownloadsRequest,
    CreateFileDownloadsResponse, CreateFileUploadPartsRequest, CreateFileUploadPartsResponse,
    CreateFileUploadsResponse, DOWNLOAD_BLOB, DeploymentsRead, DeploymentsWrite, Files,
    UPLOAD_BLOB,
};
use mttx_domain::{
    DownloadTarget, FileInfo, MultipartUpload as ApiMultipartUpload, PartUpload, Sha256,
    SingleUpload, UploadTarget,
};
use mttx_storage::{Expected, MultipartUpload, PartSpec, Presign};
use ruse::{Body, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{PublicLayer, TenantScopeLayer, internal, problem, tenant_not_found};
use crate::blob_token::{self, BlobOp, BlobPayload, UploadPayload};
use crate::state::{ApiState, file_key};

const MAX_FILES_PER_REQUEST: usize = 1000;
const MAX_UPLOAD_URL_TTL: Duration = Duration::from_secs(15 * 60);
const S3_MAX_FILE_SIZE: u64 = 5 * 1024 * 1024 * 1024 * 1024; // 5 TiB
const S3_SINGLE_LIMIT: u64 = 5 * 1024 * 1024 * 1024; // 5 GiB
const MIN_PART_SIZE: u64 = 5 * 1024 * 1024;
const TARGET_PART_SIZE: u64 = 64 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;

pub fn files(state: Arc<ApiState>) -> Group<Files> {
    Group::<Files>::new()
        .annotate(OpenAPI::Description(
            "Upload and download files referenced by configuration, such as installers and certificates.",
        ))
        .with(create_file_uploads(Arc::clone(&state)))
        .with(create_file_upload_parts(Arc::clone(&state)))
        .with(complete_file_upload(Arc::clone(&state)))
        .with(abort_file_upload(Arc::clone(&state)))
        .with(create_file_downloads(Arc::clone(&state)))
        .with(upload_blob(Arc::clone(&state)))
        .with(download_blob(state))
}

fn headers_to_map(headers: impl IntoIterator<Item = (String, String)>) -> BTreeMap<String, String> {
    headers.into_iter().collect()
}

fn no_content() -> http::Response<Body> {
    http::Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(Body::empty())
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn upload_signature<L: ruse::ResponseSet>(token_error: blob_token::TokenError) -> ruse::Errors<L> {
    problem(
        StatusCode::FORBIDDEN,
        "invalid-upload-token",
        token_error.detail(),
    )
}

fn blob_signature<L: ruse::ResponseSet>(token_error: blob_token::TokenError) -> ruse::Errors<L> {
    problem(
        StatusCode::FORBIDDEN,
        "invalid-blob-token",
        token_error.detail(),
    )
}

fn create_file_uploads(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantScopeLayer::<DeploymentsWrite>::new(&state);
    CREATE_FILE_UPLOADS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let base_url = state.base_url(&req.raw().headers);
            let request = req.payload;
            if request.files.len() > MAX_FILES_PER_REQUEST {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-request",
                    format!("at most {MAX_FILES_PER_REQUEST} files can be queried at once"),
                ));
            }

            // Deduplicate by hash, keeping the first size.
            let mut specs: BTreeMap<Sha256, u64> = BTreeMap::new();
            for file in request.files {
                if state.storage.kind() == "s3" && file.size > S3_MAX_FILE_SIZE {
                    return Err(problem(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "file-too-large",
                        format!("file {} is larger than 5 TiB", file.sha256),
                    ));
                }
                specs.entry(file.sha256).or_insert(file.size);
            }

            let hashes: Vec<Sha256> = specs.keys().cloned().collect();
            let missing = state
                .depot
                .missing_files(&tenant, &hashes)
                .await
                .map_err(internal)?;
            let missing_set: std::collections::BTreeSet<Sha256> = missing.into_iter().collect();

            let now = state.now();
            let expires_at = now.add_minutes(15);
            let mut uploads = Vec::new();
            let mut upload_checks = Vec::new();

            for (sha256, size) in specs {
                if !missing_set.contains(&sha256) {
                    continue;
                }
                let key = file_key(&tenant, &sha256);
                let head = state
                    .storage
                    .head(&key)
                    .await
                    .map_err(|error| internal(format!("check stored file: {error}")))?;
                if head == Some(size) {
                    state
                        .depot
                        .file_record(
                            &tenant,
                            &FileInfo {
                                sha256: sha256.clone(),
                                size,
                            },
                        )
                        .await
                        .map_err(internal)?;
                    continue;
                }
                upload_checks.push((sha256, size, key));
            }

            for (sha256, size, key) in upload_checks {
                let expected = Expected {
                    size,
                    sha256: sha256.as_hex().to_owned(),
                };
                if state.storage.kind() == "s3" && size > S3_SINGLE_LIMIT {
                    let mut part_size = TARGET_PART_SIZE.max(size.div_ceil(MAX_PARTS));
                    part_size = part_size.div_ceil(1024 * 1024) * (1024 * 1024);
                    part_size = part_size.max(MIN_PART_SIZE);
                    let part_count = size.div_ceil(part_size);
                    let part_count_u32 = u32::try_from(part_count).map_err(|_| {
                        problem(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "file-too-large",
                            "file has too many parts",
                        )
                    })?;
                    let multipart = state
                        .storage
                        .multipart_create(&key, expected)
                        .await
                        .map_err(|error| internal(format!("start multipart upload: {error}")))?;
                    let upload_expires = now.add_days(1);
                    let payload = UploadPayload {
                        kind: "upload".to_owned(),
                        tenant: tenant.clone(),
                        sha256: sha256.clone(),
                        size,
                        upload_id: multipart.upload_id,
                        key,
                        part_size,
                        exp: upload_expires.unix_timestamp(),
                    };
                    let token = blob_token::sign_upload(&state.crypto, &payload)
                        .map_err(|error| internal(format!("sign upload token: {error}")))?;
                    uploads.push(UploadTarget::Multipart(ApiMultipartUpload {
                        sha256,
                        size,
                        upload_id: token,
                        part_size,
                        part_count: part_count_u32,
                        expires_at: upload_expires,
                    }));
                } else {
                    let presigned = state
                        .storage
                        .presign(Presign::Put {
                            key: key.clone(),
                            size,
                            sha256: sha256.as_hex().to_owned(),
                            expires_in: MAX_UPLOAD_URL_TTL,
                        })
                        .await
                        .map_err(|error| internal(format!("presign upload: {error}")))?;
                    match presigned {
                        Some(request) => {
                            uploads.push(UploadTarget::Single(SingleUpload {
                                sha256,
                                url: request.url,
                                headers: headers_to_map(
                                    request.headers.into_iter().collect::<Vec<_>>(),
                                ),
                                expires_at,
                            }));
                        }
                        None => {
                            let payload = BlobPayload {
                                kind: "blob".to_owned(),
                                op: BlobOp::Put,
                                tenant: tenant.clone(),
                                sha256: sha256.clone(),
                                size,
                                exp: expires_at.unix_timestamp(),
                            };
                            let token = blob_token::sign_blob(&state.crypto, &payload)
                                .map_err(|error| internal(format!("sign upload token: {error}")))?;
                            uploads.push(UploadTarget::Single(SingleUpload {
                                sha256,
                                url: format!("{base_url}/api/v1/blobs/{token}"),
                                headers: BTreeMap::new(),
                                expires_at,
                            }));
                        }
                    }
                }
            }

            Ok(Responses::new(CreateFileUploadsResponse { uploads }))
        }
    })
}

fn create_file_upload_parts(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantScopeLayer::<DeploymentsWrite>::new(&state);
    CREATE_FILE_UPLOAD_PARTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let payload =
                blob_token::verify_upload(&state.crypto, &req.path.upload_id, state.now())
                    .map_err(upload_signature)?;
            if payload.tenant != tenant {
                return Err(upload_signature(blob_token::TokenError::Invalid));
            }
            let request: CreateFileUploadPartsRequest = req.payload;
            if request.parts.len() > MAX_FILES_PER_REQUEST {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-request",
                    format!("at most {MAX_FILES_PER_REQUEST} parts can be queried at once"),
                ));
            }
            let part_count = payload.size.div_ceil(payload.part_size);
            let upload = MultipartUpload {
                key: payload.key.clone(),
                upload_id: payload.upload_id.clone(),
                expected: Expected {
                    size: payload.size,
                    sha256: payload.sha256.as_hex().to_owned(),
                },
            };
            let expires_at = state.now().add_minutes(15);
            let mut parts = Vec::new();
            for part_number in request.parts {
                if part_number == 0 || u64::from(part_number) > part_count {
                    return Err(problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-part",
                        format!("part number {part_number} is out of range"),
                    ));
                }
                let part_size = if u64::from(part_number) == part_count {
                    payload.size - payload.part_size * (part_count - 1)
                } else {
                    payload.part_size
                };
                let signed = state
                    .storage
                    .presign_part(
                        &upload,
                        PartSpec {
                            part_number,
                            size: part_size,
                            sha256: String::new(),
                        },
                    )
                    .await
                    .map_err(|error| internal(format!("presign part: {error}")))?;
                parts.push(PartUpload {
                    part_number,
                    url: signed.url,
                    headers: headers_to_map(signed.headers.into_iter().collect::<Vec<_>>()),
                    expires_at,
                });
            }
            Ok(Responses::new(CreateFileUploadPartsResponse { parts }))
        }
    })
}

fn complete_file_upload(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantScopeLayer::<DeploymentsWrite>::new(&state);
    COMPLETE_FILE_UPLOAD.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let payload =
                blob_token::verify_upload(&state.crypto, &req.path.upload_id, state.now())
                    .map_err(upload_signature)?;
            if payload.tenant != tenant {
                return Err(upload_signature(blob_token::TokenError::Invalid));
            }
            let request: CompleteFileUploadRequest = req.payload;
            let upload = MultipartUpload {
                key: payload.key.clone(),
                upload_id: payload.upload_id.clone(),
                expected: Expected {
                    size: payload.size,
                    sha256: payload.sha256.as_hex().to_owned(),
                },
            };
            let parts: Vec<mttx_storage::UploadedPart> = request
                .parts
                .into_iter()
                .map(|part| mttx_storage::UploadedPart {
                    part_number: part.part_number,
                    etag: part.etag,
                })
                .collect();
            state
                .storage
                .multipart_complete(&upload, &parts)
                .await
                .map_err(|error| match error {
                    mttx_storage::Error::HashMismatch { .. }
                    | mttx_storage::Error::SizeMismatch { .. } => problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "hash-mismatch",
                        "the uploaded file did not match its expected hash or size",
                    ),
                    other => internal(format!("complete multipart upload: {other}")),
                })?;
            let info = FileInfo {
                sha256: payload.sha256,
                size: payload.size,
            };
            state
                .depot
                .file_record(&tenant, &info)
                .await
                .map_err(internal)?;
            Ok(Responses::new(info))
        }
    })
}

fn abort_file_upload(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantScopeLayer::<DeploymentsWrite>::new(&state);
    ABORT_FILE_UPLOAD.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let payload =
                blob_token::verify_upload(&state.crypto, &req.path.upload_id, state.now())
                    .map_err(upload_signature)?;
            if payload.tenant != tenant {
                return Err(upload_signature(blob_token::TokenError::Invalid));
            }
            let upload = MultipartUpload {
                key: payload.key,
                upload_id: payload.upload_id,
                expected: Expected {
                    size: payload.size,
                    sha256: payload.sha256.as_hex().to_owned(),
                },
            };
            let _ = state.storage.multipart_abort(&upload).await;
            Ok(Responses::raw(no_content()))
        }
    })
}

fn create_file_downloads(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
    CREATE_FILE_DOWNLOADS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let base_url = state.base_url(&req.raw().headers);
            let request: CreateFileDownloadsRequest = req.payload;
            let missing = state
                .depot
                .missing_files(&tenant, &request.sha256)
                .await
                .map_err(internal)?;
            if let Some(first) = missing.first() {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "file-not-found",
                    format!("file {first} is not stored"),
                ));
            }
            let expires_at = state.now().add_minutes(15);
            let mut downloads = Vec::new();
            for sha256 in request.sha256 {
                let key = file_key(&tenant, &sha256);
                let presigned = state
                    .storage
                    .presign(Presign::Get {
                        key,
                        expires_in: MAX_UPLOAD_URL_TTL,
                    })
                    .await
                    .map_err(|error| internal(format!("presign download: {error}")))?;
                let url = match presigned {
                    Some(request) => request.url,
                    None => {
                        let payload = BlobPayload {
                            kind: "blob".to_owned(),
                            op: BlobOp::Get,
                            tenant: tenant.clone(),
                            sha256: sha256.clone(),
                            size: 0,
                            exp: expires_at.unix_timestamp(),
                        };
                        let token = blob_token::sign_blob(&state.crypto, &payload)
                            .map_err(|error| internal(format!("sign download token: {error}")))?;
                        format!("{base_url}/api/v1/blobs/{token}")
                    }
                };
                downloads.push(DownloadTarget {
                    sha256,
                    url,
                    expires_at,
                });
            }
            Ok(Responses::new(CreateFileDownloadsResponse { downloads }))
        }
    })
}

fn upload_blob(state: Arc<ApiState>) -> Handled<Files> {
    UPLOAD_BLOB.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            if state.storage.kind() == "s3" {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "blob-route-disabled",
                    "this server does not accept blob uploads directly",
                ));
            }
            let payload = blob_token::verify_blob(&state.crypto, &req.path.token, state.now())
                .map_err(blob_signature)?;
            if payload.op != BlobOp::Put {
                return Err(blob_signature(blob_token::TokenError::Invalid));
            }
            let Some(tenant) = state
                .depot
                .tenant_get(&payload.tenant)
                .await
                .map_err(internal)?
            else {
                return Err(tenant_not_found());
            };
            let _ = tenant;
            let key = file_key(&payload.tenant, &payload.sha256);
            let expect = Expected {
                size: payload.size,
                sha256: payload.sha256.as_hex().to_owned(),
            };
            let bridge = futures_util::stream::unfold(req.payload, |mut body| async move {
                match body.chunk().await {
                    Some(Ok(chunk)) => Some((Ok::<Bytes, std::io::Error>(chunk), body)),
                    Some(Err(error)) => Some((Err(std::io::Error::other(error.to_string())), body)),
                    None => None,
                }
            });
            state
                .storage
                .put_verified(&key, bridge.boxed(), expect)
                .await
                .map_err(|error| match error {
                    mttx_storage::Error::HashMismatch { .. }
                    | mttx_storage::Error::SizeMismatch { .. } => problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "hash-mismatch",
                        "the uploaded file did not match its expected hash or size",
                    ),
                    other => internal(format!("store uploaded file: {other}")),
                })?;
            state
                .depot
                .file_record(
                    &payload.tenant,
                    &FileInfo {
                        sha256: payload.sha256,
                        size: payload.size,
                    },
                )
                .await
                .map_err(internal)?;
            Ok(Responses::raw(no_content()))
        }
    })
}

fn download_blob(state: Arc<ApiState>) -> Handled<Files> {
    DOWNLOAD_BLOB.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            if state.storage.kind() == "s3" {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "blob-route-disabled",
                    "this server does not serve blob downloads directly",
                ));
            }
            let payload = blob_token::verify_blob(&state.crypto, &req.path.token, state.now())
                .map_err(blob_signature)?;
            if payload.op != BlobOp::Get {
                return Err(blob_signature(blob_token::TokenError::Invalid));
            }
            let _tenant = state
                .depot
                .tenant_get(&payload.tenant)
                .await
                .map_err(internal)?
                .ok_or_else(tenant_not_found)?;
            let key = file_key(&payload.tenant, &payload.sha256);
            let Some(bytes) = state.storage.get(&key).await.map_err(internal)? else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "file-not-found",
                    "file not found",
                ));
            };
            let response = http::Response::builder()
                .status(StatusCode::OK)
                .header(http::header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(bytes))
                .unwrap_or_else(|_| http::Response::new(Body::empty()));
            Ok(Responses::raw(response))
        }
    })
}
