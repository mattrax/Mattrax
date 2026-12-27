//! File upload, download and blob route handlers.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{StreamExt as _, TryStreamExt as _};
use mttx_api::{
    CREATE_FILE_DOWNLOADS, CREATE_FILE_UPLOADS, CreateFileDownloadsRequest,
    CreateFileDownloadsResponse, CreateFileUploadsResponse, DOWNLOAD_BLOB, DeploymentsRead,
    DeploymentsWrite, Files, UPLOAD_BLOB,
};
use mttx_domain::{
    DownloadTarget, FileInfo, MultipartUpload as ApiMultipartUpload, PartUpload, Sha256,
    SingleUpload, TenantId, Timestamp, UploadTarget,
};
use mttx_storage::{Expected, MultipartUpload, PartSpec, Presign};
use ruse::{Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{PublicLayer, TenantLayer, internal, problem, tenant_not_found};
use crate::blob_token::{self, Token};
use crate::http_util::OrInternal as _;
use crate::state::{ApiState, file_key};

const MAX_FILES_PER_REQUEST: usize = 1000;
const MAX_UPLOAD_URL_TTL: Duration = Duration::from_secs(15 * 60);
/// How long a multipart upload's part URLs stay valid, and how long an unfinished
/// upload is kept before the purge discards it.
pub(crate) const UPLOAD_LIFETIME_DAYS: i64 = 1;
const S3_MAX_FILE_SIZE: u64 = 5 * 1024 * 1024 * 1024 * 1024; // 5 TiB
const S3_SINGLE_LIMIT: u64 = 5 * 1024 * 1024 * 1024; // 5 GiB
const MIN_PART_SIZE: u64 = 5 * 1024 * 1024;
const TARGET_PART_SIZE: u64 = 64 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;
const MAX_PARTS: u64 = 10_000;
/// Files larger than this are uploaded in parts on filesystem and memory storage.
const LOCAL_MULTIPART_THRESHOLD: u64 = 8 * MIB;
const LOCAL_PART_SIZE: u64 = 4 * MIB;
const STORAGE_CHECKS: usize = 16;
const PART_SIGNINGS: usize = 8;

pub fn files(state: Arc<ApiState>) -> Group<Files> {
    Group::<Files>::new()
        .annotate(OpenAPI::Description(
            "Upload and download files referenced by configuration, such as installers and certificates.",
        ))
        .with(create_file_uploads(Arc::clone(&state)))
        .with(create_file_downloads(Arc::clone(&state)))
        .with(upload_blob(Arc::clone(&state)))
        .with(download_blob(state))
}

/// The part size and part count for uploading a file of `size` bytes in parts,
/// or None when the file is uploaded whole. S3 uses its own limits; filesystem
/// and memory storage split larger files into fixed-size parts.
fn multipart_layout(s3: bool, size: u64) -> Option<(u64, u64)> {
    let part_size = if s3 {
        if size <= S3_SINGLE_LIMIT {
            return None;
        }
        TARGET_PART_SIZE
            .max(size.div_ceil(MAX_PARTS))
            .div_ceil(MIB)
            .saturating_mul(MIB)
            .max(MIN_PART_SIZE)
    } else {
        if size <= LOCAL_MULTIPART_THRESHOLD {
            return None;
        }
        LOCAL_PART_SIZE
    };
    Some((part_size, size.div_ceil(part_size)))
}

/// The size of part `part_number` (1-based) of a `size`-byte file cut into `part_size` parts.
fn part_len(size: u64, part_size: u64, part_number: u32) -> u64 {
    let offset = u64::from(part_number - 1) * part_size;
    part_size.min(size.saturating_sub(offset))
}

/// A file the manifest asks the client to upload.
struct Missing {
    sha256: Sha256,
    size: u64,
    /// The part size and part count, when the file is uploaded in parts.
    layout: Option<(u64, u64)>,
}

/// A multipart upload being prepared for one file.
struct Pending<'a> {
    tenant: &'a TenantId,
    sha256: &'a Sha256,
    size: u64,
    upload: &'a MultipartUpload,
    expires_at: Timestamp,
}

