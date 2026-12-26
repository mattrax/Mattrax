//! File upload, download and blob route handlers.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{StreamExt as _, TryStreamExt as _};
use mttx_api::{
    ABORT_FILE_UPLOAD, COMPLETE_FILE_UPLOAD, CREATE_FILE_DOWNLOADS, CREATE_FILE_UPLOAD_PARTS,
    CREATE_FILE_UPLOADS, CompleteFileUploadRequest, CreateFileDownloadsRequest,
    CreateFileDownloadsResponse, CreateFileUploadPartsRequest, CreateFileUploadPartsResponse,
    CreateFileUploadsResponse, DOWNLOAD_BLOB, DeploymentsRead, DeploymentsWrite, Files,
    UPLOAD_BLOB,
};
use mttx_domain::{
    DownloadTarget, FileInfo, MultipartUpload as ApiMultipartUpload, PartUpload, Sha256,
    SingleUpload, TenantId, Timestamp, UploadTarget,
};
use mttx_storage::{Expected, MultipartUpload, PartSpec, Presign};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{PublicLayer, TenantPermissionLayer, internal, problem, tenant_not_found};
use crate::blob_token::{self, Token};
use crate::http_util::OrInternal as _;
use crate::state::{ApiState, file_key};

const MAX_FILES_PER_REQUEST: usize = 1000;
const MAX_UPLOAD_URL_TTL: Duration = Duration::from_secs(15 * 60);
const S3_MAX_FILE_SIZE: u64 = 5 * 1024 * 1024 * 1024 * 1024; // 5 TiB
const S3_SINGLE_LIMIT: u64 = 5 * 1024 * 1024 * 1024; // 5 GiB
const MIN_PART_SIZE: u64 = 5 * 1024 * 1024;
const TARGET_PART_SIZE: u64 = 64 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;
const EMBEDDED_PARTS: u32 = 100;
const STORAGE_CHECKS: usize = 16;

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

/// A verified multipart upload: the file it stores, its part size and the storage upload receiving its parts.
struct VerifiedUpload {
    sha256: Sha256,
    size: u64,
    part_size: u64,
    upload: MultipartUpload,
}

/// Verify a multipart upload token for `tenant` and the upload it names.
fn verified_upload<L: ruse::ResponseSet>(
    state: &ApiState,
    token: &str,
    tenant: &TenantId,
) -> Result<VerifiedUpload, ruse::Errors<L>> {
    let Token::Upload {
        tenant: signed,
        sha256,
        size,
        upload_id,
        part_size,
        ..
    } = blob_token::verify(&state.crypto, token, state.now()).map_err(upload_signature)?
    else {
        return Err(upload_signature(blob_token::TokenError::Invalid));
    };
    if &signed != tenant {
        return Err(upload_signature(blob_token::TokenError::Invalid));
    }
    Ok(VerifiedUpload {
        upload: storage_upload(&signed, &sha256, size, upload_id),
        sha256,
        size,
        part_size,
    })
}

fn storage_upload(
    tenant: &TenantId,
    sha256: &Sha256,
    size: u64,
    upload_id: String,
) -> MultipartUpload {
    MultipartUpload {
        key: file_key(tenant, sha256),
        upload_id,
        expected: Expected {
            size,
            sha256: sha256.as_hex().to_owned(),
        },
    }
}

/// Presign one part of a multipart upload of `size` bytes. Every part but the last is `part_size` bytes.
async fn presign_part<L: ruse::ResponseSet>(
    state: &ApiState,
    upload: &MultipartUpload,
    size: u64,
    part_size: u64,
    part_number: u32,
    expires_at: Timestamp,
) -> Result<PartUpload, ruse::Errors<L>> {
    let part_count = size.div_ceil(part_size);
    let part_size = if u64::from(part_number) == part_count {
        size - part_size * (part_count - 1)
    } else {
        part_size
    };
    let signed = state
        .storage
        .presign_part(
            upload,
            PartSpec {
                part_number,
                size: part_size,
                sha256: String::new(),
            },
        )
        .await
        .map_err(|error| internal(format!("presign part: {error}")))?;
    Ok(PartUpload {
        part_number,
        url: signed.url,
        headers: headers_to_map(signed.headers.into_iter().collect::<Vec<_>>()),
        expires_at,
    })
}

