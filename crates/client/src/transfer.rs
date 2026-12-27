//! Asset transfer: presigned uploads and downloads, through the egress and files seams.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt as _;
use http::Method;
use http::header::{CONTENT_LENGTH, HeaderName, HeaderValue};
use mttx_api::{
    CompleteFileUploadRequest, CreateFileUploadPartsRequest, CreateFileUploadsRequest,
    FileUploadSpec, TenantPath, UploadPath,
};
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
        upload_multipart(client, &context, &paths, tenant, upload, jobs).await?;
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

async fn upload_single(
    context: &Context,
    paths: &BTreeMap<Sha256, PathBuf>,
    upload: SingleUpload,
) -> Result<(), Error> {
    let path = local_path(paths, &upload.sha256)?;
    let body = read_local(context, &path)?;
    let mut last_error = None;
    for attempt in 0..3u32 {
        match send_put(context, &upload.url, &upload.headers, body.clone()).await {
            Ok(response) if response.status.is_success() => return Ok(()),
            Ok(response) => {
                let status = response.status;
                let text = String::from_utf8_lossy(&response.body).into_owned();
                if status.is_server_error() && attempt + 1 < 3 {
                    backoff(attempt).await;
                    continue;
                }
                return Err(Error::Other(format!("upload failed with {status}: {text}")));
            }
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < 3 {
                    backoff(attempt).await;
                }
            }
        }
    }
    Err(Error::Other(format!(
        "upload failed: {}",
        last_error
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown error".to_owned())
    )))
}

/// Upload one part of a multipart upload, returning its number and ETag.
async fn upload_part(
    context: &Context,
    file: &Bytes,
    upload: &MultipartUpload,
    part: PartUpload,
) -> Result<(u32, String), Error> {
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
    let mut request = Request::new(Method::PUT, parse_url(&part.url)?);
    apply_headers(&mut request, &part.headers, size)?;
    request.body = file.slice(start..end);
    let response = context
        .egress
        .send(Policy::Trusted, request)
        .await
        .map_err(Error::Http)?;
    if !response.status.is_success() {
        let status = response.status;
        let text = String::from_utf8_lossy(&response.body).into_owned();
        return Err(Error::Other(format!(
            "part {} upload failed with {status}: {text}",
            part.part_number
        )));
    }
    let etag = response
        .headers
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .ok_or_else(|| Error::Other(format!("part {} response has no ETag", part.part_number)))?;
    Ok((part.part_number, etag))
}

async fn upload_multipart(
    client: &mut Client,
    context: &Context,
    paths: &BTreeMap<Sha256, PathBuf>,
    tenant: &TenantId,
    upload: MultipartUpload,
    jobs: usize,
) -> Result<(), Error> {
    let path = local_path(paths, &upload.sha256)?;
    let file = read_local(context, &path)?;
    let target = UploadPath {
        tenant: tenant.clone(),
        upload_id: upload.upload_id.clone(),
    };
    let mut parts = Vec::new();
    let batch_size = 500u32;
    let mut targets = upload.parts.clone();
    let mut next_part = targets.last().map_or(1, |part| part.part_number + 1);
    while !targets.is_empty() || next_part <= upload.part_count {
        if targets.is_empty() {
            let end = (next_part + batch_size - 1).min(upload.part_count);
            let numbers: Vec<u32> = (next_part..=end).collect();
            targets = match client
                .create_file_upload_parts(
                    target.clone(),
                    CreateFileUploadPartsRequest { parts: numbers },
                )
                .await
            {
                Ok(urls) => urls.parts,
                Err(error) => {
                    let _ = client.abort_file_upload(target.clone()).await;
                    return Err(error);
                }
            };
            next_part = end + 1;
        }
        let batch = std::mem::take(&mut targets);
        let results: Vec<Result<(u32, String), Error>> = futures_util::stream::iter(batch)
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
            match result {
                Ok(part) => parts.push(part),
                Err(error) => {
                    let _ = client.abort_file_upload(target.clone()).await;
                    return Err(error);
                }
            }
        }
    }

    parts.sort_by_key(|(number, _)| *number);
    let inputs: Vec<mttx_api::UploadedPartInput> = parts
        .into_iter()
        .map(|(part_number, etag)| mttx_api::UploadedPartInput { part_number, etag })
        .collect();
    if let Err(error) = client
        .complete_file_upload(target.clone(), CompleteFileUploadRequest { parts: inputs })
        .await
    {
        let _ = client.abort_file_upload(target.clone()).await;
        return Err(error);
    }
    Ok(())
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
