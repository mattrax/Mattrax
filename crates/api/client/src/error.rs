//! Error types for the Mattrax client library.

use std::fmt;

use http::StatusCode;
use mttx_api::EndpointError;
use mttx_config::Diagnostics;
use serde::de::DeserializeOwned;

/// A typed error response: the endpoint's error, and the status it was sent with.
#[derive(Debug)]
pub struct ApiFailure<E> {
    pub status: StatusCode,
    pub error: E,
}

impl<E: EndpointError> fmt::Display for ApiFailure<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.error.code();
        let detail = self.error.detail();
        if code.is_empty() {
            f.write_str(detail)?;
        } else {
            write!(f, "{code}: {detail}")?;
        }
        let hint = match code {
            "device-limit-reached" => {
                "the tenant's `max_devices` is reached, or on Mattrax Cloud it has used its free devices without a subscription; subscribe on mattrax.app (`mttx services status` shows the tenant's device allowance)"
            }
            "services-unavailable" => "Mattrax Cloud Services is having an issue, try again",
            _ => return Ok(()),
        };
        write!(f, "\nhint: {hint}")
    }
}

/// The result of a typed client call: the endpoint's typed error, or another
/// client failure such as transport.
///
/// Not a `std::error::Error`, so `?` can't box it into an untyped error and
/// lose a session that has expired. Convert it with `Error::from`.
#[derive(Debug)]
pub enum CallError<E> {
    Api(Box<ApiFailure<E>>),
    Other(Error),
}

impl<E: EndpointError> fmt::Display for CallError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(failure) => write!(f, "{failure}"),
            Self::Other(error) => write!(f, "{error}"),
        }
    }
}

/// Anything that can go wrong in a client call.
#[derive(Debug)]
pub enum Error {
    Http(mttx_egress::Error),
    Json(serde_json::Error),
    /// The server refused the session because it expired. Signing in again
    /// fixes it, so `mttx` does that and retries the command.
    SessionExpired {
        detail: String,
    },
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
    Other(String),
    /// Configuration diagnostics produced before a request was sent.
    Config(Diagnostics),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => write!(f, "request failed: {error}"),
            Self::Json(error) => write!(f, "could not parse response: {error}"),
            Self::SessionExpired { detail } => write!(f, "session-expired: {detail}"),
            Self::Credentials(message) | Self::Other(message) => f.write_str(message),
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
            Self::Config(diagnostics) => Some(diagnostics),
            _ => None,
        }
    }
}

impl<E: EndpointError> From<CallError<E>> for Error {
    fn from(error: CallError<E>) -> Self {
        match error {
            CallError::Api(failure) if failure.error.is_session_expired() => Self::SessionExpired {
                detail: failure.error.detail().to_owned(),
            },
            CallError::Api(failure) => Self::Other(failure.to_string()),
            CallError::Other(error) => error,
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

pub(crate) fn typed_failure<E: EndpointError + DeserializeOwned>(
    status: StatusCode,
    body: &[u8],
) -> CallError<E> {
    let error = serde_json::from_slice::<E>(body)
        .unwrap_or_else(|_| E::http_error(body_detail(status, body)));
    CallError::Api(Box::new(ApiFailure { status, error }))
}

fn body_detail(status: StatusCode, body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body).trim().to_owned();
    if text.is_empty() {
        status
            .canonical_reason()
            .unwrap_or("request failed")
            .to_owned()
    } else {
        text
    }
}
