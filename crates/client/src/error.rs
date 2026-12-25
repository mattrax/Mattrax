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
        write!(f, "{}: {}", self.problem.code, self.problem.detail)?;
        write_hint(f, &self.problem.code)
    }
}

/// What the person can do about a problem whose detail alone doesn't say.
pub fn problem_hint(code: &str) -> Option<&'static str> {
    match code {
        "device-limit-reached" => Some(
            "the tenant's `max_devices` or its enrollment limit from Mattrax Cloud Services is reached; a subscription on mattrax.app lifts the enrollment limit (`mttx services status` shows it)",
        ),
        "services-unavailable" => Some("Mattrax Cloud Services is having an issue, try again"),
        _ => None,
    }
}

fn write_hint(f: &mut fmt::Formatter<'_>, code: &str) -> fmt::Result {
    match problem_hint(code) {
        Some(hint) => write!(f, "\nhint: {hint}"),
        None => Ok(()),
    }
}

impl std::error::Error for ApiError {}

/// A typed API error response, with its problem body and status.
#[derive(Debug)]
pub struct ApiFailure<E> {
    pub status: StatusCode,
    pub problem: Problem,
    pub error: E,
}

impl<E> ApiFailure<E> {
    pub fn into_error(self) -> Error {
        Error::Api(Box::new(ApiError {
            status: self.status,
            problem: self.problem,
        }))
    }
}

/// The result of a typed client call: the endpoint's typed error, or another
/// client failure such as transport.
#[derive(Debug)]
pub enum CallError<E> {
    Api(Box<ApiFailure<E>>),
    Other(Error),
}

impl<E> CallError<E> {
    pub fn into_error(self) -> Error {
        match self {
            Self::Api(failure) => failure.into_error(),
            Self::Other(error) => error,
        }
    }

    pub fn api(&self) -> Option<&E> {
        match self {
            Self::Api(failure) => Some(&failure.error),
            Self::Other(_) => None,
        }
    }
}

impl<E: fmt::Display> fmt::Display for CallError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(failure) => {
                write!(f, "{}: {}", failure.problem.code, failure.error)?;
                write_hint(f, &failure.problem.code)
            }
            Self::Other(error) => write!(f, "{error}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for CallError<E> {}

/// Anything that can go wrong in a client call.
#[derive(Debug)]
pub enum Error {
    Http(mttx_egress::Error),
    Json(serde_json::Error),
    Api(Box<ApiError>),
    Credentials(String),
    /// No credential is available for the server. Run `mttx auth login`.
    NotSignedIn {
        server: String,
    },
    /// No stored session works for the tenant, and the Mattrax account can't
    /// stand in for one.
    TenantSignInNeeded {
        server: String,
        tenant: mttx_domain::TenantId,
        /// Whether the tenant offers Mattrax SSO, so `mttx auth login` would do.
        mattrax: bool,
    },
    /// The Mattrax account isn't signed in, or its session ended.
    AccountSignedOut,
    /// Cloud Services refused because the account may not do this (`403 not_allowed`).
    NotAllowed(String),
    Other(String),
    /// Configuration diagnostics produced before a request was sent.
    Config(Diagnostics),
}

impl Error {
    pub fn session_expired() -> Self {
        Self::Api(Box::new(ApiError {
            status: StatusCode::UNAUTHORIZED,
            problem: Problem::new(
                StatusCode::UNAUTHORIZED,
                "session-expired",
                "this sign-in has expired; sign in again",
            ),
        }))
    }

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
            Self::Credentials(message) | Self::NotAllowed(message) | Self::Other(message) => {
                f.write_str(message)
            }
            Self::NotSignedIn { server } => {
                write!(
                    f,
                    "not signed in to {server}; run `mttx auth login --server {server}`"
                )
            }
            Self::TenantSignInNeeded {
                server,
                tenant,
                mattrax,
            } => {
                write!(
                    f,
                    "not signed in to tenant {tenant} on {server}; run `mttx auth login --server {server} --tenant {tenant}`"
                )?;
                if *mattrax {
                    f.write_str(", or `mttx auth login` to use your Mattrax account")?;
                }
                Ok(())
            }
            Self::AccountSignedOut => {
                f.write_str("not signed in to your Mattrax account; run `mttx auth login`")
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
