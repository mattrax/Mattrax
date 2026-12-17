//! Parallel file uploads and downloads for deployments.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt as _;
use mttx_api::FileUploadSpec;
use mttx_config::AssetPath;
use mttx_domain::{MultipartUpload, Sha256, SingleUpload, TenantId, UploadTarget};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

use crate::client::Client;
use crate::error::Error;

const CHUNK_SIZE: usize = 1024 * 1024;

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
    let response = client.create_file_uploads(tenant, specs).await?;
    if response.uploads.is_empty() {
        return Ok(());
    }

    let http = client.http().clone();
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
            let http = http.clone();
            let paths = paths.clone();
            async move { upload_single(&http, &paths, upload).await }
        })
        .buffer_unordered(jobs)
        .collect()
        .await;
    for result in results {
        result?;
    }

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
    let path = paths
        .get(&upload.sha256)
        .ok_or_else(|| Error::Other(format!("no local path for {}", upload.sha256)))?
        .clone();
    let mut last_error = None;
    for attempt in 0..3u32 {
        match send_single_once(http, &path, &upload).await {
            Ok(response) if response.status().is_success() => return Ok(()),
            Ok(response) => {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                if status.is_server_error() && attempt + 1 < 3 {
                    tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
                    continue;
                }
                return Err(Error::Other(format!("upload failed with {status}: {text}")));
            }
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < 3 {
                    tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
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

async fn send_single_once(
    http: &reqwest::Client,
    path: &Path,
    upload: &SingleUpload,
) -> Result<reqwest::Response, Error> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|error| Error::Other(format!("could not open '{}': {error}", path.display())))?;
    let size = file
        .metadata()
        .await
        .map_err(|error| Error::Other(format!("could not stat '{}': {error}", path.display())))?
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
    let body = reqwest::Body::wrap_stream(stream);
    let mut request = http.put(&upload.url).body(body);
    for (name, value) in &upload.headers {
        request = request.header(name, value);
    }
    if !upload
        .headers
        .keys()
        .any(|key| key.eq_ignore_ascii_case("content-length"))
    {
        request = request.header("content-length", size.to_string());
    }
    request.send().await.map_err(Error::Http)
}

async fn upload_multipart(
    client: &mut Client,
    http: &reqwest::Client,
    paths: &BTreeMap<Sha256, PathBuf>,
    tenant: &TenantId,
    upload: MultipartUpload,
    jobs: usize,
) -> Result<(), Error> {
    let path = paths
        .get(&upload.sha256)
        .ok_or_else(|| Error::Other(format!("no local path for {}", upload.sha256)))?
        .clone();
    let mut parts = Vec::new();
    let batch_size = 500u32;
    let mut next_part = 1u32;
    while next_part <= upload.part_count {
        let end = (next_part + batch_size - 1).min(upload.part_count);
        let numbers: Vec<u32> = (next_part..=end).collect();
        let urls = client
            .create_file_upload_parts(tenant, &upload.upload_id, numbers)
            .await;
        let urls = match urls {
            Ok(urls) => urls,
            Err(error) => {
                let _ = client.abort_file_upload(tenant, &upload.upload_id).await;
                return Err(error);
            }
        };
        let results: Vec<Result<(u32, String), Error>> = futures_util::stream::iter(urls.parts)
            .map(|part| {
                let http = http.clone();
                let path = path.clone();
                async move {
                    let offset = u64::from(part.part_number - 1) * upload.part_size;
                    let remaining = upload.size.saturating_sub(offset);
                    let size = upload.part_size.min(remaining);
                    let mut file = tokio::fs::File::open(&path).await.map_err(|error| {
                        Error::Other(format!("could not open '{}': {error}", path.display()))
                    })?;
                    file.seek(std::io::SeekFrom::Start(offset))
                        .await
                        .map_err(|error| Error::Other(format!("seek failed: {error}")))?;
                    let mut bytes = vec![0u8; usize::try_from(size).unwrap_or(usize::MAX)];
                    file.read_exact(&mut bytes)
                        .await
                        .map_err(|error| Error::Other(format!("read failed: {error}")))?;
                    let request = {
                        let mut request = http.put(&part.url).body(bytes);
                        for (name, value) in &part.headers {
                            request = request.header(name, value);
                        }
                        if !part
                            .headers
                            .keys()
                            .any(|key| key.eq_ignore_ascii_case("content-length"))
                        {
                            request = request.header("content-length", size.to_string());
                        }
                        request
                    };
                    let response = request.send().await?;
                    if !response.status().is_success() {
                        let status = response.status();
                        let text = response.text().await.unwrap_or_default();
                        return Err(Error::Other(format!(
                            "part {} upload failed with {status}: {text}",
                            part.part_number
                        )));
                    }
                    let etag = response
                        .headers()
                        .get("etag")
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned)
                        .ok_or_else(|| {
                            Error::Other(format!("part {} response has no ETag", part.part_number))
                        })?;
                    Ok((part.part_number, etag))
                }
            })
            .buffer_unordered(jobs.max(1))
            .collect()
            .await;
        for result in results {
            match result {
                Ok(part) => parts.push(part),
                Err(error) => {
                    let _ = client.abort_file_upload(tenant, &upload.upload_id).await;
                    return Err(error);
                }
            }
        }
        next_part = end + 1;
    }

    parts.sort_by_key(|(number, _)| *number);
    let inputs: Vec<mttx_api::UploadedPartInput> = parts
        .into_iter()
        .map(|(part_number, etag)| mttx_api::UploadedPartInput { part_number, etag })
        .collect();
    if let Err(error) = client
        .complete_file_upload(tenant, &upload.upload_id, inputs)
        .await
    {
        let _ = client.abort_file_upload(tenant, &upload.upload_id).await;
        return Err(error);
    }
    Ok(())
}

/// Download a URL to a file, skipping when the existing file matches \`sha256\`.
pub async fn download_file(
    http: &reqwest::Client,
    url: &str,
    destination: &Path,
    sha256: &Sha256,
) -> Result<(), Error> {
    match tokio::fs::read(destination).await {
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
    let response = http.get(url).send().await?;
    if !response.status().is_success() {
        return Err(Error::Other(format!(
            "download failed with {}: {}",
            response.status(),
            response.text().await.unwrap_or_default()
        )));
    }
    let bytes = response.bytes().await?;
    let actual = Sha256::from_bytes(&bytes);
    if actual != *sha256 {
        return Err(Error::Other(format!(
            "downloaded file for {} has hash {actual}",
            destination.display()
        )));
    }
    write_file_atomic(destination, &bytes).await
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

async fn write_file_atomic(destination: &Path, bytes: &[u8]) -> Result<(), Error> {
    let parent = destination.parent().ok_or_else(|| {
        Error::Other(format!(
            "destination '{}' has no parent directory",
            destination.display()
        ))
    })?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| Error::Other(format!("could not create directory: {error}")))?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            Error::Other(format!(
                "destination '{}' has an invalid file name",
                destination.display()
            ))
        })?;
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{name}.tmp-{}-{counter}", std::process::id()));
    if let Err(error) = tokio::fs::write(&temp, bytes).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(Error::Other(format!(
            "could not write '{}': {error}",
            temp.display()
        )));
    }
    if let Err(error) = tokio::fs::rename(&temp, destination).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(Error::Other(format!(
            "could not replace '{}': {error}",
            destination.display()
        )));
    }
    Ok(())
}
