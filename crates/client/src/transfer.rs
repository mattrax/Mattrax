//! Asset transfer: presigned uploads and downloads, through the egress and files seams.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt as _;
use http::Method;
use http::header::{CONTENT_LENGTH, HeaderName, HeaderValue};
use mttx_api::{CreateFileUploadsRequest, FileUploadSpec, TenantPath};
use mttx_config::AssetPath;
use mttx_domain::{MultipartUpload, PartUpload, Sha256, SingleUpload, TenantId, UploadTarget};
use mttx_egress::{Policy, Request, Response};

use crate::client::{Client, parse_url};
use crate::context::Context;
use crate::error::Error;
use crate::files::Mode;

/// Upload every asset that the server does not already have.
pub async fn upload_assets(
    client: &mut Client,
    tenant: &TenantId,
    assets: &[AssetPath],
    jobs: usize,
) -> Result<(), Error> {
    if assets.is_empty() {
        return Ok(());
    }
    let jobs = jobs.max(1);
    let paths: BTreeMap<Sha256, PathBuf> = assets
        .iter()
        .map(|asset| (asset.file.sha256.clone(), asset.path.clone()))
        .collect();
    let specs: Vec<FileUploadSpec> = assets
        .iter()
        .map(|asset| FileUploadSpec {
            sha256: asset.file.sha256.clone(),
            size: asset.file.size,
        })
        .collect();
    let response = client
        .create_file_uploads(
            TenantPath {
                tenant: tenant.clone(),
            },
            CreateFileUploadsRequest { files: specs },
        )
        .await?;
    if response.uploads.is_empty() {
        return Ok(());
    }

    let context = client.context().clone();
    let mut single = Vec::new();
    let mut multipart = Vec::new();
    for target in response.uploads {
        match target {
            UploadTarget::Single(upload) => single.push(upload),
            UploadTarget::Multipart(upload) => multipart.push(upload),
        }
    }

    let results: Vec<Result<(), Error>> = futures_util::stream::iter(single)
        .map(|upload| {
            let context = context.clone();
            let paths = paths.clone();
            async move { upload_single(&context, &paths, upload).await }
        })
        .buffer_unordered(jobs)
        .collect()
        .await;
    for result in results {
        result?;
    }

    for upload in multipart {
        upload_multipart(&context, &paths, upload, jobs).await?;
    }
    Ok(())
}

/// The local file for an asset the server asked to upload.
fn local_path(paths: &BTreeMap<Sha256, PathBuf>, sha256: &Sha256) -> Result<PathBuf, Error> {
    paths
        .get(sha256)
        .cloned()
        .ok_or_else(|| Error::Other(format!("no local path for {sha256}")))
}

fn read_local(context: &Context, path: &Path) -> Result<Bytes, Error> {
    context
        .files
        .read(path)
        .map(Bytes::from)
        .map_err(|error| Error::Other(format!("could not read '{}': {error}", path.display())))
}

/// Attempts per `PUT`: the first try and two retries.
const ATTEMPTS: u32 = 3;

/// Wait before retry `attempt` (0-based): 250ms, 500ms, 1s, ...
async fn backoff(attempt: u32) {
    tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
}

/// Add a presigned request's signed headers, plus content-length when the
/// signature didn't cover it.
fn apply_headers(
    request: &mut Request,
    headers: &BTreeMap<String, String>,
    size: u64,
) -> Result<(), Error> {
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| Error::Other(format!("invalid upload header '{name}': {error}")))?;
        request.headers.insert(name, header_value(value)?);
    }
    if !headers
        .keys()
        .any(|key| key.eq_ignore_ascii_case("content-length"))
    {
        request
            .headers
            .insert(CONTENT_LENGTH, header_value(&size.to_string())?);
    }
    Ok(())
}

fn header_value(value: &str) -> Result<HeaderValue, Error> {
    HeaderValue::from_str(value)
        .map_err(|error| Error::Other(format!("invalid header value: {error}")))
}

async fn send_put(
    context: &Context,
    url: &str,
    headers: &BTreeMap<String, String>,
    body: Bytes,
) -> Result<Response, Error> {
    let size = u64::try_from(body.len()).unwrap_or(u64::MAX);
    let mut request = Request::new(Method::PUT, parse_url(url)?);
    apply_headers(&mut request, headers, size)?;
    request.body = body;
    context
        .egress
        .send(Policy::Trusted, request)
        .await
        .map_err(Error::Http)
}

