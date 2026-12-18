use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use futures_channel::mpsc;
use futures_core::stream::BoxStream;
use futures_util::{SinkExt, StreamExt};
use mttx_storage::{
    Capabilities, Error, Expected, FileInfo, MultipartUpload, PartSpec, Presign, PresignedRequest,
    Storage, UploadedPart, validate_expected, validate_key, validate_prefix, validate_sha256,
};
use percent_encoding::percent_decode_str;
use quick_xml::Reader;
use quick_xml::events::Event;
use reqwest::StatusCode;
use rusty_s3::signing::sign;
use rusty_s3::{Bucket as S3Bucket, Credentials, Method, UrlStyle};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::io;
use std::time::Duration;
use time::OffsetDateTime;
use url::Url;
type Op = &'static str;
type M = Method;
type P<'a> = [(&'a str, String)];
type Body = Option<Vec<u8>>;
type Buf = Vec<u8>;
type Headers = BTreeMap<String, String>;
type Stream<'a> = BoxStream<'a, io::Result<Bytes>>;
type Presigned = PresignedRequest;
type Reply = (reqwest::Response, String);
type Res<T> = Result<T, Error>;
type XmlResult<T> = Result<T, String>;
const SIGNED_FOR: Duration = Duration::from_secs(60);
const PART_PRESIGN_EXPIRES_IN: Duration = Duration::from_secs(15 * 60);
const TIMEOUT: Duration = Duration::from_secs(10);
const MULTIPART_OPERATION: &str = "multipart upload";
const NO_BUCKET: &str = "does not name a bucket";
const S3_PATH: &str = "must not include a path; use s3://<bucket>";
const HTTP_BUCKET: &str = "must name exactly one bucket: http(s)://<endpoint>/<bucket>";
const BUCKET_URL: &str = "must be s3://<bucket> or http(s)://<endpoint>/<bucket>";
const READ_OBJECT: &str = "read S3 storage object";
const READ_RESPONSE: &str = "read S3 storage response";
const INSPECT_OBJECT: &str = "inspect S3 storage object";
const DELETE_OBJECT: &str = "delete from S3 storage";
const UPLOAD_OBJECT: &str = "upload to S3 storage";
const PART_SEQUENCE: &str = "part numbers must form a contiguous sequence starting at 1";
fn invalid(field: &'static str, reason: &'static str) -> Error {
    Error::InvalidArgument { field, reason }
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
fn backend(operation: &'static str, message: impl Into<String>) -> Error {
    Error::backend(operation, response_format(message))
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
    pub fn from_url(url: &str) -> Res<Self> {
        Self::parse_url(url).map_err(|error| Error::backend("configure S3 storage", error))
    }
    fn parse_url(url: &str) -> Result<Self, io::Error> {
        let bad_url = |reason: &str| config_error(format!("bucket URL '{url}' {reason}"));
        let bad = |reason: &str| config_error(format!("'{url}' {reason}"));
        let parsed =
            Url::parse(url).map_err(|source| bad_url(&format!("is not valid: {source}")))?;
        let region = region();
        let (endpoint, style, bucket) = match parsed.scheme() {
            "s3" => {
                let bucket = parsed
                    .host_str()
                    .filter(|host| !host.is_empty())
                    .ok_or_else(|| bad(NO_BUCKET))?;
                if !parsed.path().is_empty() && parsed.path() != "/" {
                    return Err(bad(S3_PATH));
                }
                let (endpoint, custom) = endpoint(&region)?;
                let style = match custom {
                    true => UrlStyle::Path,
                    false => UrlStyle::VirtualHost,
                };
                (endpoint, style, bucket.to_owned())
            }
            "http" | "https" => {
                let mut segments = parsed
                    .path_segments()
                    .into_iter()
                    .flatten()
                    .filter(|segment| !segment.is_empty());
                let bucket = match (segments.next(), segments.next()) {
                    (Some(bucket), None) => bucket,
                    _ => return Err(bad(HTTP_BUCKET)),
                };
                let mut endpoint = parsed.clone();
                endpoint.set_path("");
                endpoint.set_query(None);
                endpoint.set_fragment(None);
                (endpoint, UrlStyle::Path, bucket.to_owned())
            }
            _ => return Err(bad_url(BUCKET_URL)),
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
        let region = response
            .headers()
            .get("x-amz-bucket-region")
            .and_then(|v| v.to_str().ok());
        let detail = match status.as_u16() {
            301 | 307 => {
                let region = region
                    .map(|r| format!("; try AWS_REGION={r}"))
                    .unwrap_or_default();
                format!(" (wrong region{region})")
            }
            403 => " (access denied: check the credentials and the s3:ListBucket permission)"
                .to_owned(),
            404 => " (the bucket does not exist)".to_owned(),
            500..=599 => " (S3 service error)".to_owned(),
            _ => String::new(),
        };
        io::Error::other(format!(
            "S3 bucket '{}' returned {status}{detail}",
            self.url
        ))
    }
    fn signed_error(&self, operation: Op, url: &str, source: reqwest::Error) -> Error {
        let message = format!("could not reach S3 bucket '{}' ({url}): {source}", self.url);
        Error::backend(operation, io::Error::other(message))
    }
    fn sign_request(&self, m: M, u: Url, q: &P<'_>, h: &P<'_>, ttl: Duration) -> Url {
        let mut query = q.to_vec();
        query.sort();
        let mut headers = h.to_vec();
        headers.sort_by_key(|(left, _)| *left);
        sign(
            &OffsetDateTime::now_utc(),
            m,
            u,
            self.credentials.key(),
            self.credentials.secret(),
            self.credentials.token(),
            self.bucket.region(),
            ttl.as_secs(),
            query.iter().map(|(key, value)| (*key, value.as_str())),
            headers.iter().map(|(key, value)| (*key, value.as_str())),
        )
    }
    async fn send_request(&self, o: Op, m: M, u: Url, q: &P<'_>, h: &P<'_>, b: Body) -> Res<Reply> {
        let signed = self.sign_request(m, u, q, h, SIGNED_FOR);
        let signed_url = signed.to_string();
        let http_method = reqwest::Method::from_bytes(m.to_str().as_bytes())
            .unwrap_or_else(|_| reqwest::Method::GET);
        let mut request = self.http.request(http_method, signed);
        if let Some(b) = b {
            request = request.body(b);
        }
        for (name, value) in h {
            request = request.header(*name, value);
        }
        let response = request.send().await;
        let response = response.map_err(|source| self.signed_error(o, &signed_url, source))?;
        Ok((response, signed_url))
    }
    async fn send_object(&self, o: Op, m: M, k: &str) -> Res<Reply> {
        let u = self.bucket.object_url(k);
        self.send_request(o, m, u, &[], &[], None).await
    }
    async fn send_text(&self, o: Op, m: M, u: Url, q: &P<'_>, h: &P<'_>, b: Body) -> Res<String> {
        let (response, signed_url) = self.send_request(o, m, u, q, h, b).await?;
        self.check_success(&response, o)?;
        let text = response.text().await;
        text.map_err(|source| self.signed_error(READ_RESPONSE, &signed_url, source))
    }
    async fn get_base_text(&self, o: Op, q: &P<'_>) -> Res<String> {
        let u = self.bucket.base_url().clone();
        self.send_text(o, M::Get, u, q, &[], None).await
    }
    async fn post_object_text(&self, o: Op, k: &str, q: &P<'_>, h: &P<'_>, b: Buf) -> Res<String> {
        let u = self.bucket.object_url(k);
        self.send_text(o, M::Post, u, q, h, Some(b)).await
    }
    fn check_success(&self, response: &reqwest::Response, operation: Op) -> Res<()> {
        if response.status().is_success() {
            return Ok(());
        }
        let error = self.response_error(response);
        Err(Error::backend(operation, error))
    }
    fn check_deleted(&self, response: &reqwest::Response, operation: Op) -> Res<()> {
        if response.status().is_success() || response.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        let error = self.response_error(response);
        Err(Error::backend(operation, error))
    }
    fn presign_request(&self, m: M, k: &str, q: &P<'_>, h: Headers, ttl: Duration) -> Presigned {
        let signed_headers: Vec<(&str, String)> =
            h.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        let u = self.bucket.object_url(k);
        let url = self.sign_request(m, u, q, &signed_headers, ttl);
        Presigned {
            url: url.to_string(),
            method: m.to_str(),
            headers: h,
        }
    }
    async fn delete_object(&self, key: &str) -> Res<()> {
        let operation = DELETE_OBJECT;
        let (response, _) = self.send_object(operation, M::Delete, key).await?;
        self.check_deleted(&response, operation)
    }
    async fn verify_object(&self, key: &str, expect: &Expected) -> Res<()> {
        let operation = "verify S3 storage object";
        let (response, url) = self.send_object(operation, M::Get, key).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::NotFound {
                key: key.to_owned(),
            });
        }
        self.check_success(&response, operation)?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|source| self.signed_error(READ_OBJECT, &url, source))?;
            total = total
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| size_mismatch(expect.size, u64::MAX))?;
            if total > expect.size {
                return Err(size_mismatch(expect.size, total));
            }
            hasher.update(&chunk);
        }
        verify_digest(expect, total, hex::encode(hasher.finalize()))
    }
    async fn abort_multipart_raw(&self, key: &str, upload_id: &str) -> Res<()> {
        let op = "abort S3 multipart upload";
        let query = [("uploadId", upload_id.to_owned())];
        let url = self.bucket.object_url(key);
        let (response, _) = self
            .send_request(op, M::Delete, url, &query, &[], None)
            .await?;
        self.check_deleted(&response, op)
    }
    async fn list_uploads(
        &self,
        prefix: &str,
        key_marker: Option<&str>,
        upload_id_marker: Option<&str>,
    ) -> Res<ListMultipartUploadsResponse> {
        let mut params: Vec<(&str, String)> =
            vec![("uploads", String::new()), ("prefix", prefix.to_owned())];
        params.extend(key_marker.map(|marker| ("key-marker", marker.to_owned())));
        params.extend(upload_id_marker.map(|marker| ("upload-id-marker", marker.to_owned())));
        let operation = "list S3 multipart uploads";
        let text = self.get_base_text(operation, &params).await?;
        parse_list_multipart_uploads_response(&text)
            .map_err(|error| backend("parse S3 multipart upload listing", error))
    }
    async fn abort_multipart_uploads_under(&self, prefix: &str) -> Res<()> {
        let mut markers: (Option<String>, Option<String>) = (None, None);
        loop {
            let page = self
                .list_uploads(prefix, markers.0.as_deref(), markers.1.as_deref())
                .await?;
            for (key, upload_id) in page.uploads {
                let _ = self.abort_multipart_raw(&key, &upload_id).await;
            }
            if !page.is_truncated.unwrap_or(false) {
                break;
            }
            let Some(next_key) = page.next_key_marker.filter(|m| !m.is_empty()) else {
                break;
            };
            let next = (
                Some(next_key),
                page.next_upload_id_marker.filter(|m| !m.is_empty()),
            );
            if markers == next {
                break;
            }
            markers = next;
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
    async fn health(&self) -> Res<()> {
        let op = "check S3 storage";
        let url = self.bucket.base_url().clone();
        let (response, _) = self.send_request(op, M::Head, url, &[], &[], None).await?;
        self.check_success(&response, op)
    }
    async fn get(&self, key: &str) -> Res<Option<Vec<u8>>> {
        validate_key(key)?;
        let operation = "get from S3 storage";
        let (response, signed_url) = self.send_object(operation, M::Get, key).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        self.check_success(&response, operation)?;
        let bytes = response
            .bytes()
            .await
            .map_err(|source| self.signed_error(READ_RESPONSE, &signed_url, source))?;
        Ok(Some(bytes.to_vec()))
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Res<()> {
        validate_key(key)?;
        let operation = UPLOAD_OBJECT;
        let headers = [("content-length", bytes.len().to_string())];
        let url = self.bucket.object_url(key);
        let (response, _) = self
            .send_request(operation, M::Put, url, &[], &headers, Some(bytes.to_vec()))
            .await?;
        self.check_success(&response, operation)
    }
    async fn delete(&self, key: &str) -> Res<bool> {
        validate_key(key)?;
        let operation = INSPECT_OBJECT;
        let (response, _) = self.send_object(operation, M::Head, key).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        self.check_success(&response, DELETE_OBJECT)?;
        let operation = DELETE_OBJECT;
        let (response, _) = self.send_object(operation, M::Delete, key).await?;
        let status = response.status();
        match status {
            status if status.is_success() => Ok(true),
            StatusCode::NOT_FOUND => Ok(false),
            _ => Err(Error::backend(operation, self.response_error(&response))),
        }
    }
    async fn list(&self, prefix: &str) -> Res<Vec<FileInfo>> {
        validate_prefix(prefix)?;
        let mut files = Vec::new();
        let mut continuation: Option<String> = None;
        let operation = "list S3 storage";
        loop {
            let mut params: Vec<(&str, String)> = vec![
                ("list-type", "2".to_owned()),
                ("encoding-type", "url".to_owned()),
                ("prefix", prefix.to_owned()),
            ];
            let token = continuation
                .as_deref()
                .map(|t| ("continuation-token", t.to_owned()));
            params.extend(token);
            let text = self.get_base_text(operation, &params).await?;
            let (entries, next) = parse_list_objects_v2_response(&text)
                .map_err(|error| backend("parse S3 storage listing", error))?;
            files.extend(
                entries
                    .into_iter()
                    .map(|(key, size)| FileInfo { key, size }),
            );
            continuation = next;
            if continuation.is_none() {
                break;
            }
        }
        files.sort_by(|left, right| left.key.cmp(&right.key));
        Ok(files)
    }
    async fn head(&self, key: &str) -> Res<Option<u64>> {
        validate_key(key)?;
        let operation = INSPECT_OBJECT;
        let (response, _) = self.send_object(operation, M::Head, key).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        self.check_success(&response, operation)?;
        let length = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| backend(operation, "missing or invalid content-length header"))?;
        Ok(Some(length))
    }
    async fn put_verified(&self, key: &str, mut body: Stream<'_>, expect: Expected) -> Res<()> {
        validate_key(key)?;
        validate_expected(&expect)?;
        let length = expect.size.to_string();
        let checksum = checksum_base64(&expect.sha256)?;
        let headers = [
            ("content-length", length.clone()),
            ("x-amz-checksum-sha256", checksum.clone()),
        ];
        let url = self.bucket.object_url(key);
        let signed = self.sign_request(M::Put, url, &[], &headers, SIGNED_FOR);
        let signed_url = signed.to_string();
        let (mut sender, receiver) = mpsc::channel::<io::Result<Bytes>>(4);
        let max = expect.size;
        let produce = async move {
            let mut hasher = Sha256::new();
            let mut total = 0u64;
            while let Some(chunk) = body.next().await {
                let item = chunk.and_then(|chunk| {
                    let next = total.saturating_add(chunk.len() as u64);
                    if next > max {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "upload body exceeds expected size",
                        ));
                    }
                    total = next;
                    hasher.update(&chunk);
                    Ok(chunk)
                });
                let failed = item.is_err();
                if sender.send(item).await.is_err() || failed {
                    break;
                }
            }
            (total, hex::encode(hasher.finalize()))
        };
        let send = self
            .stream_http
            .put(signed)
            .header("content-length", length)
            .header("x-amz-checksum-sha256", checksum)
            .body(reqwest::Body::wrap_stream(receiver))
            .send();
        let (response, (size, hash)) = futures_util::future::join(send, produce).await;
        let operation = UPLOAD_OBJECT;
        let response =
            response.map_err(|source| self.signed_error(operation, &signed_url, source))?;
        self.check_success(&response, operation)?;
        if let Err(error) = verify_digest(&expect, size, hash) {
            let _ = self.delete_object(key).await;
            return Err(error);
        }
        Ok(())
    }
    fn presign(&self, request: Presign) -> Res<Option<PresignedRequest>> {
        request.validate(true, true)?;
        let request = match request {
            Presign::Put {
                key,
                size,
                sha256,
                expires_in,
            } => {
                let checksum = checksum_base64(&sha256)?;
                let headers = put_headers(size, Some(&checksum));
                self.presign_request(M::Put, &key, &[], headers, expires_in)
            }
            Presign::Get { key, expires_in } => {
                self.presign_request(M::Get, &key, &[], BTreeMap::new(), expires_in)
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
                let query = [
                    ("partNumber", part_number.to_string()),
                    ("uploadId", upload.upload_id.clone()),
                ];
                let headers = put_headers(size, checksum.as_deref());
                self.presign_request(M::Put, &upload.key, &query, headers, expires_in)
            }
        };
        Ok(Some(request))
    }
    async fn multipart_create(&self, key: &str, expect: Expected) -> Res<MultipartUpload> {
        validate_key(key)?;
        validate_expected(&expect)?;
        let query = [("uploads", "1".to_owned())];
        let headers = [("content-length", "0".to_owned())];
        let operation = "create S3 multipart upload";
        let text = self
            .post_object_text(operation, key, &query, &headers, Vec::new())
            .await?;
        let upload_id = parse_create_multipart_response(&text)
            .map_err(|error| backend("parse S3 multipart upload response", error))?;
        if upload_id.is_empty() {
            return Err(backend(operation, "S3 returned an empty upload id"));
        }
        Ok(MultipartUpload {
            key: key.to_owned(),
            upload_id,
            expected: expect,
        })
    }
    fn presign_part(&self, upload: &MultipartUpload, part: PartSpec) -> Res<PresignedRequest> {
        self.presign(Presign::UploadPart {
            upload: upload.clone(),
            part_number: part.part_number,
            size: part.size,
            sha256: part.sha256,
            expires_in: PART_PRESIGN_EXPIRES_IN,
        })?
        .ok_or(Error::Unsupported {
            operation: MULTIPART_OPERATION,
        })
    }
    async fn multipart_complete(&self, u: &MultipartUpload, p: &[UploadedPart]) -> Res<()> {
        validate_key(&u.key)?;
        validate_expected(&u.expected)?;
        if u.upload_id.is_empty() {
            return Err(invalid("upload_id", "must not be empty"));
        }
        if p.is_empty() {
            return Err(invalid("parts", "must contain at least one part"));
        }
        let mut sorted: Vec<&UploadedPart> = p.iter().collect();
        sorted.sort_by_key(|part| part.part_number);
        for (index, part) in sorted.iter().enumerate() {
            let expected =
                u32::try_from(index + 1).map_err(|_| invalid("parts", "too many parts"))?;
            if part.part_number != expected {
                return Err(invalid("parts", PART_SEQUENCE));
            }
            if part.etag.is_empty() {
                return Err(invalid("etag", "must not be empty"));
            }
        }
        let etags: Vec<&str> = sorted.iter().map(|part| part.etag.as_str()).collect();
        let body = complete_multipart_body(&etags).into_bytes();
        let query = [("uploadId", u.upload_id.clone())];
        let headers = [("content-type", "application/xml".to_owned())];
        let operation = "complete S3 multipart upload";
        let text = self
            .post_object_text(operation, &u.key, &query, &headers, body)
            .await?;
        parse_complete_multipart_response(&text)
            .map_err(|error| backend("complete S3 multipart upload", error))?;
        match self.verify_object(&u.key, &u.expected).await {
            Err(error @ (Error::SizeMismatch { .. } | Error::HashMismatch { .. })) => {
                let _ = self.delete_object(&u.key).await;
                Err(error)
            }
            result => result,
        }
    }
    async fn multipart_abort(&self, upload: &MultipartUpload) -> Res<()> {
        validate_key(&upload.key)?;
        if upload.upload_id.is_empty() {
            return Err(invalid("upload_id", "must not be empty"));
        }
        self.abort_multipart_raw(&upload.key, &upload.upload_id)
            .await
    }
    async fn delete_prefix(&self, prefix: &str) -> Res<()> {
        validate_prefix(prefix)?;
        for file in self.list(prefix).await? {
            self.delete_object(&file.key).await?;
        }
        let _ = self.abort_multipart_uploads_under(prefix).await;
        Ok(())
    }
}
fn put_headers(size: u64, checksum: Option<&str>) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::from([("content-length".to_owned(), size.to_string())]);
    if let Some(checksum) = checksum {
        headers.insert("x-amz-checksum-sha256".to_owned(), checksum.to_owned());
    }
    headers
}
fn size_mismatch(expected: u64, actual: u64) -> Error {
    Error::SizeMismatch { expected, actual }
}
fn verify_digest(expect: &Expected, size: u64, hash: String) -> Res<()> {
    if size != expect.size {
        return Err(size_mismatch(expect.size, size));
    }
    if hash != expect.sha256 {
        return Err(Error::HashMismatch {
            expected: expect.sha256.clone(),
            actual: hash,
        });
    }
    Ok(())
}
fn checksum_base64(sha256_hex: &str) -> Res<String> {
    validate_sha256(sha256_hex)?;
    let bytes =
        hex::decode(sha256_hex).map_err(|error| Error::backend("encode sha256 checksum", error))?;
    Ok(BASE64.encode(bytes))
}
#[derive(Debug)]
struct ListMultipartUploadsResponse {
    is_truncated: Option<bool>,
    next_key_marker: Option<String>,
    next_upload_id_marker: Option<String>,
    uploads: Vec<ListedMultipartUpload>,
}
type ListedMultipartUpload = (String, String);
#[derive(Debug, Default)]
struct XmlNode {
    name: String,
    text: String,
    children: Vec<XmlNode>,
}
impl XmlNode {
    fn new(name: quick_xml::name::QName<'_>) -> Self {
        let mut node = Self::default();
        node.name = name.local_name().into_inner().to_owned();
        node
    }
    fn child_text(&self, name: &str) -> Option<&str> {
        self.children
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.text.as_str())
    }
    fn text_child(&self, name: &str, missing: &str) -> XmlResult<String> {
        self.child_text(name)
            .map(str::to_owned)
            .ok_or_else(|| missing.to_owned())
    }
}
fn append_xml_text(stack: &mut [XmlNode], text: &str) {
    if let Some(node) = stack.last_mut() {
        node.text.push_str(text);
    }
}
fn parse_xml_document(xml: &str) -> XmlResult<XmlNode> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(start) => stack.push(XmlNode::new(start.name())),
            Event::Empty(start) => attach(&mut stack, &mut root, XmlNode::new(start.name()))?,
            Event::End(_) => {
                let node = stack
                    .pop()
                    .ok_or_else(|| "unexpected XML end tag".to_owned())?;
                attach(&mut stack, &mut root, node)?;
            }
            Event::Text(text) => append_xml_text(&mut stack, text.as_ref()),
            Event::CData(cdata) => append_xml_text(&mut stack, cdata.as_ref()),
            Event::GeneralRef(reference) => {
                let raw = format!("&{};", reference.as_ref());
                let decoded = quick_xml::escape::unescape(&raw).map_err(|e| e.to_string())?;
                append_xml_text(&mut stack, &decoded);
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
fn attach(stack: &mut [XmlNode], root: &mut Option<XmlNode>, node: XmlNode) -> XmlResult<()> {
    match stack.last_mut() {
        Some(parent) => parent.children.push(node),
        None if root.is_none() => *root = Some(node),
        None => return Err("multiple XML root elements".to_owned()),
    }
    Ok(())
}
fn parse_bool_xml(value: &str) -> XmlResult<bool> {
    match value.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(format!("invalid boolean '{other}'")),
    }
}
fn parse_optional_bool(root: &XmlNode, name: &str) -> XmlResult<Option<bool>> {
    root.child_text(name).map(parse_bool_xml).transpose()
}
fn parse_root(xml: &str, expected: &str) -> XmlResult<XmlNode> {
    let root = parse_xml_document(xml)?;
    if root.name != expected {
        return Err(format!("unexpected root element '{}'", root.name));
    }
    Ok(root)
}
fn parse_list_objects_v2_response(xml: &str) -> XmlResult<(Vec<(String, u64)>, Option<String>)> {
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
    for content in root.children.iter().filter(|c| c.name == "Contents") {
        let mut key = content.text_child("Key", "listed object is missing Key")?;
        if url_encoded {
            url_decode_in_place(&mut key);
        }
        let size = match content.child_text("Size") {
            Some(value) => value
                .trim()
                .parse()
                .map_err(|error| format!("invalid object size: {error}"))?,
            None => 0,
        };
        entries.push((key, size));
    }
    Ok((entries, next_continuation_token))
}
fn parse_list_multipart_uploads_response(xml: &str) -> XmlResult<ListMultipartUploadsResponse> {
    let root = parse_root(xml, "ListMultipartUploadsResult")?;
    let uploads = root
        .children
        .iter()
        .filter(|c| c.name == "Upload")
        .map(|upload| {
            Ok((
                upload.text_child("Key", "multipart upload is missing Key")?,
                upload.text_child("UploadId", "multipart upload is missing UploadId")?,
            ))
        })
        .collect::<XmlResult<Vec<_>>>()?;
    Ok(ListMultipartUploadsResponse {
        is_truncated: parse_optional_bool(&root, "IsTruncated")?,
        next_key_marker: root.child_text("NextKeyMarker").map(str::to_owned),
        next_upload_id_marker: root.child_text("NextUploadIdMarker").map(str::to_owned),
        uploads,
    })
}
fn parse_create_multipart_response(xml: &str) -> XmlResult<String> {
    let root = parse_root(xml, "InitiateMultipartUploadResult")?;
    root.text_child("UploadId", "multipart upload response is missing UploadId")
}
fn parse_complete_multipart_response(xml: &str) -> XmlResult<()> {
    let root = parse_xml_document(xml)?;
    match root.name.as_str() {
        "Error" => {
            let code = root.child_text("Code").unwrap_or("unknown error");
            let message = root.child_text("Message").unwrap_or("");
            Err(format!("S3 returned an error: {code}: {message}"))
        }
        "CompleteMultipartUploadResult" if root.children.iter().any(|c| c.name == "ETag") => Ok(()),
        "CompleteMultipartUploadResult" => {
            Err("complete multipart response is missing ETag".to_owned())
        }
        name => Err(format!("unexpected root element '{name}'")),
    }
}
fn complete_multipart_body(etags: &[&str]) -> String {
    let parts: String = etags
        .iter()
        .enumerate()
        .map(|(index, etag)| {
            format!(
                "<Part><ETag>{}</ETag><PartNumber>{}</PartNumber></Part>",
                quick_xml::escape::escape(*etag),
                index + 1
            )
        })
        .collect();
    format!("<CompleteMultipartUpload>{parts}</CompleteMultipartUpload>")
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
    let custom = env_value("AWS_ENDPOINT_URL_S3").or_else(|| env_value("AWS_ENDPOINT_URL"));
    let value = custom
        .clone()
        .unwrap_or_else(|| format!("https://s3.{region}.amazonaws.com"));
    let url = Url::parse(&value)
        .map_err(|source| config_error(format!("AWS endpoint '{value}' is not valid: {source}")))?;
    Ok((url, custom.is_some()))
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
