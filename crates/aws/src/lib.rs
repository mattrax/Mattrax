//! AWS access for Mattrax: credentials from the environment or the EC2
//! instance role, SigV4 request signing and the SES v2 client.

#![expect(
    clippy::disallowed_methods,
    reason = "the AWS client runs outside the test world, on AWS's own environment variables and HTTP client"
)]

mod credentials;
mod ses;
mod sigv4;

pub use credentials::{Credentials, CredentialsProvider};
pub use ses::{OutboundEmail, Ses, SesError};
pub use sigv4::{Request, SignedRequest, sign};

use std::error::Error as StdError;
use std::fmt;

use reqwest::StatusCode;

/// Everything that can go wrong finding AWS credentials.
#[derive(Debug)]
pub enum CredentialsError {
    /// Only one of AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY is set, or
    /// instance metadata is disabled with neither set.
    Missing,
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
}

impl fmt::Display for CredentialsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(
                f,
                "no AWS credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY (and AWS_SESSION_TOKEN when using temporary credentials), or attach an IAM role to the EC2 instance"
            ),
            Self::MetadataEndpoint { value, source } => {
                write!(f, "EC2 metadata endpoint '{value}' is not valid: {source}")
            }
            Self::MetadataRequest { operation, source } => write!(
                f,
                "could not reach the EC2 metadata service to {operation}: {source}"
            ),
            Self::MetadataStatus { operation, status } => {
                write!(f, "EC2 metadata service returned {status} to {operation}")
            }
            Self::MetadataFormat { field } => {
                write!(f, "EC2 metadata response has no usable {field}")
            }
        }
    }
}

impl StdError for CredentialsError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::MetadataEndpoint { source, .. } => Some(source),
            Self::MetadataRequest { source, .. } => Some(source),
            Self::Missing | Self::MetadataStatus { .. } | Self::MetadataFormat { .. } => None,
        }
    }
}

pub(crate) fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