/// The size of every file stored for `tenant`, keyed by storage key.
async fn stored_sizes_by_key(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<BTreeMap<String, u64>, String> {
    let prefix = format!("tenants/{tenant}/files/sha256/");
    let files = state
        .storage
        .list(&prefix)
        .await
        .map_err(|error| format!("list stored files: {error}"))?;
    Ok(files
        .into_iter()
        .map(|file| (file.key, file.size))
        .collect())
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

/// Assembles the referenced files that were uploaded in parts but are not
/// stored yet, checking each against its expected hash and size. A file whose
/// parts are incomplete is left as it is, so the caller reports it missing.
pub(crate) async fn finalize_uploads(
    state: &ApiState,
    tenant: &TenantId,
    files: &[FileInfo],
) -> Result<(), Errors<()>> {
    let missing = missing_in_storage(state, tenant, files)
        .await
        .map_err(internal)?;
    let outcomes: Vec<(FileInfo, Result<bool, mttx_storage::Error>)> =
        futures_util::stream::iter(missing)
            .map(|file| async move {
                let key = file_key(tenant, &file.sha256);
                let expect = Expected {
                    size: file.size,
                    sha256: file.sha256.as_hex().to_owned(),
                };
                let outcome = state.storage.multipart_finalize(&key, &expect).await;
                (file, outcome)
            })
            .buffered(STORAGE_CHECKS)
            .collect()
            .await;

    for (file, outcome) in outcomes {
        match outcome {
            Ok(_) | Err(mttx_storage::Error::InvalidArgument { .. }) => {}
            Err(
                mttx_storage::Error::SizeMismatch { .. } | mttx_storage::Error::HashMismatch { .. },
            ) => {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "hash-mismatch",
                    format!(
                        "file {} ({} bytes) was uploaded with different content than its hash and size; upload it again",
                        file.sha256, file.size
                    ),
                ));
            }
            Err(error) => {
                return Err(internal(format!("assemble file {}: {error}", file.sha256)));
            }
        }
    }
    Ok(())
}

/// The hashes storage holds no object for.
pub(crate) async fn missing_hashes(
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
) -> Result<Token, Errors<L>> {
    let token = blob_token::verify(&state.crypto, token, state.now()).map_err(blob_signature)?;
    state
        .depot
        .tenant_get(token.tenant())
        .await
        .or_internal()?
        .ok_or_else(tenant_not_found)?;
    Ok(token)
}

fn blob_signature<L: ruse::ResponseSet>(token_error: blob_token::TokenError) -> Errors<L> {
    problem(
        StatusCode::FORBIDDEN,
        "invalid-blob-token",
        token_error.detail(),
    )
}

/// A storage error, where a hash or size mismatch is the client's fault.
fn storage_failure<L: ruse::ResponseSet>(
    context: &str,
) -> impl FnOnce(mttx_storage::Error) -> Errors<L> + '_ {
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
    let layer = TenantLayer::<DeploymentsWrite>::new(&state);
    CREATE_FILE_UPLOADS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let request = req.payload;
            if request.files.len() > MAX_FILES_PER_REQUEST {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-request",
                    format!("at most {MAX_FILES_PER_REQUEST} files can be queried at once"),
                ));
            }
            let s3 = state.storage.kind() == "s3";

            // Deduplicate by hash, keeping the first size.
            let mut specs: BTreeMap<Sha256, u64> = BTreeMap::new();
            for file in request.files {
                if s3 && file.size > S3_MAX_FILE_SIZE {
                    return Err(problem(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "file-too-large",
                        format!("file {} is larger than 5 TiB", file.sha256),
                    ));
                }
                specs.entry(file.sha256).or_insert(file.size);
            }

            let stored = stored_sizes_by_key(&state, &tenant)
                .await
                .map_err(internal)?;
            let mut existing = Vec::new();
            let mut missing = Vec::new();
            for (sha256, size) in specs {
                if stored.get(&file_key(&tenant, &sha256)) == Some(&size) {
                    existing.push(FileInfo { sha256, size });
                    continue;
                }
                let layout = multipart_layout(s3, size);
                if layout.is_some_and(|(_, count)| count > MAX_PARTS) {
                    return Err(problem(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "file-too-large",
                        format!("file {sha256} needs more than {MAX_PARTS} parts"),
                    ));
                }
                missing.push(Missing {
                    sha256,
                    size,
                    layout,
                });
            }

            let now = state.now();
            let state: &ApiState = &state;
            let uploads: Vec<UploadTarget> = futures_util::stream::iter(missing)
                .map(|missing| {
                    let tenant = tenant.clone();
                    async move { upload_target(state, &tenant, missing, now).await }
                })
                .buffered(STORAGE_CHECKS)
                .try_collect()
                .await
                .map_err(internal)?;

            Ok(Responses::new(CreateFileUploadsResponse {
                existing,
                uploads,
            }))
        }
    })
}

