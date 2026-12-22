//! S3 implementation of Mattrax file storage.
//!
//! Requests are built and signed with rusty_s3, which is Sans-IO and pulls no
//! proc macros, and sent with reqwest. Only the operations Mattrax needs are
//! implemented, so the dependency tree stays small.

use std::collections::BTreeMap;
use std::env;
use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use futures_channel::mpsc;
use futures_core::stream::BoxStream;
use futures_util::{SinkExt, StreamExt};
use jiff::Timestamp;
use mttx_storage::{
    Error as StorageError, Expected, FileInfo, MultipartUpload, PartSpec, Presign,
    PresignedRequest, Storage, UploadedPart, validate_expected, validate_expires_in, validate_key,
    validate_part_number, validate_prefix, validate_sha256,
};
use percent_encoding::percent_decode_str;
use quick_xml::Reader;
use quick_xml::events::Event;
use reqwest::StatusCode;
use rusty_s3::actions::AbortMultipartUpload;
use rusty_s3::signing::sign;
use rusty_s3::{Bucket as S3Bucket, Credentials, Method, S3Action, UrlStyle};
use sha2::{Digest, Sha256};
use url::Url;

/// How long a signed server-to-server request stays valid.
const SIGNED_FOR: Duration = Duration::from_secs(60);

/// How long multipart part URLs stay valid when presigned via presign_part.
const PART_PRESIGN_EXPIRES_IN: Duration = Duration::from_secs(15 * 60);

/// How long to wait for S3 before giving up on regular requests.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The default EC2 instance metadata endpoint.
const METADATA_ENDPOINT: &str = "http://169.254.169.254";

/// How long an IMDSv2 session token is requested to stay valid.
const METADATA_TOKEN_TTL_SECONDS: &str = "21600";

/// How long before expiration role credentials are refreshed.
const CREDENTIAL_REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug)]
struct CredentialsProvider {
    source: CredentialsSource,
    cached: Arc<RwLock<Option<CachedCredentials>>>,
}

#[derive(Clone, Debug)]
enum CredentialsSource {
    Static(Credentials),
    Metadata { endpoint: String },
}

#[derive(Clone, Debug)]
struct CachedCredentials {
    credentials: Credentials,
    expires_at: Timestamp,
}

impl CredentialsProvider {
    fn new() -> Result<Self, S3Error> {
        let env_credentials = if env_value("AWS_ACCESS_KEY_ID").is_some()
            || env_value("AWS_SECRET_ACCESS_KEY").is_some()
        {
            Some(Credentials::from_env().ok_or(S3Error::MissingCredentials)?)
        } else {
            None
        };

        let source = if let Some(credentials) = env_credentials {
            CredentialsSource::Static(credentials)
        } else {
            if env_value("AWS_EC2_METADATA_DISABLED")
                .is_some_and(|value| value.eq_ignore_ascii_case("true"))
            {
                return Err(S3Error::MissingCredentials);
            }

            let endpoint = env_value("AWS_EC2_METADATA_SERVICE_ENDPOINT")
                .unwrap_or_else(|| METADATA_ENDPOINT.to_owned());
            let endpoint = endpoint.trim_end_matches('/').to_owned();
            if let Err(source) = Url::parse(&endpoint) {
                return Err(S3Error::MetadataEndpoint {
                    value: endpoint,
                    source,
                });
            }

            CredentialsSource::Metadata { endpoint }
        };

        Ok(Self {
            source,
            cached: Arc::new(RwLock::new(None)),
        })
    }

    async fn get(&self, http: &reqwest::Client) -> Result<Credentials, S3Error> {
        match &self.source {
            CredentialsSource::Static(credentials) => Ok(credentials.clone()),
            CredentialsSource::Metadata { endpoint } => {
                let now = Timestamp::now();
                if let Some(cached) = self.read_cached()
                    && !needs_refresh(&cached, now)
                {
                    return Ok(cached.credentials);
                }

                match fetch_metadata_credentials(http, endpoint).await {
                    Ok(cached) => {
                        let credentials = cached.credentials.clone();
                        self.store_cached(cached);
                        Ok(credentials)
                    }
                    Err(error) => {
                        if let Some(cached) = self.read_cached()
                            && cached.expires_at > Timestamp::now()
                        {
                            Ok(cached.credentials)
                        } else {
                            Err(error)
                        }
                    }
                }
            }
        }
    }