/// `PUT`s `body` to `url`, retrying server errors and transport failures.
/// Returns the last response, which may still be an error status.
async fn put_with_retry(
    context: &Context,
    url: &str,
    headers: &BTreeMap<String, String>,
    body: Bytes,
) -> Result<Response, Error> {
    let mut attempt = 0;
    loop {
        let result = send_put(context, url, headers, body.clone()).await;
        attempt += 1;
        let retryable = match &result {
            Ok(response) => response.status.is_server_error(),
            Err(_) => true,
        };
        if !retryable || attempt == ATTEMPTS {
            return result;
        }
        backoff(attempt - 1).await;
    }
}

/// Fails with `label`, the status and the body unless `response` is a success.
fn expect_success(response: Response, label: &str) -> Result<Response, Error> {
    if response.status.is_success() {
        return Ok(response);
    }
    Err(Error::Other(format!(
        "{label} failed with {}: {}",
        response.status,
        String::from_utf8_lossy(&response.body)
    )))
}

async fn upload_single(
    context: &Context,
    paths: &BTreeMap<Sha256, PathBuf>,
    upload: SingleUpload,
) -> Result<(), Error> {
    let path = local_path(paths, &upload.sha256)?;
    let body = read_local(context, &path)?;
    put_with_retry(context, &upload.url, &upload.headers, body)
        .await
        .and_then(|response| expect_success(response, "upload"))
        .map(drop)
}

/// Upload one part of a multipart upload to its URL.
async fn upload_part(
    context: &Context,
    file: &Bytes,
    upload: &MultipartUpload,
    part: PartUpload,
) -> Result<(), Error> {
    let offset = u64::from(part.part_number - 1) * upload.part_size;
    let size = upload.part_size.min(upload.size.saturating_sub(offset));
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    let end = start.saturating_add(usize::try_from(size).unwrap_or(usize::MAX));
    if end > file.len() {
        return Err(Error::Other(format!(
            "part {} is past the end of the file",
            part.part_number
        )));
    }
    let label = format!("part {} upload", part.part_number);
    put_with_retry(context, &part.url, &part.headers, file.slice(start..end))
        .await
        .and_then(|response| expect_success(response, &label))
        .map(drop)
}

async fn upload_multipart(
    context: &Context,
    paths: &BTreeMap<Sha256, PathBuf>,
    upload: MultipartUpload,
    jobs: usize,
) -> Result<(), Error> {
    let path = local_path(paths, &upload.sha256)?;
    let file = read_local(context, &path)?;
    if upload.parts.len() != usize::try_from(upload.part_count).unwrap_or(usize::MAX) {
        return Err(Error::Other(format!(
            "server returned {} part URLs for {} parts",
            upload.parts.len(),
            upload.part_count
        )));
    }

    let results: Vec<Result<(), Error>> = futures_util::stream::iter(upload.parts.clone())
        .map(|part| {
            let context = context.clone();
            let file = file.clone();
            let upload = &upload;
            async move { upload_part(&context, &file, upload, part).await }
        })
        .buffer_unordered(jobs.max(1))
        .collect()
        .await;
    for result in results {
        result?;
    }
    Ok(())
}

/// One file to download: a presigned URL, where to write it and the hash it must have.
pub struct FileDownload {
    pub url: String,
    pub destination: PathBuf,
    pub sha256: Sha256,
}

/// Download every file, `jobs` at a time. Returns the first failure in input
/// order, once every download has finished.
pub async fn download_files(
    context: &Context,
    jobs: usize,
    downloads: Vec<FileDownload>,
) -> Result<(), Error> {
    let results: Vec<Result<(), Error>> = futures_util::stream::iter(downloads)
        .map(|download| {
            let context = context.clone();
            async move {
                download_file(
                    &context,
                    &download.url,
                    &download.destination,
                    &download.sha256,
                )
                .await
            }
        })
        .buffered(jobs.max(1))
        .collect()
        .await;
    results.into_iter().collect()
}

/// Download a URL to a file, skipping when the existing file matches `sha256`.
pub async fn download_file(
    context: &Context,
    url: &str,
    destination: &Path,
    sha256: &Sha256,
) -> Result<(), Error> {
    match context.files.read(destination) {
        Ok(existing) if Sha256::from_bytes(&existing) == *sha256 => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::Other(format!(
                "could not read '{}': {error}",
                destination.display()
            )));
        }
    }
    let request = Request::new(Method::GET, parse_url(url)?);
    let response = context
        .egress
        .send(Policy::Trusted, request)
        .await
        .map_err(Error::Http)?;
    if !response.status.is_success() {
        return Err(Error::Other(format!(
            "download failed with {}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        )));
    }
    let actual = Sha256::from_bytes(&response.body);
    if actual != *sha256 {
        return Err(Error::Other(format!(
            "download of {sha256} returned content with hash {actual}"
        )));
    }
    context
        .files
        .write(destination, &response.body, Mode::Shared)
        .map_err(|error| {
            Error::Other(format!(
                "could not write '{}': {error}",
                destination.display()
            ))
        })
}
