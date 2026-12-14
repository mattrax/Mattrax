//! A small S3-compatible client, used for health checks.
//!
//! Requests are built and signed with [`rusty_s3`], which is Sans-IO and pulls
//! no proc macros, and sent with `reqwest`. Only the operations the server
//! needs are implemented, so the dependency tree stays small.

use std::env;
use std::error::Error as StdError;
use std::fmt;
use std::time::Duration;

use reqwest::StatusCode;
use rusty_s3::{Bucket as S3Bucket, Credentials, S3Action, UrlStyle};
use url::Url;

/// How long a signed request stays valid.
const SIGNED_FOR: Duration = Duration::from_secs(60);

/// How long to wait for S3 before giving up.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A configured S3-compatible bucket.
#[derive(Clone, Debug)]
pub struct Bucket {
    bucket: S3Bucket,
    credentials: Credentials,
    /// The URL as configured, used in error messages.
    url: String,
    http: reqwest::Client,
}

impl Bucket {
    /// Parses a bucket URL and reads credentials from the environment.
    ///
    /// Two forms are supported:
    ///
    /// - `s3://bucket`: AWS S3. The endpoint comes from `AWS_ENDPOINT_URL_S3`
    ///   or `AWS_ENDPOINT_URL` when set, otherwise
    ///   `https://s3.<region>.amazonaws.com`. The region comes from
    ///   `AWS_REGION` or `AWS_DEFAULT_REGION`, defaulting to `us-east-1`.
    /// - `http(s)://endpoint/bucket`: an S3-compatible endpoint, addressed
    ///   path style, for example `http://localhost:9000/mattrax`.
    ///
    /// Credentials come from `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and
    /// optionally `AWS_SESSION_TOKEN`.
    pub fn from_url(url: &str) -> Result<Self, Error> {
        let parsed = Url::parse(url).map_err(|source| Error::Url {
            url: url.to_owned(),
            source,
        })?;

        let region = region();
        let (endpoint, style, bucket) = match parsed.scheme() {
            "s3" => {
                let bucket = parsed
                    .host_str()
                    .filter(|host| !host.is_empty())
                    .ok_or_else(|| Error::MissingBucket {
                        url: url.to_owned(),
                    })?;

                if !parsed.path().is_empty() && parsed.path() != "/" {
                    return Err(Error::BucketPath {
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
                    return Err(Error::BucketUrl {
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
                return Err(Error::Scheme {
                    url: url.to_owned(),
                });
            }
        };

        let bucket = S3Bucket::new(endpoint, style, bucket, region).map_err(Error::Endpoint)?;

        let credentials = Credentials::from_env().ok_or(Error::MissingCredentials)?;

        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(Error::Client)?;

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

    /// Sends `HeadBucket` and turns a failure status into an error.
    pub async fn check(&self) -> Result<(), Error> {
        let action = self.bucket.head_bucket(Some(&self.credentials));
        let signed = action.sign(SIGNED_FOR);
        let signed_url = signed.to_string();

        let response = self
            .http
            .head(signed)
            .send()
            .await
            .map_err(|source| Error::Request {
                bucket: self.url.clone(),
                url: signed_url,
                source,
            })?;

        let status = response.status();
        if status.is_success() {
            return Ok(());
        }

        Err(Error::Response {
            bucket: self.url.clone(),
            status,
            region: response
                .headers()
                .get("x-amz-bucket-region")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        })
    }
}

/// Reads the region from the standard AWS variables.
fn region() -> String {
    env_value("AWS_REGION")
        .or_else(|| env_value("AWS_DEFAULT_REGION"))
        .unwrap_or_else(|| String::from("us-east-1"))
}

/// The endpoint to use for an `s3://` URL, and whether it was overridden.
fn endpoint(region: &str) -> Result<(Url, bool), Error> {
    if let Some(value) = env_value("AWS_ENDPOINT_URL_S3").or_else(|| env_value("AWS_ENDPOINT_URL"))
    {
        let url = Url::parse(&value).map_err(|source| Error::EndpointUrl { value, source })?;
        return Ok((url, true));
    }

    let value = format!("https://s3.{region}.amazonaws.com");
    let url = Url::parse(&value).map_err(|source| Error::EndpointUrl { value, source })?;
    Ok((url, false))
}

fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Everything that can go wrong configuring or checking the bucket.
#[derive(Debug)]
pub enum Error {
    /// The bucket URL isn't a URL.
    Url {
        url: String,
        source: url::ParseError,
    },
    /// The bucket URL uses a scheme other than `s3`, `http` or `https`.
    Scheme {
        /// The URL as configured.
        url: String,
    },
    /// An `s3://` URL has no bucket name.
    MissingBucket {
        /// The URL as configured.
        url: String,
    },
    /// An `s3://` URL includes a path.
    BucketPath {
        /// The URL as configured.
        url: String,
    },
    /// An `http(s)://` URL doesn't name exactly one bucket.
    BucketUrl {
        /// The URL as configured.
        url: String,
    },
    /// The `AWS_ENDPOINT_URL*` override isn't a URL.
    EndpointUrl {
        /// The variable's value.
        value: String,
        source: url::ParseError,
    },
    /// The endpoint can't be used as an S3 endpoint.
    Endpoint(rusty_s3::BucketError),
    /// `AWS_ACCESS_KEY_ID` or `AWS_SECRET_ACCESS_KEY` is missing.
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
        /// The `x-amz-bucket-region` header, when present.
        region: Option<String>,
    },
}

impl fmt::Display for Error {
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

impl StdError for Error {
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