    fn read_cached(&self) -> Option<CachedCredentials> {
        match self.cached.read() {
            Ok(cached) => cached.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    fn store_cached(&self, cached: CachedCredentials) {
        match self.cached.write() {
            Ok(mut guard) => *guard = Some(cached),
            Err(poisoned) => *poisoned.into_inner() = Some(cached),
        }
    }
}

fn needs_refresh(cached: &CachedCredentials, now: Timestamp) -> bool {
    match now.checked_add(CREDENTIAL_REFRESH_MARGIN) {
        Ok(threshold) => cached.expires_at <= threshold,
        Err(_) => false,
    }
}

async fn fetch_metadata_credentials(
    http: &reqwest::Client,
    endpoint: &str,
) -> Result<CachedCredentials, S3Error> {
    let token_url = format!("{endpoint}/latest/api/token");
    let token_response = http
        .put(&token_url)
        .header(
            "x-aws-ec2-metadata-token-ttl-seconds",
            METADATA_TOKEN_TTL_SECONDS,
        )
        .send()
        .await
        .map_err(|source| S3Error::MetadataRequest {
            operation: "fetch EC2 metadata token",
            source,
        })?;
    if !token_response.status().is_success() {
        return Err(S3Error::MetadataStatus {
            operation: "fetch EC2 metadata token",
            status: token_response.status(),
        });
    }
    let token = token_response
        .text()
        .await
        .map_err(|source| S3Error::MetadataRequest {
            operation: "read EC2 metadata token",
            source,
        })?;
    let token = token.trim();
    if token.is_empty() {
        return Err(S3Error::MetadataFormat { field: "token" });
    }

    let role_url = format!("{endpoint}/latest/meta-data/iam/security-credentials/");
    let role_response = http
        .get(&role_url)
        .header("x-aws-ec2-metadata-token", token)
        .send()
        .await
        .map_err(|source| S3Error::MetadataRequest {
            operation: "load EC2 instance role",
            source,
        })?;
    if !role_response.status().is_success() {
        return Err(S3Error::MetadataStatus {
            operation: "load EC2 instance role",
            status: role_response.status(),
        });
    }
    let role_text = role_response
        .text()
        .await
        .map_err(|source| S3Error::MetadataRequest {
            operation: "read EC2 instance role",
            source,
        })?;
    let role = role_text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or(S3Error::MetadataFormat { field: "role" })?;
    if !role.bytes().all(is_role_name_byte) {
        return Err(S3Error::MetadataFormat { field: "role" });
    }

    let credentials_url = format!("{endpoint}/latest/meta-data/iam/security-credentials/{role}");
    let credentials_response = http
        .get(&credentials_url)
        .header("x-aws-ec2-metadata-token", token)
        .send()
        .await
        .map_err(|source| S3Error::MetadataRequest {
            operation: "load EC2 instance credentials",
            source,
        })?;
    if !credentials_response.status().is_success() {
        return Err(S3Error::MetadataStatus {
            operation: "load EC2 instance credentials",
            status: credentials_response.status(),
        });
    }
    let credentials_text =
        credentials_response
            .text()
            .await
            .map_err(|source| S3Error::MetadataRequest {
                operation: "read EC2 instance credentials",
                source,
            })?;

    parse_metadata_credentials(&credentials_text)
}

fn is_role_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"+=,.@_-".contains(&byte)
}

fn parse_metadata_credentials(body: &str) -> Result<CachedCredentials, S3Error> {
    let response: serde_json::Value =
        serde_json::from_str(body).map_err(|_| S3Error::MetadataFormat { field: "response" })?;
    if response.get("Code").and_then(serde_json::Value::as_str) != Some("Success") {
        return Err(S3Error::MetadataFormat { field: "Code" });
    }

    let key = metadata_field(&response, "AccessKeyId")?;
    let secret = metadata_field(&response, "SecretAccessKey")?;
    let token = metadata_field(&response, "Token")?;
    let expires_at = metadata_field(&response, "Expiration")?
        .parse::<Timestamp>()
        .map_err(|_| S3Error::MetadataFormat {
            field: "Expiration",
        })?;

    Ok(CachedCredentials {
        credentials: Credentials::new_with_token(key, secret, token),
        expires_at,
    })
}

fn metadata_field<'a>(
    response: &'a serde_json::Value,
    field: &'static str,
) -> Result<&'a str, S3Error> {
    response
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(S3Error::MetadataFormat { field })
}

/// File storage backed by an S3-compatible bucket.
#[derive(Clone, Debug)]
pub struct S3Storage {
    bucket: S3Bucket,
    credentials: CredentialsProvider,
    /// The URL as configured, used in error messages.
    url: String,
    /// Client for small control requests with a total timeout.
    http: reqwest::Client,
    /// Client for streaming uploads/downloads; only connection setup times out.
    stream_http: reqwest::Client,
}

impl S3Storage {
    /// Parses a storage URL and prepares credential lookup.
    ///
    /// Two forms are supported:
    ///
    /// - s3://bucket: AWS S3. The endpoint comes from AWS_ENDPOINT_URL_S3 or
    ///   AWS_ENDPOINT_URL when set, otherwise
    ///   https://s3.<region>.amazonaws.com. The region comes from AWS_REGION or
    ///   AWS_DEFAULT_REGION, defaulting to us-east-1.
    /// - http(s)://endpoint/bucket: an S3-compatible endpoint, addressed path
    ///   style, for example http://localhost:9000/mattrax.
    ///
    /// Credentials come from AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY and
    /// optionally AWS_SESSION_TOKEN. When those are unset, temporary
    /// credentials are loaded from the EC2 instance metadata service for the
    /// instance's IAM role and refreshed before they expire.
    pub fn from_url(url: &str) -> Result<Self, StorageError> {
        Self::parse_url(url).map_err(|error| StorageError::backend("configure S3 storage", error))
    }