/// The upload target for one missing file: a single URL, or a multipart upload
/// whose URLs cover every part. Any earlier incomplete upload of the file is discarded.
async fn upload_target(
    state: &ApiState,
    tenant: &TenantId,
    missing: Missing,
    now: Timestamp,
) -> Result<UploadTarget, String> {
    let Missing {
        sha256,
        size,
        layout,
    } = missing;
    let Some((part_size, part_count)) = layout else {
        return single_target(state, tenant, sha256, size, now).await;
    };

    let key = file_key(tenant, &sha256);
    state
        .storage
        .multipart_abort_pending(&key)
        .await
        .map_err(|error| format!("discard earlier upload: {error}"))?;
    let upload = state
        .storage
        .multipart_create(
            &key,
            Expected {
                size,
                sha256: sha256.as_hex().to_owned(),
            },
            now,
        )
        .await
        .map_err(|error| format!("start multipart upload: {error}"))?;

    let expires_at = now.add_days(UPLOAD_LIFETIME_DAYS);
    let part_count = u32::try_from(part_count).map_err(|error| error.to_string())?;
    let pending = Pending {
        tenant,
        sha256: &sha256,
        size,
        upload: &upload,
        expires_at,
    };
    let pending_ref = &pending;
    let parts: Vec<PartUpload> = futures_util::stream::iter(1..=part_count)
        .map(|part_number| async move {
            let len = part_len(pending_ref.size, part_size, part_number);
            part_upload(state, pending_ref, part_number, len).await
        })
        .buffered(PART_SIGNINGS)
        .try_collect()
        .await?;

    Ok(UploadTarget::Multipart(ApiMultipartUpload {
        sha256,
        size,
        part_size,
        part_count,
        parts,
        expires_at,
    }))
}

/// The URL for one part of a pending multipart upload.
async fn part_upload(
    state: &ApiState,
    pending: &Pending<'_>,
    part_number: u32,
    part_len: u64,
) -> Result<PartUpload, String> {
    let presigned = state
        .storage
        .presign_part(
            pending.upload,
            PartSpec {
                part_number,
                size: part_len,
                sha256: String::new(),
            },
        )
        .await
        .map_err(|error| format!("presign part {part_number}: {error}"))?;
    let (url, headers) = match presigned {
        Some(request) => (request.url, request.headers),
        None => {
            let token = blob_token::sign(
                &state.crypto,
                &Token::Part {
                    tenant: pending.tenant.clone(),
                    sha256: pending.sha256.clone(),
                    size: pending.size,
                    upload_id: pending.upload.upload_id.clone(),
                    part_number,
                    part_size: part_len,
                    exp: pending.expires_at.unix_timestamp(),
                },
            )
            .map_err(|error| format!("sign part token: {error}"))?;
            (
                format!("{}/api/v1/blobs/{token}", state.base_url()),
                BTreeMap::new(),
            )
        }
    };
    Ok(PartUpload {
        part_number,
        url,
        headers,
        expires_at: pending.expires_at,
    })
}

