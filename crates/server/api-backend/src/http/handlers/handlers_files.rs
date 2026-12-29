//! File upload planning, the blob routes for local-filesystem storage, and the helpers deployments use
//! to upload and download files.

use mttx_depot::ObjectKind;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{StreamExt as _, TryStreamExt as _};
use mttx_api::{DOWNLOAD_BLOB, Internal, Issue, Problem, UPLOAD_BLOB};
use mttx_domain::{
    DownloadTarget, FileInfo, MultipartUpload as ApiMultipartUpload, PartUpload, Sha256,
    SingleUpload, TenantId, Timestamp, UploadTarget,
};
use mttx_storage::{Expected, MultipartUpload, PartSpec, Presign};
use ruse::{Errors, Handled, Responses, StatusCode};

use crate::deploy::blob_token::{self, Token, UPLOAD_LIFETIME_DAYS};
use crate::deploy::keys::object_key;
use crate::http::sign_in::auth::PublicLayer;
use crate::http_util::OrInternal as _;
use crate::http_util::{internal, problem, problem_with, tenant_not_found};
use crate::state::ApiState;

/// How long a single-request upload URL works.
const UPLOAD_URL_MINUTES: i64 = 60;
const MAX_UPLOAD_URL_TTL: Duration = Duration::from_secs(60 * 60);
/// How long a download URL works.
const DOWNLOAD_URL_MINUTES: i64 = 15;
const DOWNLOAD_URL_TTL: Duration = Duration::from_secs(15 * 60);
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