    fn parse_url(url: &str) -> Result<Self, S3Error> {
        let parsed = Url::parse(url).map_err(|source| S3Error::Url {
            url: url.to_owned(),
            source,
        })?;

        let region = region();
        let (endpoint, style, bucket) = match parsed.scheme() {
            "s3" => {
                let bucket = parsed
                    .host_str()
                    .filter(|host| !host.is_empty())
                    .ok_or_else(|| S3Error::MissingBucket {
                        url: url.to_owned(),
                    })?;

                if !parsed.path().is_empty() && parsed.path() != "/" {
                    return Err(S3Error::BucketPath {
                        url: url.to_owned(),
                    });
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
                let segments = parsed
                    .path_segments()
                    .map(|segments| {
                        segments
                            .filter(|segment| !segment.is_empty())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();

                let [bucket] = segments.as_slice() else {
                    return Err(S3Error::BucketUrl {
                        url: url.to_owned(),
                    });
                };

                let mut endpoint = parsed.clone();
                endpoint.set_path("");
                endpoint.set_query(None);
                endpoint.set_fragment(None);

                (endpoint, UrlStyle::Path, (*bucket).to_owned())
            }
            _ => {
                return Err(S3Error::Scheme {
                    url: url.to_owned(),
                });
            }
        };

        let bucket = S3Bucket::new(endpoint, style, bucket, region).map_err(S3Error::Endpoint)?;

        let credentials = CredentialsProvider::new()?;

        install_tls_provider();
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(S3Error::Client)?;

        let stream_http = reqwest::Client::builder()
            .connect_timeout(TIMEOUT)
            .build()
            .map_err(S3Error::Client)?;

        Ok(Self {
            bucket,
            credentials,
            url: url.to_owned(),
            http,
            stream_http,
        })
    }

    /// The bucket URL as configured.
    pub fn url(&self) -> &str {
        &self.url
    }

    fn response_error(&self, response: &reqwest::Response) -> S3Error {
        S3Error::Response {
            bucket: self.url.clone(),
            status: response.status(),
            region: response
                .headers()
                .get("x-amz-bucket-region")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        }
    }

    fn request_error(&self, url: String, source: reqwest::Error) -> S3Error {
        let url = match Url::parse(&url) {
            Ok(mut url) => {
                url.set_query(None);
                url.set_fragment(None);
                url.to_string()
            }
            Err(_) => url,
        };

        S3Error::Request {
            bucket: self.url.clone(),
            url,
            source: source.without_url(),
        }
    }

    async fn load_credentials(&self) -> Result<Credentials, StorageError> {
        self.credentials
            .get(&self.http)
            .await
            .map_err(|error| StorageError::backend("load S3 credentials", error))
    }

    async fn signed_url(
        &self,
        method: Method,
        url: Url,
        query: &[(&str, String)],
        headers: &[(&str, String)],
        expires_in: Duration,
    ) -> Result<Url, StorageError> {
        let credentials = self.load_credentials().await?;
        Ok(sign_request(
            &self.bucket,
            &credentials,
            &Timestamp::now(),
            method,
            url,
            query,
            headers,
            expires_in,
        ))
    }

    async fn delete_object_best_effort(&self, key: &str) {
        let Ok(credentials) = self.load_credentials().await else {
            return;
        };
        let action = self.bucket.delete_object(Some(&credentials), key);
        let signed = action.sign(SIGNED_FOR);
        let _ = self.http.delete(signed).send().await;
    }

    async fn verify_object(&self, key: &str, expect: &Expected) -> Result<(), StorageError> {
        let credentials = self.load_credentials().await?;
        let action = self.bucket.get_object(Some(&credentials), key);
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self
            .stream_http
            .get(signed)
            .send()
            .await
            .map_err(|source| {
                StorageError::backend(
                    "verify S3 storage object",
                    self.request_error(signed_url.clone(), source),
                )
            })?;

        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Err(StorageError::NotFound {
                key: key.to_owned(),
            });
        }
        if !status.is_success() {
            return Err(StorageError::backend(
                "verify S3 storage object",
                self.response_error(&response),
            ));
        }

        let mut hasher = Sha256::new();
        let mut total: u64 = 0;
        let mut stream = response.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|source| {
                StorageError::backend(
                    "read S3 storage object",
                    self.request_error(signed_url.clone(), source),
                )
            })?;

            total = match total.checked_add(chunk.len() as u64) {
                Some(total) => total,
                None => {
                    return Err(StorageError::SizeMismatch {
                        expected: expect.size,
                        actual: u64::MAX,
                    });
                }
            };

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
        let credentials = self.load_credentials().await?;
        let action = AbortMultipartUpload::new(&self.bucket, Some(&credentials), key, upload_id);
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self.http.delete(signed).send().await.map_err(|source| {
            StorageError::backend(
                "abort S3 multipart upload",
                self.request_error(signed_url.clone(), source),
            )
        })?;

        let status = response.status();
        if status.is_success() || status == StatusCode::NOT_FOUND {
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
        if let Some(key_marker) = key_marker {
            params.push(("key-marker", key_marker.to_owned()));
        }
        if let Some(upload_id_marker) = upload_id_marker {
            params.push(("upload-id-marker", upload_id_marker.to_owned()));
        }
        params.sort_by(|left, right| left.0.cmp(right.0).then_with(|| left.1.cmp(&right.1)));

        let signed = self
            .signed_url(
                Method::Get,
                self.bucket.base_url().clone(),
                &params,
                &[],
                SIGNED_FOR,
            )
            .await?;
        let signed_url = signed.to_string();

        let response = self.http.get(signed).send().await.map_err(|source| {
            StorageError::backend(
                "list S3 multipart uploads",
                self.request_error(signed_url.clone(), source),
            )
        })?;

        let status = response.status();
        if !status.is_success() {
            return Err(StorageError::backend(
                "list S3 multipart uploads",
                self.response_error(&response),
            ));
        }

        let text = response.text().await.map_err(|source| {
            StorageError::backend(
                "read S3 storage response",
                self.request_error(signed_url, source),
            )
        })?;

        parse_list_multipart_uploads_response(&text).map_err(|error| {
            StorageError::backend(
                "parse S3 multipart upload listing",
                S3Error::ResponseFormat { message: error },
            )
        })
    }

    async fn abort_multipart_uploads_under(&self, prefix: &str) -> Result<(), StorageError> {
        let mut key_marker: Option<String> = None;
        let mut upload_id_marker: Option<String> = None;

        loop {
            let page = self
                .list_multipart_uploads_page(
                    prefix,
                    key_marker.as_deref(),
                    upload_id_marker.as_deref(),
                )
                .await?;

            for upload in page.uploads {
                self.abort_multipart_raw(&upload.key, &upload.upload_id)
                    .await?;
            }

            if !page.is_truncated.unwrap_or(false) {
                break;
            }

            let Some(next_key) = page.next_key_marker.filter(|marker| !marker.is_empty()) else {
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

    async fn health(&self) -> Result<(), StorageError> {
        let credentials = self.load_credentials().await?;
        let action = self.bucket.head_bucket(Some(&credentials));
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self.http.head(signed).send().await.map_err(|source| {
            StorageError::backend(
                "check S3 storage",
                self.request_error(signed_url.clone(), source),
            )
        })?;

        if response.status().is_success() {
            Ok(())
        } else {
            Err(StorageError::backend(
                "check S3 storage",
                self.response_error(&response),
            ))
        }
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        validate_key(key)?;

        let credentials = self.load_credentials().await?;
        let action = self.bucket.get_object(Some(&credentials), key);
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self.http.get(signed).send().await.map_err(|source| {
            StorageError::backend(
                "get from S3 storage",
                self.request_error(signed_url.clone(), source),
            )
        })?;

        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(StorageError::backend(
                "get from S3 storage",
                self.response_error(&response),
            ));
        }

        let bytes = response.bytes().await.map_err(|source| {
            StorageError::backend(
                "read S3 storage response",
                self.request_error(signed_url, source),
            )
        })?;

        Ok(Some(bytes.to_vec()))
    }

    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StorageError> {
        validate_key(key)?;

        let length = bytes.len().to_string();
        let credentials = self.load_credentials().await?;
        let mut action = self.bucket.put_object(Some(&credentials), key);
        action
            .headers_mut()
            .insert("content-length", length.clone());
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self
            .http
            .put(signed)
            .header("content-length", length)
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|source| {
                StorageError::backend(
                    "upload to S3 storage",
                    self.request_error(signed_url.clone(), source),
                )
            })?;

        if response.status().is_success() {
            Ok(())
        } else {
            Err(StorageError::backend(
                "upload to S3 storage",
                self.response_error(&response),
            ))
        }
    }

    async fn delete(&self, key: &str) -> Result<bool, StorageError> {
        validate_key(key)?;

        let credentials = self.load_credentials().await?;
        let action = self.bucket.head_object(Some(&credentials), key);
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self.http.head(signed).send().await.map_err(|source| {
            StorageError::backend(
                "inspect S3 storage object",
                self.request_error(signed_url.clone(), source),
            )
        })?;

        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        if !status.is_success() {
            return Err(StorageError::backend(
                "delete from S3 storage",
                self.response_error(&response),
            ));
        }

        let action = self.bucket.delete_object(Some(&credentials), key);
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self.http.delete(signed).send().await.map_err(|source| {
            StorageError::backend(
                "delete from S3 storage",
                self.request_error(signed_url.clone(), source),
            )
        })?;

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

            let signed = self
                .signed_url(
                    Method::Get,
                    self.bucket.base_url().clone(),
                    &params,
                    &[],
                    SIGNED_FOR,
                )
                .await?;
            let signed_url = signed.to_string();

            let response = self.http.get(signed).send().await.map_err(|source| {
                StorageError::backend(
                    "list S3 storage",
                    self.request_error(signed_url.clone(), source),
                )
            })?;

            if !response.status().is_success() {
                return Err(StorageError::backend(
                    "list S3 storage",
                    self.response_error(&response),
                ));
            }

            let text = response.text().await.map_err(|source| {
                StorageError::backend(
                    "read S3 storage response",
                    self.request_error(signed_url, source),
                )
            })?;

            let page = parse_list_objects_v2_response(&text).map_err(|error| {
                StorageError::backend(
                    "parse S3 storage listing",
                    io::Error::new(io::ErrorKind::InvalidData, error),
                )
            })?;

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

        let credentials = self.load_credentials().await?;
        let action = self.bucket.head_object(Some(&credentials), key);
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self.http.head(signed).send().await.map_err(|source| {
            StorageError::backend(
                "inspect S3 storage object",
                self.request_error(signed_url.clone(), source),
            )
        })?;

        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(StorageError::backend(
                "inspect S3 storage object",
                self.response_error(&response),
            ));
        }

        let length = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| {
                StorageError::backend(
                    "inspect S3 storage object",
                    S3Error::ResponseFormat {
                        message: "missing or invalid content-length header".to_owned(),
                    },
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

        let credentials = self.load_credentials().await?;
        let mut action = self.bucket.put_object(Some(&credentials), key);
        action
            .headers_mut()
            .insert("content-length", length.clone());
        action
            .headers_mut()
            .insert("x-amz-checksum-sha256", checksum.clone());
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        struct StreamState {
            hasher: Sha256,
            total: u64,
            max: u64,
        }

        let state = Arc::new(Mutex::new(StreamState {
            hasher: Sha256::new(),
            total: 0,
            max: expect.size,
        }));
        let stream_state = Arc::clone(&state);

        // reqwest::Body::wrap_stream requires a 'static stream, while the trait
        // body borrows for '_'. Forward chunks through a bounded channel from a
        // producer future joined with the request, preserving streaming and
        // backpressure without buffering the whole body.
        let (mut sender, receiver) = mpsc::channel::<io::Result<Bytes>>(4);
        let produce = async move {
            let mut body = body;
            while let Some(chunk) = body.next().await {
                let item = match chunk {
                    Ok(chunk) => {
                        let mut state = match stream_state.lock() {
                            Ok(state) => state,
                            Err(_) => {
                                break;
                            }
                        };

                        let next_total = state.total.saturating_add(chunk.len() as u64);
                        if next_total > state.max {
                            Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "upload body exceeds expected size",
                            ))
                        } else {
                            state.total = next_total;
                            state.hasher.update(&chunk);
                            Ok(chunk)
                        }
                    }
                    Err(error) => Err(error),
                };

                let failed = item.is_err();
                if sender.send(item).await.is_err() {
                    break;
                }
                if failed {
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
        let response = response.map_err(|source| {
            StorageError::backend(
                "upload to S3 storage",
                self.request_error(signed_url.clone(), source),
            )
        })?;

        let status = response.status();
        if !status.is_success() {
            return Err(StorageError::backend(
                "upload to S3 storage",
                self.response_error(&response),
            ));
        }

        let (actual_size, actual_hash) = {
            let mut state = state.lock().map_err(|_| {
                StorageError::backend(
                    "upload to S3 storage",
                    S3Error::ResponseFormat {
                        message: "upload hash state lock poisoned".to_owned(),
                    },
                )
            })?;
            let hasher = std::mem::replace(&mut state.hasher, Sha256::new());
            (state.total, hex::encode(hasher.finalize()))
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

    async fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, StorageError> {
        let credentials = self.load_credentials().await?;
        let request = match request {
            Presign::Put {
                key,
                size,
                sha256,
                expires_in,
            } => {
                validate_key(&key)?;
                validate_sha256(&sha256)?;
                validate_expires_in(expires_in)?;

                let checksum = checksum_base64(&sha256)?;
                let length = size.to_string();
                let mut headers = BTreeMap::new();
                headers.insert("content-length".to_owned(), length.clone());
                headers.insert("x-amz-checksum-sha256".to_owned(), checksum.clone());

                let mut action = self.bucket.put_object(Some(&credentials), &key);
                action.headers_mut().insert("content-length", length);
                action
                    .headers_mut()
                    .insert("x-amz-checksum-sha256", checksum);
                let url = action.sign(expires_in).to_string();

                PresignedRequest {
                    url,
                    method: "PUT",
                    headers,
                }
            }
            Presign::Get { key, expires_in } => {
                validate_key(&key)?;
                validate_expires_in(expires_in)?;

                let action = self.bucket.get_object(Some(&credentials), &key);
                let url = action.sign(expires_in).to_string();

                PresignedRequest {
                    url,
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
                validate_key(&upload.key)?;
                if upload.upload_id.is_empty() {
                    return Err(StorageError::InvalidArgument {
                        field: "upload_id",
                        reason: "must not be empty",
                    });
                }
                validate_part_number(part_number)?;
                if !sha256.is_empty() {
                    validate_sha256(&sha256)?;
                }
                validate_expires_in(expires_in)?;

                let part_number =
                    u16::try_from(part_number).map_err(|_| StorageError::InvalidArgument {
                        field: "part_number",
                        reason: "must fit in 16 bits",
                    })?;
                let checksum = if sha256.is_empty() {
                    None
                } else {
                    Some(checksum_base64(&sha256)?)
                };
                let length = size.to_string();
                let mut headers = BTreeMap::new();
                headers.insert("content-length".to_owned(), length.clone());
                if let Some(checksum) = &checksum {
                    headers.insert("x-amz-checksum-sha256".to_owned(), checksum.clone());
                }

                let mut action = self.bucket.upload_part(
                    Some(&credentials),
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
                let url = action.sign(expires_in).to_string();

                PresignedRequest {
                    url,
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
        let signed = self
            .signed_url(
                Method::Post,
                self.bucket.object_url(key),
                &query,
                &headers,
                SIGNED_FOR,
            )
            .await?;
        let signed_url = signed.to_string();

        let response = self
            .http
            .post(signed)
            .header("content-length", "0")
            .send()
            .await
            .map_err(|source| {
                StorageError::backend(
                    "create S3 multipart upload",
                    self.request_error(signed_url.clone(), source),
                )
            })?;

        let status = response.status();
        if !status.is_success() {
            return Err(StorageError::backend(
                "create S3 multipart upload",
                self.response_error(&response),
            ));
        }

        let text = response.text().await.map_err(|source| {
            StorageError::backend(
                "read S3 storage response",
                self.request_error(signed_url, source),
            )
        })?;

        let upload_id = parse_create_multipart_response(&text).map_err(|error| {
            StorageError::backend(
                "parse S3 multipart upload response",
                S3Error::ResponseFormat { message: error },
            )
        })?;
        if upload_id.is_empty() {
            return Err(StorageError::backend(
                "create S3 multipart upload",
                S3Error::ResponseFormat {
                    message: "S3 returned an empty upload id".to_owned(),
                },
            ));
        }

        Ok(MultipartUpload {
            key: key.to_owned(),
            upload_id,
            expected: expect,
        })
    }

    async fn presign_part(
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
        })
        .await?
        .ok_or(StorageError::Unsupported {
            operation: "presigned multipart upload",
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
            return Err(StorageError::InvalidArgument {
                field: "upload_id",
                reason: "must not be empty",
            });
        }
        if parts.is_empty() {
            return Err(StorageError::InvalidArgument {
                field: "parts",
                reason: "must contain at least one part",
            });
        }

        let mut sorted: Vec<&UploadedPart> = parts.iter().collect();
        sorted.sort_by_key(|part| part.part_number);
        for (index, part) in sorted.iter().enumerate() {
            let expected_number =
                u32::try_from(index + 1).map_err(|_| StorageError::InvalidArgument {
                    field: "parts",
                    reason: "too many parts",
                })?;
            if part.part_number != expected_number {
                return Err(StorageError::InvalidArgument {
                    field: "parts",
                    reason: "part numbers must form a contiguous sequence starting at 1",
                });
            }
            if part.etag.is_empty() {
                return Err(StorageError::InvalidArgument {
                    field: "etag",
                    reason: "must not be empty",
                });
            }
        }

        let etags = sorted
            .iter()
            .map(|part| part.etag.as_str())
            .collect::<Vec<_>>();
        let body = complete_multipart_body(&etags);
        let query = [("uploadId", upload.upload_id.clone())];
        let headers = [("content-type", "application/xml".to_owned())];
        let signed = self
            .signed_url(
                Method::Post,
                self.bucket.object_url(&upload.key),
                &query,
                &headers,
                SIGNED_FOR,
            )
            .await?;
        let signed_url = signed.to_string();

        let response = self
            .http
            .post(signed)
            .header("content-type", "application/xml")
            .body(body)
            .send()
            .await
            .map_err(|source| {
                StorageError::backend(
                    "complete S3 multipart upload",
                    self.request_error(signed_url.clone(), source),
                )
            })?;

        let status = response.status();
        if !status.is_success() {
            return Err(StorageError::backend(
                "complete S3 multipart upload",
                self.response_error(&response),
            ));
        }

        let text = response.text().await.map_err(|source| {
            StorageError::backend(
                "read S3 storage response",
                self.request_error(signed_url, source),
            )
        })?;

        parse_complete_multipart_response(&text).map_err(|error| {
            StorageError::backend(
                "complete S3 multipart upload",
                S3Error::ResponseFormat { message: error },
            )
        })?;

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
            return Err(StorageError::InvalidArgument {
                field: "upload_id",
                reason: "must not be empty",
            });
        }

        self.abort_multipart_raw(&upload.key, &upload.upload_id)
            .await
    }

    async fn delete_prefix(&self, prefix: &str) -> Result<(), StorageError> {
        validate_prefix(prefix)?;

        let files = self.list(prefix).await?;
        let credentials = self.load_credentials().await?;
        for file in files {
            let action = self.bucket.delete_object(Some(&credentials), &file.key);
            let signed = action.sign(SIGNED_FOR);
            let signed_url = signed.to_string();

            let response = self.http.delete(signed).send().await.map_err(|source| {
                StorageError::backend(
                    "delete from S3 storage",
                    self.request_error(signed_url.clone(), source),
                )
            })?;

            let status = response.status();
            if !status.is_success() && status != StatusCode::NOT_FOUND {
                return Err(StorageError::backend(
                    "delete from S3 storage",
                    self.response_error(&response),
                ));
            }
        }

        self.abort_multipart_uploads_under(prefix).await?;
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn sign_request(
    bucket: &S3Bucket,
    credentials: &Credentials,
    time: &Timestamp,
    method: Method,
    url: Url,
    query: &[(&str, String)],
    headers: &[(&str, String)],
    expires_in: Duration,
) -> Url {
    let mut query = query.to_vec();
    query.sort_by(|(left_key, left_value), (right_key, right_value)| {
        left_key
            .cmp(right_key)
            .then_with(|| left_value.cmp(right_value))
    });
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
}

fn parse_xml_document(xml: &str) -> Result<XmlNode, String> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    loop {
        match reader.read_event().map_err(|error| error.to_string())? {
            Event::Start(start) => {
                stack.push(XmlNode {
                    name: local_xml_name(start.name()),
                    ..XmlNode::default()
                });
            }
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

fn parse_list_objects_v2_response(xml: &str) -> Result<ListObjectsV2Page, String> {
    let root = parse_xml_document(xml)?;
    if root.name != "ListBucketResult" {
        return Err(format!("unexpected root element '{}'", root.name));
    }
    let encoding_type = root.child_text("EncodingType").map(str::trim);
    let url_encoded = encoding_type == Some("url");
    let is_truncated = match root.child_text("IsTruncated") {
        Some(value) => Some(parse_bool_xml(value)?),
        None => None,
    };
    let next_continuation_token = match (is_truncated, root.child_text("NextContinuationToken")) {
        (Some(false), _) => None,
        (_, Some(token)) if !token.is_empty() => Some(token.to_owned()),
        (Some(true), _) => {
            return Err("truncated listing is missing NextContinuationToken".to_owned());
        }
        (None, _) => None,
    };
    let mut entries = Vec::new();
    for content in root
        .children
        .iter()
        .filter(|child| child.name == "Contents")
    {
        let mut key = content
            .child_text("Key")
            .ok_or_else(|| "listed object is missing Key".to_owned())?
            .to_owned();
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
    let root = parse_xml_document(xml)?;
    if root.name != "ListMultipartUploadsResult" {
        return Err(format!("unexpected root element '{}'", root.name));
    }
    let is_truncated = match root.child_text("IsTruncated") {
        Some(value) => Some(parse_bool_xml(value)?),
        None => None,
    };
    let mut uploads = Vec::new();
    for upload in root.children.iter().filter(|child| child.name == "Upload") {
        uploads.push(ListedMultipartUpload {
            key: upload
                .child_text("Key")
                .ok_or_else(|| "multipart upload is missing Key".to_owned())?
                .to_owned(),
            upload_id: upload
                .child_text("UploadId")
                .ok_or_else(|| "multipart upload is missing UploadId".to_owned())?
                .to_owned(),
        });
    }
    Ok(ListMultipartUploadsResponse {
        is_truncated,
        next_key_marker: root.child_text("NextKeyMarker").map(str::to_owned),
        next_upload_id_marker: root.child_text("NextUploadIdMarker").map(str::to_owned),
        uploads,
    })
}

fn parse_create_multipart_response(xml: &str) -> Result<String, String> {
    let root = parse_xml_document(xml)?;
    if root.name != "InitiateMultipartUploadResult" {
        return Err(format!("unexpected root element '{}'", root.name));
    }
    Ok(root
        .child_text("UploadId")
        .ok_or_else(|| "multipart upload response is missing UploadId".to_owned())?
        .to_owned())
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
    let mut body = String::from("<CompleteMultipartUpload>");
    for (index, etag) in etags.iter().enumerate() {
        body.push_str("<Part><ETag>");
        push_xml_escaped(&mut body, etag);
        body.push_str("</ETag><PartNumber>");
        body.push_str(&(index + 1).to_string());
        body.push_str("</PartNumber></Part>");
    }
    body.push_str("</CompleteMultipartUpload>");
    body
}

fn push_xml_escaped(out: &mut String, value: &str) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
}

fn url_decode_in_place(value: &mut String) {
    let plus_decoded = value.replace('+', " ");
    if let Ok(decoded) = percent_decode_str(&plus_decoded).decode_utf8() {
        *value = decoded.into_owned();
    }
}

/// Reads the region from the standard AWS variables.
fn region() -> String {
    env_value("AWS_REGION")
        .or_else(|| env_value("AWS_DEFAULT_REGION"))
        .unwrap_or_else(|| String::from("us-east-1"))
}

/// The endpoint to use for an s3:// URL, and whether it was overridden.
fn endpoint(region: &str) -> Result<(Url, bool), S3Error> {
    if let Some(value) = env_value("AWS_ENDPOINT_URL_S3").or_else(|| env_value("AWS_ENDPOINT_URL"))
    {
        let url = Url::parse(&value).map_err(|source| S3Error::EndpointUrl { value, source })?;
        return Ok((url, true));
    }

    let value = format!("https://s3.{region}.amazonaws.com");
    let url = Url::parse(&value).map_err(|source| S3Error::EndpointUrl { value, source })?;
    Ok((url, false))
}

fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Everything that can go wrong configuring or talking to S3.
#[derive(Debug)]
enum S3Error {
    /// The bucket URL isn't a URL.
    Url {
        url: String,
        source: url::ParseError,
    },
    /// The bucket URL uses a scheme other than s3, http or https.
    Scheme { url: String },
    /// An s3:// URL has no bucket name.
    MissingBucket { url: String },
    /// An s3:// URL includes a path.
    BucketPath { url: String },
    /// An http(s):// URL doesn't name exactly one bucket.
    BucketUrl { url: String },
    /// The AWS_ENDPOINT_URL* override isn't a URL.
    EndpointUrl {
        value: String,
        source: url::ParseError,
    },
    /// The endpoint can't be used as an S3 endpoint.
    Endpoint(rusty_s3::BucketError),
    /// AWS_ACCESS_KEY_ID or AWS_SECRET_ACCESS_KEY is missing when required.
    MissingCredentials,
    /// The EC2 metadata endpoint override isn't a URL.
    MetadataEndpoint {
        value: String,
        source: url::ParseError,
    },
    /// A request to the EC2 metadata service couldn't be sent or read.
    MetadataRequest {
        operation: &'static str,
        source: reqwest::Error,
    },
    /// The EC2 metadata service returned a failure status.
    MetadataStatus {
        operation: &'static str,
        status: StatusCode,
    },
    /// The EC2 metadata service returned a response without a usable field.
    MetadataFormat { field: &'static str },
    /// The HTTP client couldn't be built.
    Client(reqwest::Error),
    /// The request couldn't be sent.
    Request {
        bucket: String,
        url: String,
        source: reqwest::Error,
    },
    /// S3 answered with a failure status.
    Response {
        bucket: String,
        status: StatusCode,
        region: Option<String>,
    },
    /// S3 returned a response that could not be understood.
    ResponseFormat { message: String },
}

impl fmt::Display for S3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url { url, source } => {
                write!(f, "bucket URL '{url}' is not valid: {source}")
            }
            Self::Scheme { url } => write!(
                f,
                "bucket URL '{url}' must be s3://<bucket> or http(s)://<endpoint>/<bucket>"
            ),
            Self::MissingBucket { url } => write!(f, "'{url}' does not name a bucket"),
            Self::BucketPath { url } => {
                write!(f, "'{url}' must not include a path; use s3://<bucket>")
            }
            Self::BucketUrl { url } => write!(
                f,
                "'{url}' must name exactly one bucket: http(s)://<endpoint>/<bucket>"
            ),
            Self::EndpointUrl { value, source } => {
                write!(f, "AWS endpoint '{value}' is not valid: {source}")
            }
            Self::Endpoint(source) => write!(f, "invalid S3 endpoint: {source}"),
            Self::MissingCredentials => write!(
                f,
                "no S3 credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY (and AWS_SESSION_TOKEN when using temporary credentials), or attach an IAM role to the EC2 instance"
            ),
            Self::MetadataEndpoint { value, source } => {
                write!(f, "EC2 metadata endpoint '{value}' is not valid: {source}")
            }
            Self::MetadataRequest { operation, source } => {
                write!(
                    f,
                    "could not reach the EC2 metadata service to {operation}: {source}"
                )
            }
            Self::MetadataStatus { operation, status } => {
                write!(f, "EC2 metadata service returned {status} to {operation}")
            }
            Self::MetadataFormat { field } => {
                write!(f, "EC2 metadata response has no usable {field}")
            }
            Self::Client(source) => write!(f, "could not build the S3 HTTP client: {source}"),
            Self::Request {
                bucket,
                url,
                source,
            } => {
                write!(f, "could not reach S3 bucket '{bucket}' ({url}): {source}")
            }
            Self::Response {
                bucket,
                status,
                region,
            } => {
                write!(f, "S3 bucket '{bucket}' returned {status}")?;

                match status.as_u16() {
                    301 | 307 => {
                        if let Some(region) = region {
                            write!(f, " (wrong region; try AWS_REGION={region})")?;
                        } else {
                            write!(f, " (wrong region)")?;
                        }
                    }
                    403 => write!(
                        f,
                        " (access denied: check the credentials and the s3:ListBucket permission)"
                    )?,
                    404 => write!(f, " (the bucket does not exist)")?,
                    500..=599 => write!(f, " (S3 service error)")?,
                    _ => {}
                }

                Ok(())
            }
            Self::ResponseFormat { message } => write!(f, "invalid S3 response: {message}"),
        }
    }
}

impl StdError for S3Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Url { source, .. }
            | Self::EndpointUrl { source, .. }
            | Self::MetadataEndpoint { source, .. } => Some(source),
            Self::Endpoint(source) => Some(source),
            Self::Client(source)
            | Self::Request { source, .. }
            | Self::MetadataRequest { source, .. } => Some(source),
            Self::Scheme { .. }
            | Self::MissingBucket { .. }
            | Self::BucketPath { .. }
            | Self::BucketUrl { .. }
            | Self::MissingCredentials
            | Self::MetadataStatus { .. }
            | Self::MetadataFormat { .. }
            | Self::Response { .. }
            | Self::ResponseFormat { .. } => None,
        }
    }
}
#[allow(deprecated)]
fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn parses_metadata_credentials() {
        let json = r#"{
            "Code": "Success",
            "AccessKeyId": "ASIAEXAMPLEKEY",
            "SecretAccessKey": "example-secret",
            "Token": "example-token",
            "Expiration": "2026-12-22T23:10:09Z"
        }"#;

        let parsed = parse_metadata_credentials(json).expect("metadata credentials should parse");
        assert_eq!(parsed.credentials.key(), "ASIAEXAMPLEKEY");
        assert_eq!(parsed.credentials.secret(), "example-secret");
        assert_eq!(parsed.credentials.token(), Some("example-token"));
        assert_eq!(
            parsed.expires_at,
            "2026-12-22T23:10:09Z"
                .parse::<Timestamp>()
                .expect("sample expiration should parse")
        );
    }

    #[test]
    fn parses_list_multipart_uploads_response() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <ListMultipartUploadsResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
            <Bucket>bucket</Bucket>
            <KeyMarker></KeyMarker>
            <UploadIdMarker></UploadIdMarker>
            <NextKeyMarker>tenants/t1/files/b</NextKeyMarker>
            <NextUploadIdMarker>upload-2</NextUploadIdMarker>
            <MaxUploads>1000</MaxUploads>
            <IsTruncated>true</IsTruncated>
            <Upload>
                <Key>tenants/t1/files/a</Key>
                <UploadId>upload-1</UploadId>
            </Upload>
        </ListMultipartUploadsResult>
        "#;

        let parsed: ListMultipartUploadsResponse =
            parse_list_multipart_uploads_response(xml).expect("sample response should parse");
        assert_eq!(parsed.is_truncated, Some(true));
        assert_eq!(
            parsed.next_key_marker.as_deref(),
            Some("tenants/t1/files/b")
        );
        assert_eq!(parsed.next_upload_id_marker.as_deref(), Some("upload-2"));
        assert_eq!(parsed.uploads.len(), 1);
        assert_eq!(parsed.uploads[0].key, "tenants/t1/files/a");
        assert_eq!(parsed.uploads[0].upload_id, "upload-1");
    }

    #[test]
    fn encodes_sha256_checksum_as_base64() {
        let checksum =
            checksum_base64("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
                .expect("valid sha256 should encode");
        assert_eq!(checksum, "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=");
    }

    #[test]
    fn parses_list_objects_v2_response() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
            <IsTruncated>true</IsTruncated>
            <NextContinuationToken>token-2</NextContinuationToken>
            <EncodingType>url</EncodingType>
            <Contents>
                <Key>tenants/t1/a+b%2Fc</Key>
                <Size>42</Size>
            </Contents>
        </ListBucketResult>"#;
        let page = parse_list_objects_v2_response(xml).expect("sample listing should parse");
        assert_eq!(page.entries, vec![("tenants/t1/a b/c".to_owned(), 42)]);
        assert_eq!(page.next_continuation_token.as_deref(), Some("token-2"));
    }

    #[test]
    fn parses_create_and_complete_multipart_responses() {
        let create = r#"<InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><UploadId>upload-1</UploadId></InitiateMultipartUploadResult>"#;
        assert_eq!(
            parse_create_multipart_response(create).expect("create response should parse"),
            "upload-1"
        );
        let complete = r#"<CompleteMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><ETag>"etag"</ETag></CompleteMultipartUploadResult>"#;
        parse_complete_multipart_response(complete).expect("complete response should parse");
        let error = r#"<Error><Code>InternalError</Code><Message>try again</Message></Error>"#;
        assert!(parse_complete_multipart_response(error).is_err());
    }

    #[test]
    fn builds_complete_multipart_body() {
        assert_eq!(
            complete_multipart_body(&["\"etag-1\"", "etag-2"]),
            "<CompleteMultipartUpload><Part><ETag>&quot;etag-1&quot;</ETag><PartNumber>1</PartNumber></Part><Part><ETag>etag-2</ETag><PartNumber>2</PartNumber></Part></CompleteMultipartUpload>"
        );
    }

    #[test]
    fn signs_list_objects_v2_like_rusty_s3() {
        let bucket = S3Bucket::new(
            Url::parse("https://s3.amazonaws.com").unwrap(),
            UrlStyle::VirtualHost,
            "examplebucket",
            "us-east-1",
        )
        .unwrap();
        let credentials = Credentials::new(
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        );
        let time = Timestamp::from_second(1_369_353_600).unwrap();
        let query = [
            ("list-type", "2".to_owned()),
            ("encoding-type", "url".to_owned()),
        ];
        let url = sign_request(
            &bucket,
            &credentials,
            &time,
            Method::Get,
            bucket.base_url().clone(),
            &query,
            &[],
            Duration::from_secs(86400),
        );
        assert_eq!(
            url.as_str(),
            "https://examplebucket.s3.amazonaws.com/?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request&X-Amz-Date=20130524T000000Z&X-Amz-Expires=86400&X-Amz-SignedHeaders=host&encoding-type=url&list-type=2&X-Amz-Signature=58e7f65928710f045f6a7e1f7a32b3426b4895900fad799db66faa3ff8b18bd5"
        );
    }
}
