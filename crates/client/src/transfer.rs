//! Asset transfer: presigned uploads and downloads, through the egress and files seams.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt as _;
use http::Method;
use http::header::{CONTENT_LENGTH, HeaderName, HeaderValue};
use mttx_config::AssetPath;
use mttx_domain::{MultipartUpload, PartUpload, Sha256, SingleUpload, UploadTarget};
use mttx_egress::{Policy, Request, Response};

use crate::client::parse_url;
use crate::context::Context;
use crate::error::Error;
use crate::files::Mode;

/// The local file of every asset, by hash.
pub fn asset_paths(assets: &[AssetPath]) -> BTreeMap<Sha256, PathBuf> {
    assets
        .iter()
        .map(|asset| (asset.file.sha256.clone(), asset.path.clone()))
        .collect()
}

/// Upload each target from its local file in `paths`, `jobs` at a time.
pub async fn upload_targets(
    context: &Context,
    paths: &BTreeMap<Sha256, PathBuf>,
    targets: Vec<UploadTarget>,
    jobs: usize,
) -> Result<(), Error> {
    if targets.is_empty() {
        return Ok(());
    }
    let jobs = jobs.max(1);
    let mut single = Vec::new();
    let mut multipart = Vec::new();
    for target in targets {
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
        upload_multipart(context, paths, upload, jobs).await?;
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

/// Wait before retry after `attempt` failed tries (1-based): 250ms, 500ms, ...
fn retry_delay(attempt: u32) -> Duration {
    Duration::from_millis(250 * (1 << attempt.saturating_sub(1).min(16)))
}

fn should_retry(status: Option<http::StatusCode>, attempts: u32) -> bool {
    let retryable = status.is_none_or(|status| status.is_server_error());
    retryable && attempts < ATTEMPTS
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
    let mut attempts = 0;
    loop {
        let result = send_put(context, url, headers, body.clone()).await;
        attempts += 1;
        let status = result.as_ref().ok().map(|response| response.status);
        if !should_retry(status, attempts) {
            return result;
        }
        tokio::time::sleep(retry_delay(attempts)).await;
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

fn part_range(
    file_len: usize,
    part_number: u32,
    part_size: u64,
    upload_size: u64,
) -> Result<std::ops::Range<usize>, Error> {
    let offset = u64::from(part_number.saturating_sub(1)) * part_size;
    let size = part_size.min(upload_size.saturating_sub(offset));
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    let end = start.saturating_add(usize::try_from(size).unwrap_or(usize::MAX));
    if end > file_len {
        return Err(Error::Other(format!(
            "part {part_number} is past the end of the file"
        )));
    }
    Ok(start..end)
}

/// Upload one part of a multipart upload to its URL.
async fn upload_part(
    context: &Context,
    file: &Bytes,
    upload: &MultipartUpload,
    part: PartUpload,
) -> Result<(), Error> {
    let range = part_range(file.len(), part.part_number, upload.part_size, upload.size)?;
    let label = format!("part {} upload", part.part_number);
    put_with_retry(context, &part.url, &part.headers, file.slice(range))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tear_pbt::test]
    fn retries_only_server_errors_and_transport_failures_within_the_attempt_limit(
        status: u16,
        attempts: u32,
    ) {
        let status = http::StatusCode::from_u16(status).ok();
        let retry = should_retry(status, attempts);
        let retryable = status.is_none_or(|status| status.is_server_error());
        assert_eq!(retry, retryable && attempts < ATTEMPTS);
        assert!(!should_retry(Some(http::StatusCode::OK), 1));
        assert!(!should_retry(Some(http::StatusCode::BAD_REQUEST), 1));
        assert!(should_retry(None, 1));
        assert!(should_retry(Some(http::StatusCode::BAD_GATEWAY), 2));
        assert!(!should_retry(Some(http::StatusCode::BAD_GATEWAY), 3));
    }

    #[test]
    fn retry_delays_double_from_250_milliseconds() {
        assert_eq!(retry_delay(1), Duration::from_millis(250));
        assert_eq!(retry_delay(2), Duration::from_millis(500));
    }

    #[tear_pbt::test]
    fn every_part_inside_the_upload_and_file_is_a_valid_slice(
        part_number: u8,
        part_size: u16,
        file_len: u16,
    ) {
        let part_number = u32::from(part_number.max(1));
        let part_size = u64::from(part_size).max(1);
        let upload_size = u64::from(file_len);
        let range = part_range(usize::from(file_len), part_number, part_size, upload_size);
        let offset = u64::from(part_number - 1) * part_size;
        if offset > upload_size || offset > u64::from(file_len) {
            assert!(range.is_err());
        } else {
            let range = range.expect("a part inside the file");
            assert!(range.end <= usize::from(file_len));
            assert_eq!(
                range.start,
                usize::try_from(offset).expect("a part offset inside the file")
            );
        }
    }
}