pub fn blob_endpoints(state: Arc<ApiState>) -> Vec<Handled<Internal>> {
    vec![upload_blob(Arc::clone(&state)), download_blob(state)]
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

/// A file that needs an upload target, and how it is uploaded.
pub(crate) struct Missing {
    pub(crate) sha256: Sha256,
    pub(crate) size: u64,
    /// The part size and part count, when the file is uploaded in parts.
    pub(crate) layout: Option<(u64, u64)>,
}

/// A multipart upload being prepared for one file.
struct Pending<'a> {
    tenant: &'a TenantId,
    sha256: &'a Sha256,
    size: u64,
    upload: &'a MultipartUpload,
    expires_at: Timestamp,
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
                .store
                .storage
                .head(&object_key(tenant, ObjectKind::File, &sha256))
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
                let key = object_key(tenant, ObjectKind::File, &file.sha256);
                let expect = Expected {
                    size: file.size,
                    sha256: file.sha256.as_hex().to_owned(),
                };
                let outcome = state.store.storage.multipart_finalize(&key, &expect).await;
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
    let token =
        blob_token::verify(&state.secrets.crypto, token, state.now()).map_err(blob_signature)?;
    state
        .store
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

/// Plans how each file that storage lacks is uploaded. Refuses a file storage can't take, before
/// anything is stored.
pub(crate) fn plan_uploads(
    state: &ApiState,
    missing: &[FileInfo],
) -> Result<Vec<Missing>, Errors<()>> {
    let s3 = state.store.storage.kind() == "s3";
    missing
        .iter()
        .map(|file| {
            if s3 && file.size > S3_MAX_FILE_SIZE {
                return Err(problem(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "file-too-large",
                    format!("file {} is larger than 5 TiB", file.sha256),
                ));
            }
            let layout = multipart_layout(s3, file.size);
            if layout.is_some_and(|(_, count)| count > MAX_PARTS) {
                return Err(problem(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "file-too-large",
                    format!("file {} needs more than {MAX_PARTS} parts", file.sha256),
                ));
            }
            Ok(Missing {
                sha256: file.sha256.clone(),
                size: file.size,
                layout,
            })
        })
        .collect()
}

/// The upload target for each planned file, in order.
pub(crate) async fn upload_targets(
    state: &ApiState,
    tenant: &TenantId,
    planned: Vec<Missing>,
) -> Result<Vec<UploadTarget>, Errors<()>> {
    let now = state.now();
    futures_util::stream::iter(planned)
        .map(|missing| {
            let tenant = tenant.clone();
            async move { upload_target(state, &tenant, missing, now).await }
        })
        .buffered(STORAGE_CHECKS)
        .try_collect()
        .await
        .map_err(internal)
}

/// Each distinct file once, keeping the first size seen for its hash.
pub(crate) fn unique_files(files: &[FileInfo]) -> Vec<FileInfo> {
    let mut seen: BTreeMap<&Sha256, ()> = BTreeMap::new();
    files
        .iter()
        .filter(|file| seen.insert(&file.sha256, ()).is_none())
        .cloned()
        .collect()
}

/// The problem for files a deployment references that storage doesn't hold yet.
pub(crate) fn missing_files<L: ruse::ResponseSet>(missing: &[FileInfo]) -> Errors<L> {
    let issues = missing
        .iter()
        .map(|file| {
            Issue::error(
                "missing-file",
                String::new(),
                format!(
                    "file {} ({} bytes) has not been uploaded",
                    file.sha256, file.size
                ),
            )
        })
        .collect();
    let list = missing
        .iter()
        .map(|file| file.sha256.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    problem_with(
        Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "missing-files",
            format!("the configuration references missing files: {list}"),
        )
        .with_issues(issues),
        &[],
    )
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

    let key = object_key(tenant, ObjectKind::File, &sha256);
    state
        .store
        .storage
        .multipart_abort_pending(&key)
        .await
        .map_err(|error| format!("discard earlier upload: {error}"))?;
    let upload = state
        .store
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
        .store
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
                &state.secrets.crypto,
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
                format!("{}/internal/blobs/{token}", state.base_url()),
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
    let expires_at = now.add_minutes(UPLOAD_URL_MINUTES);
    let presigned = state
        .store
        .storage
        .presign(Presign::Put {
            key: object_key(tenant, ObjectKind::File, &sha256),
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
                &state.secrets.crypto,
                &Token::Put {
                    tenant: tenant.clone(),
                    sha256: sha256.clone(),
                    size,
                    exp: expires_at.unix_timestamp(),
                },
            )
            .map_err(|error| format!("sign upload token: {error}"))?;
            (
                format!("{}/internal/blobs/{token}", state.base_url()),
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

/// A URL that downloads a stored file for 15 minutes: a presigned storage URL,
/// or a signed blob route URL when storage can't presign.
pub(crate) async fn download_url(
    state: &ApiState,
    tenant: &TenantId,
    sha256: &Sha256,
) -> Result<DownloadTarget, String> {
    let expires_at = state.now().add_minutes(DOWNLOAD_URL_MINUTES);
    let presigned = state
        .store
        .storage
        .presign(Presign::Get {
            key: object_key(tenant, ObjectKind::File, sha256),
            expires_in: DOWNLOAD_URL_TTL,
        })
        .await
        .map_err(|error| format!("presign download: {error}"))?;
    let url = match presigned {
        Some(request) => request.url,
        None => {
            let token = blob_token::sign(
                &state.secrets.crypto,
                &Token::Get {
                    tenant: tenant.clone(),
                    sha256: sha256.clone(),
                    exp: expires_at.unix_timestamp(),
                },
            )
            .map_err(|error| format!("sign download token: {error}"))?;
            format!("{}/internal/blobs/{token}", state.base_url())
        }
    };
    Ok(DownloadTarget {
        sha256: sha256.clone(),
        url,
        expires_at,
    })
}

fn upload_blob(state: Arc<ApiState>) -> Handled<Internal> {
    UPLOAD_BLOB.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            if state.store.storage.kind() == "s3" {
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
                        .store
                        .storage
                        .put_verified(
                            &object_key(&tenant, ObjectKind::File, &sha256),
                            body.boxed(),
                            expect,
                        )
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
                        key: object_key(&tenant, ObjectKind::File, &sha256),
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
                        .store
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

fn download_blob(state: Arc<ApiState>) -> Handled<Internal> {
    DOWNLOAD_BLOB.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            if state.store.storage.kind() == "s3" {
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
            let key = object_key(&tenant, ObjectKind::File, &sha256);
            let Some(bytes) = state.store.storage.get(&key).await.or_internal()? else {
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
