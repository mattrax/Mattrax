use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use futures_channel::mpsc;
use futures_core::stream::BoxStream;
use futures_util::{SinkExt, StreamExt};
use mttx_storage::{
    Capabilities, Error as StorageError, Expected, FileInfo, MultipartUpload, PartSpec, Presign,
    PresignedRequest, Storage, UploadedPart, validate_expected, validate_key, validate_prefix,
    validate_sha256,
};
use percent_encoding::percent_decode_str;
use quick_xml::Reader;
use quick_xml::events::Event;
use reqwest::StatusCode;
use rusty_s3::actions::AbortMultipartUpload;
use rusty_s3::signing::sign;
use rusty_s3::{Bucket as S3Bucket, Credentials, Method, S3Action, UrlStyle};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use time::OffsetDateTime;
use url::Url;
const SIGNED_FOR: Duration = Duration::from_secs(60);
const PART_PRESIGN_EXPIRES_IN: Duration = Duration::from_secs(15 * 60);
const TIMEOUT: Duration = Duration::from_secs(10);
const MULTIPART_OPERATION: &str = "multipart upload";
fn invalid(field: &'static str, reason: &'static str) -> StorageError {
    StorageError::InvalidArgument { field, reason }
}
fn config_error(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
fn response_format(message: impl Into<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("invalid S3 response: {}", message.into()),
    )
}
fn backend(operation: &'static str, message: impl Into<String>) -> StorageError {
    StorageError::backend(operation, response_format(message))
}
#[derive(Clone, Debug)]
pub struct S3Storage {
    bucket: S3Bucket,
    credentials: Credentials,
    url: String,
    http: reqwest::Client,
    stream_http: reqwest::Client,
}
impl S3Storage {
    pub fn from_url(url: &str) -> Result<Self, StorageError> {
        Self::parse_url(url).map_err(|error| StorageError::backend("configure S3 storage", error))
    }
    fn parse_url(url: &str) -> Result<Self, io::Error> {
        let parsed = Url::parse(url)
            .map_err(|source| config_error(format!("bucket URL '{url}' is not valid: {source}")))?;
        let region = region();
        let (endpoint, style, bucket) = match parsed.scheme() {
            "s3" => {
                let bucket = parsed
                    .host_str()
                    .filter(|host| !host.is_empty())
                    .ok_or_else(|| config_error(format!("'{url}' does not name a bucket")))?;
                if !parsed.path().is_empty() && parsed.path() != "/" {
                    return Err(config_error(format!(
                        "'{url}' must not include a path; use s3://<bucket>"
                    )));
                }
                let (endpoint, custom) = endpoint(&region)?;
                let style = if custom {
                    UrlStyle::Path
                } else {
                    UrlStyle::VirtualHost
                };
                (endpoint, style, bucket.to_owned())
            }
            "http" | "https" => {
                let mut segments = parsed
                    .path_segments()
                    .into_iter()
                    .flatten()
                    .filter(|segment| !segment.is_empty());
                let Some(bucket) = segments.next() else {
                    return Err(config_error(format!(
                        "'{url}' must name exactly one bucket: http(s)://<endpoint>/<bucket>"
                    )));
                };
                if segments.next().is_some() {
                    return Err(config_error(format!(
                        "'{url}' must name exactly one bucket: http(s)://<endpoint>/<bucket>"
                    )));
                }
                let mut endpoint = parsed.clone();
                endpoint.set_path("");
                endpoint.set_query(None);
                endpoint.set_fragment(None);
                (endpoint, UrlStyle::Path, bucket.to_owned())
            }
            _ => {
                return Err(config_error(format!(
                    "bucket URL '{url}' must be s3://<bucket> or http(s)://<endpoint>/<bucket>"
                )));
            }
        };
        let bucket = S3Bucket::new(endpoint, style, bucket, region)
            .map_err(|e| config_error(format!("invalid S3 endpoint: {e}")))?;
        let credentials = Credentials::from_env().ok_or_else(|| io::Error::other("no S3 credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY (and AWS_SESSION_TOKEN when using temporary credentials)"))?;
        install_tls_provider();
        let build = |builder: reqwest::ClientBuilder| {
            builder
                .build()
                .map_err(|e| io::Error::other(format!("could not build the S3 HTTP client: {e}")))
        };
        Ok(Self {
            bucket,
            credentials,
            url: url.to_owned(),
            http: build(reqwest::Client::builder().timeout(TIMEOUT))?,
            stream_http: build(reqwest::Client::builder().connect_timeout(TIMEOUT))?,
        })
    }
    fn response_error(&self, response: &reqwest::Response) -> io::Error {
        let status = response.status();
        let mut message = format!("S3 bucket '{}' returned {status}", self.url);
        match status.as_u16() {
            301 | 307 => {
                message.push_str(
                    match response
                        .headers()
                        .get("x-amz-bucket-region")
                        .and_then(|v| v.to_str().ok())
                    {
                        Some(region) => format!(" (wrong region; try AWS_REGION={region})"),
                        None => " (wrong region)".to_owned(),
                    }
                    .as_str(),
                );
            }
            403 => message.push_str(
                " (access denied: check the credentials and the s3:ListBucket permission)",
            ),
            404 => message.push_str(" (the bucket does not exist)"),
            500..=599 => message.push_str(" (S3 service error)"),
            _ => {}
        }
        io::Error::other(message)
    }
    fn request_error(&self, url: &str, source: reqwest::Error) -> io::Error {
        io::Error::other(format!(
            "could not reach S3 bucket '{}' ({url}): {source}",
            self.url
        ))
    }
    fn signed_error(
        &self,
        operation: &'static str,
        url: &str,
        source: reqwest::Error,
    ) -> StorageError {
        StorageError::backend(operation, self.request_error(url, source))
    }
    async fn send(
        &self,
        operation: &'static str,
        request: reqwest::RequestBuilder,
        signed_url: &str,
    ) -> Result<reqwest::Response, StorageError> {
        request
            .send()
            .await
            .map_err(|source| self.signed_error(operation, signed_url, source))
    }
    async fn send_action<'a, A: S3Action<'a>>(
        &self,
        operation: &'static str,
        method: reqwest::Method,
        action: A,
    ) -> Result<(reqwest::Response, String), StorageError> {
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();
        let response = self
            .send(operation, self.http.request(method, signed), &signed_url)
            .await?;
        Ok((response, signed_url))
    }
    fn check_success(
        &self,
        response: &reqwest::Response,
        operation: &'static str,
    ) -> Result<(), StorageError> {
        if response.status().is_success() {
            Ok(())
        } else {
            Err(StorageError::backend(
                operation,
                self.response_error(response),
            ))
        }
    }
    async fn action_ok<'a, A: S3Action<'a>>(
        &self,
        operation: &'static str,
        method: reqwest::Method,
        action: A,
    ) -> Result<(), StorageError> {
        let (response, _) = self.send_action(operation, method, action).await?;
        self.check_success(&response, operation)
    }
    fn sign_url(
        &self,
        method: Method,
        url: Url,
        query: &[(&str, String)],
        headers: &[(&str, String)],
    ) -> (Url, String) {
        let signed = sign_request(
            &self.bucket,
            &self.credentials,
            &OffsetDateTime::now_utc(),
            method,
            url,
            query,
            headers,
            SIGNED_FOR,
        );
        let text = signed.to_string();
        (signed, text)
    }
    async fn signed_get_text(
        &self,
        operation: &'static str,
        url: Url,
        mut query: Vec<(&str, String)>,
    ) -> Result<String, StorageError> {
        query.sort();
        let (signed, signed_url) = self.sign_url(Method::Get, url, &query, &[]);
        let response = self
            .send(operation, self.http.get(signed), &signed_url)
            .await?;
        self.check_success(&response, operation)?;
        response
            .text()
            .await
            .map_err(|source| self.signed_error("read S3 storage response", &signed_url, source))
    }
    async fn signed_post(
        &self,
        operation: &'static str,
        url: Url,
        query: &[(&str, String)],
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<(reqwest::Response, String), StorageError> {
        let (signed, signed_url) = self.sign_url(Method::Post, url, query, headers);
        let mut request = self.http.post(signed).body(body);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let response = self.send(operation, request, &signed_url).await?;
        Ok((response, signed_url))
    }
    async fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        let action = self.bucket.delete_object(Some(&self.credentials), key);
        let (response, _) = self
            .send_action("delete from S3 storage", reqwest::Method::DELETE, action)
            .await?;
        if response.status().is_success() || response.status() == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(StorageError::backend(
                "delete from S3 storage",
                self.response_error(&response),
            ))
        }
    }
    async fn delete_object_best_effort(&self, key: &str) {
        let _ = self.delete_object(key).await;
    }
    async fn verify_object(&self, key: &str, expect: &Expected) -> Result<(), StorageError> {
        let action = self.bucket.get_object(Some(&self.credentials), key);
        let (response, signed_url) = self
            .send_action("verify S3 storage object", reqwest::Method::GET, action)
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(StorageError::NotFound {
                key: key.to_owned(),
            });
        }
        self.check_success(&response, "verify S3 storage object")?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|source| {
                self.signed_error("read S3 storage object", &signed_url, source)
            })?;
            total = total
                .checked_add(chunk.len() as u64)
                .ok_or(StorageError::SizeMismatch {
                    expected: expect.size,
                    actual: u64::MAX,
                })?;
            if total > expect.size {
                return Err(StorageError::SizeMismatch {
                    expected: expect.size,
                    actual: total,
                });
            }
            hasher.update(&chunk);
        }
        if total != expect.size {
            return Err(StorageError::SizeMismatch {
                expected: expect.size,
                actual: total,
            });
        }
        let actual = hex::encode(hasher.finalize());
        if actual != expect.sha256 {
            return Err(StorageError::HashMismatch {
                expected: expect.sha256.clone(),
                actual,
            });
        }
        Ok(())
    }
    async fn abort_multipart_raw(&self, key: &str, upload_id: &str) -> Result<(), StorageError> {
        let action =
            AbortMultipartUpload::new(&self.bucket, Some(&self.credentials), key, upload_id);
        let (response, _) = self
            .send_action("abort S3 multipart upload", reqwest::Method::DELETE, action)
            .await?;
        if response.status().is_success() || response.status() == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(StorageError::backend(
                "abort S3 multipart upload",
                self.response_error(&response),
            ))
        }
    }
    async fn list_multipart_uploads_page(
        &self,
        prefix: &str,
        key_marker: Option<&str>,
        upload_id_marker: Option<&str>,
    ) -> Result<ListMultipartUploadsResponse, StorageError> {
        let mut params: Vec<(&str, String)> =
            vec![("uploads", String::new()), ("prefix", prefix.to_owned())];
        if let Some(marker) = key_marker {
            params.push(("key-marker", marker.to_owned()));
        }
        if let Some(marker) = upload_id_marker {
            params.push(("upload-id-marker", marker.to_owned()));
        }
        let text = self
            .signed_get_text(
                "list S3 multipart uploads",
                self.bucket.base_url().clone(),
                params,
            )
            .await?;
        parse_list_multipart_uploads_response(&text)
            .map_err(|error| backend("parse S3 multipart upload listing", error))
    }
    async fn abort_multipart_uploads_under(&self, prefix: &str) -> Result<(), StorageError> {
        let (mut key_marker, mut upload_id_marker): (Option<String>, Option<String>) = (None, None);
        loop {
            let page = self
                .list_multipart_uploads_page(
                    prefix,
                    key_marker.as_deref(),
                    upload_id_marker.as_deref(),
                )
                .await?;
            for upload in page.uploads {
                let _ = self
                    .abort_multipart_raw(&upload.key, &upload.upload_id)
                    .await;
            }
            let next_key = page
                .is_truncated
                .unwrap_or(false)
                .then(|| page.next_key_marker.filter(|marker| !marker.is_empty()))
                .flatten();
            let Some(next_key) = next_key else {
                break;
            };
            let next_upload_id = page
                .next_upload_id_marker
                .filter(|marker| !marker.is_empty());
            if key_marker.as_deref() == Some(next_key.as_str())
                && upload_id_marker.as_deref() == next_upload_id.as_deref()
            {
                break;
            }
            key_marker = Some(next_key);
            upload_id_marker = next_upload_id;
        }
        Ok(())
    }
}
#[async_trait]
impl Storage for S3Storage {
    fn kind(&self) -> &'static str {
        "s3"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::S3
    }
    async fn health(&self) -> Result<(), StorageError> {
        let action = self.bucket.head_bucket(Some(&self.credentials));
        self.action_ok("check S3 storage", reqwest::Method::HEAD, action)
            .await
    }
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        validate_key(key)?;
        let action = self.bucket.get_object(Some(&self.credentials), key);
        let (response, signed_url) = self
            .send_action("get from S3 storage", reqwest::Method::GET, action)
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        self.check_success(&response, "get from S3 storage")?;
        Ok(Some(
            response
                .bytes()
                .await
                .map_err(|source| {
                    self.signed_error("read S3 storage response", &signed_url, source)
                })?
                .to_vec(),
        ))
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StorageError> {
        validate_key(key)?;
        let length = bytes.len().to_string();
        let mut action = self.bucket.put_object(Some(&self.credentials), key);
        action
            .headers_mut()
            .insert("content-length", length.clone());
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();
        let request = self
            .http
            .put(signed)
            .header("content-length", length)
            .body(bytes.to_vec());
        let response = self
            .send("upload to S3 storage", request, &signed_url)
            .await?;
        self.check_success(&response, "upload to S3 storage")
    }
    async fn delete(&self, key: &str) -> Result<bool, StorageError> {
        validate_key(key)?;
        let action = self.bucket.head_object(Some(&self.credentials), key);
        let (response, _) = self
            .send_action("inspect S3 storage object", reqwest::Method::HEAD, action)
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        self.check_success(&response, "delete from S3 storage")?;
        let action = self.bucket.delete_object(Some(&self.credentials), key);
        let (response, _) = self
            .send_action("delete from S3 storage", reqwest::Method::DELETE, action)
            .await?;
        let status = response.status();
        if status.is_success() {
            Ok(true)
        } else if status == StatusCode::NOT_FOUND {
            Ok(false)
        } else {
            Err(StorageError::backend(
                "delete from S3 storage",
                self.response_error(&response),
            ))
        }
    }
    async fn list(&self, prefix: &str) -> Result<Vec<FileInfo>, StorageError> {
        validate_prefix(prefix)?;
        let mut files = Vec::new();
        let mut continuation: Option<String> = None;
        loop {
            let mut params: Vec<(&str, String)> = vec![
                ("list-type", "2".to_owned()),
                ("encoding-type", "url".to_owned()),
                ("prefix", prefix.to_owned()),
            ];
            if let Some(token) = continuation.as_deref() {
                params.push(("continuation-token", token.to_owned()));
            }
            let text = self
                .signed_get_text("list S3 storage", self.bucket.base_url().clone(), params)
                .await?;
            let page = parse_list_objects_v2_response(&text)
                .map_err(|error| backend("parse S3 storage listing", error))?;
            files.extend(
                page.entries
                    .into_iter()
                    .map(|(key, size)| FileInfo { key, size }),
            );
            continuation = page.next_continuation_token;
            if continuation.is_none() {
                break;
            }
        }
        files.sort_by(|left, right| left.key.cmp(&right.key));
        Ok(files)
    }
    async fn head(&self, key: &str) -> Result<Option<u64>, StorageError> {
        validate_key(key)?;
        let action = self.bucket.head_object(Some(&self.credentials), key);
        let (response, _) = self
            .send_action("inspect S3 storage object", reqwest::Method::HEAD, action)
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        self.check_success(&response, "inspect S3 storage object")?;
        let length = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| {
                StorageError::backend(
                    "inspect S3 storage object",
                    response_format("missing or invalid content-length header"),
                )
            })?;
        Ok(Some(length))
    }
    async fn put_verified(
        &self,
        key: &str,
        body: BoxStream<'_, io::Result<Bytes>>,
        expect: Expected,
    ) -> Result<(), StorageError> {
        validate_key(key)?;
        validate_expected(&expect)?;
        let length = expect.size.to_string();
        let checksum = checksum_base64(&expect.sha256)?;
        let mut action = self.bucket.put_object(Some(&self.credentials), key);
        action
            .headers_mut()
            .insert("content-length", length.clone());
        action
            .headers_mut()
            .insert("x-amz-checksum-sha256", checksum.clone());
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();
        type HashState = (Sha256, u64);
        let state = Arc::new(Mutex::new((Sha256::new(), 0u64) as HashState));
        let stream_state = Arc::clone(&state);
        let (mut sender, receiver) = mpsc::channel::<io::Result<Bytes>>(4);
        let max = expect.size;
        let produce = async move {
            let mut body = body;
            while let Some(chunk) = body.next().await {
                let item = chunk.and_then(|chunk| {
                    let mut state = stream_state
                        .lock()
                        .map_err(|_| io::Error::other("upload hash state lock poisoned"))?;
                    let next = state.1.saturating_add(chunk.len() as u64);
                    if next > max {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "upload body exceeds expected size",
                        ));
                    }
                    state.1 = next;
                    state.0.update(&chunk);
                    Ok(chunk)
                });
                let failed = item.is_err();
                if sender.send(item).await.is_err() || failed {
                    break;
                }
            }
        };
        let send = self
            .stream_http
            .put(signed)
            .header("content-length", length)
            .header("x-amz-checksum-sha256", checksum)
            .body(reqwest::Body::wrap_stream(receiver))
            .send();
        let (response, ()) = futures_util::future::join(send, produce).await;
        let response = response
            .map_err(|source| self.signed_error("upload to S3 storage", &signed_url, source))?;
        self.check_success(&response, "upload to S3 storage")?;
        let (actual_size, actual_hash) = {
            let mut state = state
                .lock()
                .map_err(|_| backend("upload to S3 storage", "upload hash state lock poisoned"))?;
            let hasher = std::mem::replace(&mut state.0, Sha256::new());
            (state.1, hex::encode(hasher.finalize()))
        };
        if actual_size != expect.size {
            self.delete_object_best_effort(key).await;
            return Err(StorageError::SizeMismatch {
                expected: expect.size,
                actual: actual_size,
            });
        }
        if actual_hash != expect.sha256 {
            self.delete_object_best_effort(key).await;
            return Err(StorageError::HashMismatch {
                expected: expect.sha256,
                actual: actual_hash,
            });
        }
        Ok(())
    }
    fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, StorageError> {
        request.validate(true, true)?;
        let request = match request {
            Presign::Put {
                key,
                size,
                sha256,
                expires_in,
            } => {
                let checksum = checksum_base64(&sha256)?;
                let length = size.to_string();
                let mut headers = BTreeMap::new();
                headers.insert("content-length".to_owned(), length.clone());
                headers.insert("x-amz-checksum-sha256".to_owned(), checksum.clone());
                let mut action = self.bucket.put_object(Some(&self.credentials), &key);
                action.headers_mut().insert("content-length", length);
                action
                    .headers_mut()
                    .insert("x-amz-checksum-sha256", checksum);
                PresignedRequest {
                    url: action.sign(expires_in).to_string(),
                    method: "PUT",
                    headers,
                }
            }
            Presign::Get { key, expires_in } => {
                let action = self.bucket.get_object(Some(&self.credentials), &key);
                PresignedRequest {
                    url: action.sign(expires_in).to_string(),
                    method: "GET",
                    headers: BTreeMap::new(),
                }
            }
            Presign::UploadPart {
                upload,
                part_number,
                size,
                sha256,
                expires_in,
            } => {
                let part_number = u16::try_from(part_number)
                    .map_err(|_| invalid("part_number", "must fit in 16 bits"))?;
                let checksum = (!sha256.is_empty())
                    .then(|| checksum_base64(&sha256))
                    .transpose()?;
                let length = size.to_string();
                let mut headers = BTreeMap::new();
                headers.insert("content-length".to_owned(), length.clone());
                if let Some(checksum) = &checksum {
                    headers.insert("x-amz-checksum-sha256".to_owned(), checksum.clone());
                }
                let mut action = self.bucket.upload_part(
                    Some(&self.credentials),
                    &upload.key,
                    part_number,
                    &upload.upload_id,
                );
                action.headers_mut().insert("content-length", length);
                if let Some(checksum) = checksum {
                    action
                        .headers_mut()
                        .insert("x-amz-checksum-sha256", checksum);
                }
                PresignedRequest {
                    url: action.sign(expires_in).to_string(),
                    method: "PUT",
                    headers,
                }
            }
        };
        Ok(Some(request))
    }
    async fn multipart_create(
        &self,
        key: &str,
        expect: Expected,
    ) -> Result<MultipartUpload, StorageError> {
        validate_key(key)?;
        validate_expected(&expect)?;
        let query = [("uploads", "1".to_owned())];
        let headers = [("content-length", "0".to_owned())];
        let (response, signed_url) = self
            .signed_post(
                "create S3 multipart upload",
                self.bucket.object_url(key),
                &query,
                &headers,
                Vec::new(),
            )
            .await?;
        self.check_success(&response, "create S3 multipart upload")?;
        let text = response
            .text()
            .await
            .map_err(|source| self.signed_error("read S3 storage response", &signed_url, source))?;
        let upload_id = parse_create_multipart_response(&text)
            .map_err(|error| backend("parse S3 multipart upload response", error))?;
        if upload_id.is_empty() {
            return Err(backend(
                "create S3 multipart upload",
                "S3 returned an empty upload id",
            ));
        }
        Ok(MultipartUpload {
            key: key.to_owned(),
            upload_id,
            expected: expect,
        })
    }
    fn presign_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
    ) -> Result<PresignedRequest, StorageError> {
        self.presign(Presign::UploadPart {
            upload: upload.clone(),
            part_number: part.part_number,
            size: part.size,
            sha256: part.sha256,
            expires_in: PART_PRESIGN_EXPIRES_IN,
        })?
        .ok_or(StorageError::Unsupported {
            operation: MULTIPART_OPERATION,
        })
    }
    async fn multipart_complete(
        &self,
        upload: &MultipartUpload,
        parts: &[UploadedPart],
    ) -> Result<(), StorageError> {
        validate_key(&upload.key)?;
        validate_expected(&upload.expected)?;
        if upload.upload_id.is_empty() {
            return Err(invalid("upload_id", "must not be empty"));
        }
        if parts.is_empty() {
            return Err(invalid("parts", "must contain at least one part"));
        }
        let mut sorted: Vec<&UploadedPart> = parts.iter().collect();
        sorted.sort_by_key(|part| part.part_number);
        for (index, part) in sorted.iter().enumerate() {
            let expected =
                u32::try_from(index + 1).map_err(|_| invalid("parts", "too many parts"))?;
            if part.part_number != expected {
                return Err(invalid(
                    "parts",
                    "part numbers must form a contiguous sequence starting at 1",
                ));
            }
            if part.etag.is_empty() {
                return Err(invalid("etag", "must not be empty"));
            }
        }
        let etags: Vec<&str> = sorted.iter().map(|part| part.etag.as_str()).collect();
        let body = complete_multipart_body(&etags).into_bytes();
        let query = [("uploadId", upload.upload_id.clone())];
        let headers = [("content-type", "application/xml".to_owned())];
        let (response, signed_url) = self
            .signed_post(
                "complete S3 multipart upload",
                self.bucket.object_url(&upload.key),
                &query,
                &headers,
                body,
            )
            .await?;
        self.check_success(&response, "complete S3 multipart upload")?;
        let text = response
            .text()
            .await
            .map_err(|source| self.signed_error("read S3 storage response", &signed_url, source))?;
        parse_complete_multipart_response(&text)
            .map_err(|error| backend("complete S3 multipart upload", error))?;
        match self.verify_object(&upload.key, &upload.expected).await {
            Ok(()) => Ok(()),
            Err(error @ StorageError::SizeMismatch { .. })
            | Err(error @ StorageError::HashMismatch { .. }) => {
                self.delete_object_best_effort(&upload.key).await;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }
    async fn multipart_abort(&self, upload: &MultipartUpload) -> Result<(), StorageError> {
        validate_key(&upload.key)?;
        if upload.upload_id.is_empty() {
            return Err(invalid("upload_id", "must not be empty"));
        }
        self.abort_multipart_raw(&upload.key, &upload.upload_id)
            .await
    }
    async fn delete_prefix(&self, prefix: &str) -> Result<(), StorageError> {
        validate_prefix(prefix)?;
        for file in self.list(prefix).await? {
            self.delete_object(&file.key).await?;
        }
        let _ = self.abort_multipart_uploads_under(prefix).await;
        Ok(())
    }
}
#[allow(clippy::too_many_arguments)]
fn sign_request(
    bucket: &S3Bucket,
    credentials: &Credentials,
    time: &OffsetDateTime,
    method: Method,
    url: Url,
    query: &[(&str, String)],
    headers: &[(&str, String)],
    expires_in: Duration,
) -> Url {
    let mut query = query.to_vec();
    query.sort();
    let mut headers = headers.to_vec();
    headers.sort_by_key(|(left, _)| *left);
    sign(
        time,
        method,
        url,
        credentials.key(),
        credentials.secret(),
        credentials.token(),
        bucket.region(),
        expires_in.as_secs(),
        query.iter().map(|(key, value)| (*key, value.as_str())),
        headers.iter().map(|(key, value)| (*key, value.as_str())),
    )
}
fn checksum_base64(sha256_hex: &str) -> Result<String, StorageError> {
    validate_sha256(sha256_hex)?;
    let bytes = hex::decode(sha256_hex)
        .map_err(|error| StorageError::backend("encode sha256 checksum", error))?;
    Ok(BASE64.encode(bytes))
}
#[derive(Debug)]
struct ListMultipartUploadsResponse {
    is_truncated: Option<bool>,
    next_key_marker: Option<String>,
    next_upload_id_marker: Option<String>,
    uploads: Vec<ListedMultipartUpload>,
}
#[derive(Debug)]
struct ListedMultipartUpload {
    key: String,
    upload_id: String,
}
#[derive(Debug)]
struct ListObjectsV2Page {
    entries: Vec<(String, u64)>,
    next_continuation_token: Option<String>,
}
#[derive(Debug, Default)]
struct XmlNode {
    name: String,
    text: String,
    children: Vec<XmlNode>,
}
impl XmlNode {
    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|child| child.name == name)
    }
    fn child_text(&self, name: &str) -> Option<&str> {
        self.child(name).map(|child| child.text.as_str())
    }
    fn text_child(&self, name: &str, missing: &str) -> Result<String, String> {
        self.child_text(name)
            .map(str::to_owned)
            .ok_or_else(|| missing.to_owned())
    }
    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children.iter().filter(move |child| child.name == name)
    }
}
fn parse_xml_document(xml: &str) -> Result<XmlNode, String> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    loop {
        let event = reader.read_event().map_err(|e| e.to_string())?;
        match event {
            Event::Start(start) => stack.push(XmlNode {
                name: local_xml_name(start.name()),
                ..XmlNode::default()
            }),
            Event::Empty(start) => {
                let node = XmlNode {
                    name: local_xml_name(start.name()),
                    ..XmlNode::default()
                };
                attach_xml_node(&mut stack, &mut root, node)?;
            }
            Event::End(_) => {
                let node = stack
                    .pop()
                    .ok_or_else(|| "unexpected XML end tag".to_owned())?;
                attach_xml_node(&mut stack, &mut root, node)?;
            }
            Event::Text(text) => {
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(text.as_ref());
                }
            }
            Event::CData(cdata) => {
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(cdata.as_ref());
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(node) = stack.last_mut() {
                    let raw = format!("&{};", reference.as_ref());
                    let decoded =
                        quick_xml::escape::unescape(&raw).map_err(|error| error.to_string())?;
                    node.text.push_str(&decoded);
                }
            }
            Event::Eof => break,
            Event::Decl(_) | Event::Comment(_) | Event::PI(_) | Event::DocType(_) => {}
        }
    }
    if !stack.is_empty() {
        return Err("unclosed XML element".to_owned());
    }
    root.ok_or_else(|| "empty XML document".to_owned())
}
fn attach_xml_node(
    stack: &mut [XmlNode],
    root: &mut Option<XmlNode>,
    node: XmlNode,
) -> Result<(), String> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else if root.is_none() {
        *root = Some(node);
    } else {
        return Err("multiple XML root elements".to_owned());
    }
    Ok(())
}
fn local_xml_name(name: quick_xml::name::QName<'_>) -> String {
    name.local_name().into_inner().to_owned()
}
fn parse_bool_xml(value: &str) -> Result<bool, String> {
    match value.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(format!("invalid boolean '{other}'")),
    }
}
fn parse_root(xml: &str, expected: &str) -> Result<XmlNode, String> {
    let root = parse_xml_document(xml)?;
    if root.name != expected {
        return Err(format!("unexpected root element '{}'", root.name));
    }
    Ok(root)
}
fn parse_optional_bool(root: &XmlNode, name: &str) -> Result<Option<bool>, String> {
    root.child_text(name).map(parse_bool_xml).transpose()
}
fn parse_list_objects_v2_response(xml: &str) -> Result<ListObjectsV2Page, String> {
    let root = parse_root(xml, "ListBucketResult")?;
    let url_encoded = root.child_text("EncodingType").map(str::trim) == Some("url");
    let is_truncated = parse_optional_bool(&root, "IsTruncated")?;
    let next_continuation_token = match (is_truncated, root.child_text("NextContinuationToken")) {
        (Some(false), _) => None,
        (_, Some(token)) if !token.is_empty() => Some(token.to_owned()),
        (Some(true), _) => {
            return Err("truncated listing is missing NextContinuationToken".to_owned());
        }
        (None, _) => None,
    };
    let mut entries = Vec::new();
    for content in root.children_named("Contents") {
        let mut key = content.text_child("Key", "listed object is missing Key")?;
        if url_encoded {
            url_decode_in_place(&mut key);
        }
        let size = match content.child_text("Size") {
            Some(value) => value
                .trim()
                .parse::<u64>()
                .map_err(|error| format!("invalid object size: {error}"))?,
            None => 0,
        };
        entries.push((key, size));
    }
    Ok(ListObjectsV2Page {
        entries,
        next_continuation_token,
    })
}
fn parse_list_multipart_uploads_response(
    xml: &str,
) -> Result<ListMultipartUploadsResponse, String> {
    let root = parse_root(xml, "ListMultipartUploadsResult")?;
    let uploads = root
        .children_named("Upload")
        .map(|upload| {
            Ok(ListedMultipartUpload {
                key: upload.text_child("Key", "multipart upload is missing Key")?,
                upload_id: upload.text_child("UploadId", "multipart upload is missing UploadId")?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(ListMultipartUploadsResponse {
        is_truncated: parse_optional_bool(&root, "IsTruncated")?,
        next_key_marker: root.child_text("NextKeyMarker").map(str::to_owned),
        next_upload_id_marker: root.child_text("NextUploadIdMarker").map(str::to_owned),
        uploads,
    })
}
fn parse_create_multipart_response(xml: &str) -> Result<String, String> {
    let root = parse_root(xml, "InitiateMultipartUploadResult")?;
    root.text_child("UploadId", "multipart upload response is missing UploadId")
}
fn parse_complete_multipart_response(xml: &str) -> Result<(), String> {
    let root = parse_xml_document(xml)?;
    if root.name == "Error" {
        let code = root.child_text("Code").unwrap_or("unknown error");
        let message = root.child_text("Message").unwrap_or("");
        return Err(format!("S3 returned an error: {code}: {message}"));
    }
    if root.name != "CompleteMultipartUploadResult" {
        return Err(format!("unexpected root element '{}'", root.name));
    }
    if root.child("ETag").is_none() {
        return Err("complete multipart response is missing ETag".to_owned());
    }
    Ok(())
}
fn complete_multipart_body(etags: &[&str]) -> String {
    use std::fmt::Write as _;
    let mut body = String::from("<CompleteMultipartUpload>");
    for (index, etag) in etags.iter().enumerate() {
        let _ = write!(
            body,
            "<Part><ETag>{}</ETag><PartNumber>{}</PartNumber></Part>",
            quick_xml::escape::escape(*etag),
            index + 1
        );
    }
    body.push_str("</CompleteMultipartUpload>");
    body
}
fn url_decode_in_place(value: &mut String) {
    let plus_decoded = value.replace('+', " ");
    if let Ok(decoded) = percent_decode_str(&plus_decoded).decode_utf8() {
        *value = decoded.into_owned();
    }
}
fn region() -> String {
    env_value("AWS_REGION")
        .or_else(|| env_value("AWS_DEFAULT_REGION"))
        .unwrap_or_else(|| String::from("us-east-1"))
}
fn endpoint(region: &str) -> Result<(Url, bool), io::Error> {
    if let Some(value) = env_value("AWS_ENDPOINT_URL_S3").or_else(|| env_value("AWS_ENDPOINT_URL"))
    {
        let url = Url::parse(&value).map_err(|source| {
            config_error(format!("AWS endpoint '{value}' is not valid: {source}"))
        })?;
        return Ok((url, true));
    }
    let value = format!("https://s3.{region}.amazonaws.com");
    let url = Url::parse(&value)
        .map_err(|source| config_error(format!("AWS endpoint '{value}' is not valid: {source}")))?;
    Ok((url, false))
}
fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
#[allow(deprecated)]
fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