/// The stored size of each hash in the tenant's storage, in order; `None` where storage has no object.
async fn stored_sizes(
    state: &ApiState,
    tenant: &TenantId,
    hashes: Vec<Sha256>,
) -> Result<Vec<Option<u64>>, String> {
    futures_util::stream::iter(hashes)
        .map(|sha256| async move {
            state
                .storage
                .head(&file_key(tenant, &sha256))
                .await
                .map_err(|error| format!("check stored file: {error}"))
        })
        .buffered(STORAGE_CHECKS)
        .try_collect()
        .await
}

/// The files whose object storage does not hold with the expected size.
pub(crate) async fn missing_in_storage(
    state: &ApiState,
    tenant: &TenantId,
    files: &[FileInfo],
) -> Result<Vec<FileInfo>, String> {
    let sizes = stored_sizes(
        state,
        tenant,
        files.iter().map(|file| file.sha256.clone()).collect(),
    )
    .await?;
    Ok(files
        .iter()
        .zip(sizes)
        .filter(|(file, size)| *size != Some(file.size))
        .map(|(file, _)| file.clone())
        .collect())
}

/// The hashes storage holds no object for.
async fn missing_hashes(
    state: &ApiState,
    tenant: &TenantId,
    hashes: &[Sha256],
) -> Result<Vec<Sha256>, String> {
    let sizes = stored_sizes(state, tenant, hashes.to_vec()).await?;
    Ok(hashes
        .iter()
        .zip(sizes)
        .filter(|(_, size)| size.is_none())
        .map(|(sha256, _)| sha256.clone())
        .collect())
}

/// Verify a blob URL token and check its tenant still exists.
async fn verified_blob<L: ruse::ResponseSet>(
    state: &ApiState,
    token: &str,
) -> Result<Token, ruse::Errors<L>> {
    let token = blob_token::verify(&state.crypto, token, state.now()).map_err(blob_signature)?;
    state
        .depot
        .tenant_get(token.tenant())
        .await
        .or_internal()?
        .ok_or_else(tenant_not_found)?;
    Ok(token)
}

/// A storage error, where a hash or size mismatch is the client's fault.
fn storage_failure<L: ruse::ResponseSet>(
    context: &str,
) -> impl FnOnce(mttx_storage::Error) -> ruse::Errors<L> {
    move |error| match error {
        mttx_storage::Error::HashMismatch { .. } | mttx_storage::Error::SizeMismatch { .. } => {
            problem(
                StatusCode::UNPROCESSABLE_ENTITY,
                "hash-mismatch",
                "the uploaded file did not match its expected hash or size",
            )
        }
        other => internal(format!("{context}: {other}")),
    }
}

