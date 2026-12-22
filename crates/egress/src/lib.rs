//! Outbound HTTP through one seam.
//!
//! Server code never builds an HTTP client itself. It sends through an
//! `Egress`, and the test world replaces it with in-process fakes that refuse
//! every host they don't know.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use url::Url;

/// Which client settings a request uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// Requests whose URL came from tenant configuration or a device, or that
    /// a user can point elsewhere. No redirects, a short timeout, and only
    /// public addresses.
    Safe,
    /// Fixed endpoints the operator chose: the server's own provider,
    /// Mattrax Cloud Services and Apple's push service.
    Trusted,
}

/// A PEM certificate and private key that the client presents in the TLS
/// handshake, such as a tenant's APNs push certificate.
#[derive(Clone)]
pub struct ClientIdentity {
    pem: Bytes,
}

impl ClientIdentity {
    pub fn from_pem(pem: impl Into<Bytes>) -> Self {
        Self { pem: pem.into() }
    }
}

impl fmt::Debug for ClientIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClientIdentity(<redacted>)")
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub client_identity: Option<ClientIdentity>,
}

impl Request {
    pub fn new(method: Method, url: Url) -> Self {
        Self {
            method,
            url,
            headers: HeaderMap::new(),
            body: Bytes::new(),
            client_identity: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub type SendFuture<'a> = Pin<Box<dyn Future<Output = Result<Response, Error>> + Send + 'a>>;

/// Sends one HTTP request and returns the whole response.
pub trait Egress: Send + Sync + 'static {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_>;
}

/// Production egress over `reqwest`.
#[derive(Clone)]
pub struct ReqwestEgress {
    safe: reqwest::Client,
    trusted: reqwest::Client,
}

impl ReqwestEgress {
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the production implementation of Egress"
    )]
    pub fn new() -> Result<Self, Error> {
        let safe = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|error| Error::new(error.to_string()))?;
        let trusted = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| Error::new(error.to_string()))?;
        Ok(Self { safe, trusted })
    }

    fn client(&self, policy: Policy) -> &reqwest::Client {
        match policy {
            Policy::Safe => &self.safe,
            Policy::Trusted => &self.trusted,
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "this is the production implementation of Egress"
)]
fn identity_client(identity: &ClientIdentity) -> Result<reqwest::Client, Error> {
    let identity = reqwest::Identity::from_pem(&identity.pem)
        .map_err(|error| Error::new(format!("could not build client identity: {error}")))?;
    reqwest::Client::builder()
        .identity(identity)
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| Error::new(error.to_string()))
}

impl Egress for ReqwestEgress {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_> {
        let client = match &request.client_identity {
            Some(identity) => identity_client(identity),
            None => Ok(self.client(policy).clone()),
        };
        Box::pin(async move {
            let client = client?;
            let response = client
                .request(request.method, request.url)
                .headers(request.headers)
                .body(request.body)
                .send()
                .await
                .map_err(|error| Error::new(error.to_string()))?;
            let status = response.status();
            let headers = response.headers().clone();
            let body = response
                .bytes()
                .await
                .map_err(|error| Error::new(error.to_string()))?;
            Ok(Response {
                status,
                headers,
                body,
            })
        })
    }
}
