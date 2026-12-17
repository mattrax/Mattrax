//! S3 implementation of Mattrax file storage.
//!
//! Requests are built and signed with rusty_s3, which is Sans-IO and pulls no
//! proc macros, and sent with reqwest. Only the operations Mattrax needs are
//! implemented, so the dependency tree stays small.

use std::env;
use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::io;
use std::time::Duration;

use mttx_storage::{Error as StorageError, FileInfo, Storage, validate_key, validate_prefix};
use reqwest::StatusCode;
use rusty_s3::actions::ListObjectsV2;
use rusty_s3::{Bucket as S3Bucket, Credentials, S3Action, UrlStyle};
use url::Url;

/// How long a signed request stays valid.
const SIGNED_FOR: Duration = Duration::from_secs(60);

/// How long to wait for S3 before giving up.
const TIMEOUT: Duration = Duration::from_secs(10);

/// File storage backed by an S3-compatible bucket.
#[derive(Clone, Debug)]
pub struct S3Storage {
    bucket: S3Bucket,
    credentials: Credentials,
    /// The URL as configured, used in error messages.
    url: String,
    http: reqwest::Client,
}

impl S3Storage {
    /// Parses a storage URL and reads credentials from the environment.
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
    /// optionally AWS_SESSION_TOKEN.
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

        let credentials = Credentials::from_env().ok_or(S3Error::MissingCredentials)?;

        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(S3Error::Client)?;

        Ok(Self {
            bucket,
            credentials,
            url: url.to_owned(),
            http,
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
        S3Error::Request {
            bucket: self.url.clone(),
            url,
            source,
        }
    }
}

impl Storage for S3Storage {
    fn kind(&self) -> &'static str {
        "s3"
    }

    async fn health(&self) -> Result<(), StorageError> {
        let action = self.bucket.head_bucket(Some(&self.credentials));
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

    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> + Send {
        let key = key.to_owned();

        async move {
            validate_key(&key)?;

            let action = self.bucket.get_object(Some(&self.credentials), &key);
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
    }

    fn put(
        &self,
        key: &str,
        bytes: &[u8],
    ) -> impl Future<Output = Result<(), StorageError>> + Send {
        let key = key.to_owned();
        let bytes = bytes.to_vec();

        async move {
            validate_key(&key)?;

            let length = bytes.len().to_string();
            let mut action = self.bucket.put_object(Some(&self.credentials), &key);
            action
                .headers_mut()
                .insert("content-length", length.clone());
            let signed = action.sign(SIGNED_FOR);
            let signed_url = signed.to_string();

            let response = self
                .http
                .put(signed)
                .header("content-length", length)
                .body(bytes)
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
    }

    fn delete(&self, key: &str) -> impl Future<Output = Result<bool, StorageError>> + Send {
        let key = key.to_owned();

        async move {
            validate_key(&key)?;

            let action = self.bucket.head_object(Some(&self.credentials), &key);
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

            let action = self.bucket.delete_object(Some(&self.credentials), &key);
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
    }

    fn list(
        &self,
        prefix: &str,
    ) -> impl Future<Output = Result<Vec<FileInfo>, StorageError>> + Send {
        let prefix = prefix.to_owned();

        async move {
            validate_prefix(&prefix)?;

            let mut files = Vec::new();
            let mut continuation: Option<String> = None;

            loop {
                let mut action = self.bucket.list_objects_v2(Some(&self.credentials));
                action.with_prefix(prefix.as_str());
                if let Some(token) = continuation.as_deref() {
                    action.with_continuation_token(token);
                }

                let signed = action.sign(SIGNED_FOR);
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

                let page = ListObjectsV2::parse_response(&text).map_err(|error| {
                    StorageError::backend(
                        "parse S3 storage listing",
                        io::Error::new(io::ErrorKind::InvalidData, error.to_string()),
                    )
                })?;

                files.extend(page.contents.into_iter().map(|content| FileInfo {
                    key: content.key,
                    size: content.size.unwrap_or(0),
                }));

                continuation = page.next_continuation_token;
                if continuation.is_none() {
                    break;
                }
            }

            files.sort_by(|left, right| left.key.cmp(&right.key));
            Ok(files)
        }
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
    Scheme {
        /// The URL as configured.
        url: String,
    },
    /// An s3:// URL has no bucket name.
    MissingBucket {
        /// The URL as configured.
        url: String,
    },
    /// An s3:// URL includes a path.
    BucketPath {
        /// The URL as configured.
        url: String,
    },
    /// An http(s):// URL doesn't name exactly one bucket.
    BucketUrl {
        /// The URL as configured.
        url: String,
    },
    /// The AWS_ENDPOINT_URL* override isn't a URL.
    EndpointUrl {
        /// The variable's value.
        value: String,
        source: url::ParseError,
    },
    /// The endpoint can't be used as an S3 endpoint.
    Endpoint(rusty_s3::BucketError),
    /// AWS_ACCESS_KEY_ID or AWS_SECRET_ACCESS_KEY is missing.
    MissingCredentials,
    /// The HTTP client couldn't be built.
    Client(reqwest::Error),
    /// The request couldn't be sent.
    Request {
        /// The bucket URL as configured.
        bucket: String,
        /// The signed request URL.
        url: String,
        source: reqwest::Error,
    },
    /// S3 answered with a failure status.
    Response {
        /// The bucket URL as configured.
        bucket: String,
        /// The status S3 returned.
        status: StatusCode,
        /// The x-amz-bucket-region header, when present.
        region: Option<String>,
    },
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
                "no S3 credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY (and AWS_SESSION_TOKEN when using temporary credentials)"
            ),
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
        }
    }
}

impl StdError for S3Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Url { source, .. } | Self::EndpointUrl { source, .. } => Some(source),
            Self::Endpoint(source) => Some(source),
            Self::Client(source) | Self::Request { source, .. } => Some(source),
            Self::Scheme { .. }
            | Self::MissingBucket { .. }
            | Self::BucketPath { .. }
            | Self::BucketUrl { .. }
            | Self::MissingCredentials
            | Self::Response { .. } => None,
        }
    }
}