fn create_file_uploads(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantPermissionLayer::<DeploymentsWrite>::new(&state);
    CREATE_FILE_UPLOADS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let base_url = state.base_url();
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

            let requested: Vec<FileInfo> = specs
                .into_iter()
                .map(|(sha256, size)| FileInfo { sha256, size })
                .collect();
            let missing = missing_in_storage(&state, &tenant, &requested)
                .await
                .map_err(internal)?;

            let now = state.now();
            let expires_at = now.add_minutes(15);
            let mut uploads = Vec::new();

            for FileInfo { sha256, size } in missing {
                let key = file_key(&tenant, &sha256);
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
                    let upload =
                        storage_upload(&tenant, &sha256, size, multipart.upload_id.clone());
                    let mut parts = Vec::new();
                    for part_number in 1..=part_count_u32.min(EMBEDDED_PARTS) {
                        parts.push(
                            presign_part(&state, &upload, size, part_size, part_number, expires_at)
                                .await?,
                        );
                    }
                    let token = blob_token::sign(
                        &state.crypto,
                        &Token::Upload {
                            tenant: tenant.clone(),
                            sha256: sha256.clone(),
                            size,
                            upload_id: multipart.upload_id,
                            part_size,
                            exp: upload_expires.unix_timestamp(),
                        },
                    )
                    .map_err(|error| internal(format!("sign upload token: {error}")))?;
                    uploads.push(UploadTarget::Multipart(ApiMultipartUpload {
                        sha256,
                        size,
                        upload_id: token,
                        part_size,
                        part_count: part_count_u32,
                        parts,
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
                            let token = blob_token::sign(
                                &state.crypto,
                                &Token::Put {
                                    tenant: tenant.clone(),
                                    sha256: sha256.clone(),
                                    size,
                                    exp: expires_at.unix_timestamp(),
                                },
                            )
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
    let layer = TenantPermissionLayer::<DeploymentsWrite>::new(&state);
    CREATE_FILE_UPLOAD_PARTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let verified = verified_upload(&state, &req.path.upload_id, &req.path.tenant)?;
            let request: CreateFileUploadPartsRequest = req.payload;
            if request.parts.len() > MAX_FILES_PER_REQUEST {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-request",
                    format!("at most {MAX_FILES_PER_REQUEST} parts can be queried at once"),
                ));
            }
            let part_count = verified.size.div_ceil(verified.part_size);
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
                parts.push(
                    presign_part(
                        &state,
                        &verified.upload,
                        verified.size,
                        verified.part_size,
                        part_number,
                        expires_at,
                    )
                    .await?,
                );
            }
            Ok(Responses::new(CreateFileUploadPartsResponse { parts }))
        }
    })
}

fn complete_file_upload(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantPermissionLayer::<DeploymentsWrite>::new(&state);
    COMPLETE_FILE_UPLOAD.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let verified = verified_upload(&state, &req.path.upload_id, &tenant)?;
            let request: CompleteFileUploadRequest = req.payload;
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
                .multipart_complete(&verified.upload, &parts)
                .await
                .map_err(storage_failure("complete multipart upload"))?;
            Ok(Responses::new(FileInfo {
                sha256: verified.sha256,
                size: verified.size,
            }))
        }
    })
}

fn abort_file_upload(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantPermissionLayer::<DeploymentsWrite>::new(&state);
    ABORT_FILE_UPLOAD.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let verified = verified_upload(&state, &req.path.upload_id, &req.path.tenant)?;
            let _ = state.storage.multipart_abort(&verified.upload).await;
            Ok(Responses::new(()))
        }
    })
}

fn create_file_downloads(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantPermissionLayer::<DeploymentsRead>::new(&state);
    CREATE_FILE_DOWNLOADS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let base_url = state.base_url();
            let request: CreateFileDownloadsRequest = req.payload;
            let missing = missing_hashes(&state, &tenant, &request.sha256)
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
                        let token = blob_token::sign(
                            &state.crypto,
                            &Token::Get {
                                tenant: tenant.clone(),
                                sha256: sha256.clone(),
                                exp: expires_at.unix_timestamp(),
                            },
                        )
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
            let Token::Put {
                tenant,
                sha256,
                size,
                ..
            } = verified_blob(&state, &req.path.token).await?
            else {
                return Err(blob_signature(blob_token::TokenError::Invalid));
            };
            let key = file_key(&tenant, &sha256);
            let expect = Expected {
                size,
                sha256: sha256.as_hex().to_owned(),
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
                .map_err(storage_failure("store uploaded file"))?;
            Ok(Responses::new(()))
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
            let Token::Get { tenant, sha256, .. } = verified_blob(&state, &req.path.token).await?
            else {
                return Err(blob_signature(blob_token::TokenError::Invalid));
            };
            let key = file_key(&tenant, &sha256);
            let Some(bytes) = state.storage.get(&key).await.or_internal()? else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "file-not-found",
                    "file not found",
                ));
            };
            Ok(Responses::new(bytes))
        }
    })
}