/// The single-request upload target for a file: a presigned URL, or a signed blob route URL.
async fn single_target(
    state: &ApiState,
    tenant: &TenantId,
    sha256: Sha256,
    size: u64,
    now: Timestamp,
) -> Result<UploadTarget, String> {
    let expires_at = now.add_minutes(15);
    let presigned = state
        .storage
        .presign(Presign::Put {
            key: file_key(tenant, &sha256),
            size,
            sha256: sha256.as_hex().to_owned(),
            expires_in: MAX_UPLOAD_URL_TTL,
        })
        .await
        .map_err(|error| format!("presign upload: {error}"))?;
    let (url, headers) = match presigned {
        Some(request) => (request.url, request.headers),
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
            .map_err(|error| format!("sign upload token: {error}"))?;
            (
                format!("{}/api/v1/blobs/{token}", state.base_url()),
                BTreeMap::new(),
            )
        }
    };
    Ok(UploadTarget::Single(SingleUpload {
        sha256,
        url,
        headers,
        expires_at,
    }))
}

fn create_file_downloads(state: Arc<ApiState>) -> Handled<Files> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    CREATE_FILE_DOWNLOADS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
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
            let mut downloads = Vec::new();
            for sha256 in &request.sha256 {
                downloads.push(
                    download_url(&state, &tenant, sha256)
                        .await
                        .map_err(internal)?,
                );
            }
            Ok(Responses::new(CreateFileDownloadsResponse { downloads }))
        }
    })
}

/// A URL that downloads a stored file for 15 minutes: a presigned storage URL,
/// or a signed blob route URL when storage can't presign.
pub(crate) async fn download_url(
    state: &ApiState,
    tenant: &TenantId,
    sha256: &Sha256,
) -> Result<DownloadTarget, String> {
    let expires_at = state.now().add_minutes(15);
    let presigned = state
        .storage
        .presign(Presign::Get {
            key: file_key(tenant, sha256),
            expires_in: MAX_UPLOAD_URL_TTL,
        })
        .await
        .map_err(|error| format!("presign download: {error}"))?;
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
            .map_err(|error| format!("sign download token: {error}"))?;
            format!("{}/api/v1/blobs/{token}", state.base_url())
        }
    };
    Ok(DownloadTarget {
        sha256: sha256.clone(),
        url,
        expires_at,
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
            let token = verified_blob(&state, &req.path.token).await?;
            let body = futures_util::stream::unfold(req.payload, |mut body| async move {
                match body.chunk().await {
                    Some(Ok(chunk)) => Some((Ok::<Bytes, std::io::Error>(chunk), body)),
                    Some(Err(error)) => Some((Err(std::io::Error::other(error.to_string())), body)),
                    None => None,
                }
            });
            match token {
                Token::Put {
                    tenant,
                    sha256,
                    size,
                    ..
                } => {
                    let expect = Expected {
                        size,
                        sha256: sha256.as_hex().to_owned(),
                    };
                    state
                        .storage
                        .put_verified(&file_key(&tenant, &sha256), body.boxed(), expect)
                        .await
                        .map_err(storage_failure("store uploaded file"))?;
                }
                Token::Part {
                    tenant,
                    sha256,
                    size,
                    upload_id,
                    part_number,
                    part_size,
                    ..
                } => {
                    if part_size == 0 || part_size > size {
                        return Err(blob_signature(blob_token::TokenError::Invalid));
                    }
                    let upload = MultipartUpload {
                        key: file_key(&tenant, &sha256),
                        upload_id,
                        expected: Expected {
                            size,
                            sha256: sha256.as_hex().to_owned(),
                        },
                    };
                    let part = PartSpec {
                        part_number,
                        size: part_size,
                        sha256: String::new(),
                    };
                    state
                        .storage
                        .multipart_put_part(&upload, part, body.boxed())
                        .await
                        .map_err(|error| match error {
                            mttx_storage::Error::NotFound { .. } => problem(
                                StatusCode::NOT_FOUND,
                                "upload-not-found",
                                "this upload was discarded or never started; request a new upload",
                            ),
                            other => storage_failure("store uploaded part")(other),
                        })?;
                }
                Token::Get { .. } => {
                    return Err(blob_signature(blob_token::TokenError::Invalid));
                }
            }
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
                    "the file for this download link is not stored",
                ));
            };
            Ok(Responses::new(bytes))
        }
    })
}
