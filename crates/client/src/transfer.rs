use crate::client::Client;
use crate::error::Error;
use bytes::Bytes;
use futures_util::{StreamExt as _, TryStreamExt as _};
use mttx_api::{FileUploadSpec, UploadedPartInput};
use mttx_config::AssetPath;
use mttx_domain::{MultipartUpload, PartUpload, Sha256, SingleUpload, TenantId, UploadTarget};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
const CHUNK_SIZE: usize = 1024 * 1024;
const UPLOAD_ATTEMPTS: u32 = 3;
fn local_path(paths: &BTreeMap<Sha256, PathBuf>, sha: &Sha256) -> Result<PathBuf, Error> {
    paths
        .get(sha)
        .cloned()
        .ok_or_else(|| other_error!(fmt "no local path for {sha}"))
}
async fn open_file(path: &Path) -> Result<tokio::fs::File, Error> {
    tokio::fs::File::open(path)
        .await
        .map_err(|e| other_error!(fmt "could not open '{}': {e}", path.display()))
}
async fn backoff(attempt: u32) {
    tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
}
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
        .map(|a| (a.file.sha256.clone(), a.path.clone()))
        .collect();
    let specs: Vec<FileUploadSpec> = assets
        .iter()
        .map(|a| FileUploadSpec {
            sha256: a.file.sha256.clone(),
            size: a.file.size,
        })
        .collect();
    let response = client.create_file_uploads(tenant, specs).await?;
    let http = client.http().clone();
    let (mut single, mut multipart) = (Vec::new(), Vec::new());
    for target in response.uploads {
        match target {
            UploadTarget::Single(upload) => single.push(upload),
            UploadTarget::Multipart(upload) => multipart.push(upload),
        }
    }
    futures_util::stream::iter(single)
        .map(|upload| {
            let http = http.clone();
            let paths = paths.clone();
            async move { upload_single(&http, &paths, upload).await }
        })
        .buffer_unordered(jobs)
        .try_collect::<Vec<()>>()
        .await?;
    for upload in multipart {
        upload_multipart(client, &http, &paths, tenant, upload, jobs).await?;
    }
    Ok(())
}
async fn upload_single(
    http: &reqwest::Client,
    paths: &BTreeMap<Sha256, PathBuf>,
    upload: SingleUpload,
) -> Result<(), Error> {
    let path = local_path(paths, &upload.sha256)?;
    for attempt in 0..UPLOAD_ATTEMPTS {
        match send_single_once(http, &path, &upload).await {
            Ok(response) if response.status().is_success() => return Ok(()),
            Ok(response) => {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                let error = other_error!(fmt "upload failed with {status}: {text}");
                if !status.is_server_error() || attempt + 1 >= UPLOAD_ATTEMPTS {
                    return Err(error);
                }
            }
            Err(error) if attempt + 1 >= UPLOAD_ATTEMPTS => {
                fail_other!(fmt "upload failed: {error}");
            }
            Err(_) => {}
        }
        backoff(attempt).await;
    }
    Err(Error::other("upload failed: unknown error"))
}
async fn send_single_once(
    http: &reqwest::Client,
    path: &Path,
    upload: &SingleUpload,
) -> Result<reqwest::Response, Error> {
    let file = open_file(path).await?;
    let size = file
        .metadata()
        .await
        .map_err(|e| other_error!(fmt "could not stat '{}': {e}", path.display()))?
        .len();
    let stream = futures_util::stream::unfold((file, 0u64), move |(mut file, sent)| async move {
        if sent >= size {
            return None;
        }
        let mut buffer = vec![0u8; CHUNK_SIZE];
        match file.read(&mut buffer).await {
            Ok(0) => None,
            Ok(read) => {
                buffer.truncate(read);
                Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from(buffer)),
                    (file, sent + read as u64),
                ))
            }
            Err(error) => Some((Err(error), (file, sent))),
        }
    });
    with_headers(
        http.put(&upload.url)
            .body(reqwest::Body::wrap_stream(stream)),
        &upload.headers,
        size,
    )
    .send()
    .await
    .map_err(Error::Http)
}
fn with_headers(
    mut request: reqwest::RequestBuilder,
    headers: &BTreeMap<String, String>,
    size: u64,
) -> reqwest::RequestBuilder {
    for (name, value) in headers {
        request = request.header(name, value);
    }
    if !headers
        .keys()
        .any(|key| key.eq_ignore_ascii_case("content-length"))
    {
        request = request.header("content-length", size.to_string());
    }
    request
}
async fn upload_part(
    http: &reqwest::Client,
    path: &Path,
    upload: &MultipartUpload,
    part: PartUpload,
) -> Result<(u32, String), Error> {
    let offset = u64::from(part.part_number - 1) * upload.part_size;
    let size = upload.part_size.min(upload.size.saturating_sub(offset));
    let mut file = open_file(path).await?;
    file.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(|e| other_error!(fmt "seek failed: {e}"))?;
    let mut bytes = vec![0u8; usize::try_from(size).unwrap_or(usize::MAX)];
    file.read_exact(&mut bytes)
        .await
        .map_err(|e| other_error!(fmt "read failed: {e}"))?;
    let response = with_headers(http.put(&part.url).body(bytes), &part.headers, size)
        .send()
        .await?;
    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        fail_other!(fmt "part {} upload failed with {status}: {text}", part.part_number);
    }
    let etag = response
        .headers()
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .ok_or_else(|| other_error!(fmt "part {} response has no ETag", part.part_number))?;
    Ok((part.part_number, etag))
}
async fn upload_multipart(
    client: &mut Client,
    http: &reqwest::Client,
    paths: &BTreeMap<Sha256, PathBuf>,
    tenant: &TenantId,
    upload: MultipartUpload,
    jobs: usize,
) -> Result<(), Error> {
    let path = local_path(paths, &upload.sha256)?;
    let result = async {
        let mut parts = Vec::new();
        let mut next_part = 1u32;
        while next_part <= upload.part_count {
            let end = (next_part + 499).min(upload.part_count);
            let numbers: Vec<u32> = (next_part..=end).collect();
            let urls = client
                .create_file_upload_parts(tenant, &upload.upload_id, numbers)
                .await?;
            let batch: Vec<(u32, String)> = futures_util::stream::iter(urls.parts)
                .map(|part| {
                    let http = http.clone();
                    let path = path.clone();
                    let upload = &upload;
                    async move { upload_part(&http, &path, upload, part).await }
                })
                .buffer_unordered(jobs.max(1))
                .try_collect()
                .await?;
            parts.extend(batch);
            next_part = end + 1;
        }
        parts.sort_by_key(|(number, _)| *number);
        let inputs: Vec<UploadedPartInput> = parts
            .into_iter()
            .map(|(part_number, etag)| UploadedPartInput { part_number, etag })
            .collect();
        client
            .complete_file_upload(tenant, &upload.upload_id, inputs)
            .await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = client.abort_file_upload(tenant, &upload.upload_id).await;
    }
    result
}
pub async fn download_file(
    http: &reqwest::Client,
    url: &str,
    destination: &Path,
    sha256: &Sha256,
) -> Result<(), Error> {
    if destination.exists()
        && tokio::fs::read(destination)
            .await
            .ok()
            .is_some_and(|existing| Sha256::from_bytes(&existing) == *sha256)
    {
        return Ok(());
    }
    let response = http.get(url).send().await?;
    if !response.status().is_success() {
        let status = response.status();
        fail_other!(fmt "download failed with {status}: {}", response.text().await.unwrap_or_default());
    }
    let bytes = response.bytes().await?;
    let actual = Sha256::from_bytes(&bytes);
    if actual != *sha256 {
        fail_other!(fmt "download of {sha256} returned content with hash {actual}");
    }
    if let Some(parent) = destination.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| other_error!(fmt "could not create directory: {e}"))?;
    }
    tokio::fs::write(destination, &bytes)
        .await
        .map_err(|e| other_error!(fmt "could not write '{}': {e}", destination.display()))?;
    Ok(())
}
