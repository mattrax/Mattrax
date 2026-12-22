//! Error types for the Mattrax client library.

use std::fmt;

use http::StatusCode;
use mttx_api::Problem;
use mttx_config::Diagnostics;

/// An API error response.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub problem: Problem,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.problem.code, self.problem.detail)
    }
}

impl std::error::Error for ApiError {}

/// Anything that can go wrong in a client call.
#[derive(Debug)]
pub enum Error {
    Http(mttx_egress::Error),
    Json(serde_json::Error),
    Api(Box<ApiError>),
    Credentials(String),
    /// No credential is available for the server. Run `mttx auth login`.
    NotSignedIn { server: String },
    Other(String),
    /// Configuration diagnostics produced before a request was sent.
    Config(Diagnostics),
}

impl Error {
    /// The server refused the session because it expired. Signing in again
    /// fixes it, so `mttx` does that and retries the command.
    pub fn is_session_expired(&self) -> bool {
        matches!(self, Self::Api(error) if error.problem.code == "session-expired")
    }

    /// The API problem code, when the server answered with one.
    pub fn api_code(&self) -> Option<&str> {
        match self {
            Self::Api(error) => Some(error.problem.code.as_str()),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => write!(f, "request failed: {error}"),
            Self::Json(error) => write!(f, "could not parse response: {error}"),
            Self::Api(error) => write!(f, "{error}"),
            Self::Credentials(message) | Self::Other(message) => f.write_str(message),
            Self::NotSignedIn { server } => {
                write!(f, "not signed in to {server}; run `mttx auth login`")
            }
            Self::Config(diagnostics) => f.write_str(&diagnostics.render()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Api(error) => Some(error.as_ref()),
            Self::Config(diagnostics) => Some(diagnostics),
            _ => None,
        }
    }
}

impl From<mttx_egress::Error> for Error {
    fn from(error: mttx_egress::Error) -> Self {
        Self::Http(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<Diagnostics> for Error {
    fn from(diagnostics: Diagnostics) -> Self {
        Self::Config(diagnostics)
    }
}
