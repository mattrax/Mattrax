//! Outbound HTTP through one seam.
//!
//! Server code never builds an HTTP client itself. It sends through an
//! `Egress`, and the test world replaces it with in-process fakes that refuse
//! every host they don't know.

use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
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

/// Whether `ip` is a public address that a `Safe` request may reach.
///
/// Private, loopback, link-local, unspecified, multicast, documentation,
/// shared (CGNAT) and unique-local addresses are refused. IPv4-mapped IPv6
/// addresses are checked as the IPv4 address they carry.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(mapped) => is_public_v4(mapped),
            None => is_public_v6(ip),
        },
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || a >= 240)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
        || (first == 0x2001 && ip.segments()[1] == 0x0db8))
}

/// A DNS resolver for `Safe` requests: it only hands out public addresses,
/// so a hostname can't be pointed at a private address after the URL is checked.
#[derive(Clone, Copy, Debug, Default)]
pub struct SafeResolver;

impl reqwest::dns::Resolve for SafeResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let looked_up = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let addresses: Vec<SocketAddr> = looked_up
                .filter(|address| is_public_ip(address.ip()))
                .collect();
            if addresses.is_empty() {
                return Err(Box::new(Error::new(format!(
                    "{host} resolves only to addresses that are not public"
                )))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let addresses: reqwest::dns::Addrs = Box::new(addresses.into_iter());
            Ok(addresses)
        })
    }
}

/// Refuses a `Safe` URL whose host is an IP literal that isn't public, and
/// any non-HTTPS URL. DNS names are checked by [`SafeResolver`].
pub fn check_safe_url(url: &Url) -> Result<(), Error> {
    if url.scheme() != "https" {
        return Err(Error::new(format!("{url} must use https")));
    }
    let literal = match url.host() {
        Some(url::Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
        _ => None,
    };
    if let Some(ip) = literal
        && !is_public_ip(ip)
    {
        return Err(Error::new(format!("{url} points at a private address")));
    }
    Ok(())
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
            .dns_resolver(Arc::new(SafeResolver))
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
            if policy == Policy::Safe {
                check_safe_url(&request.url)?;
            }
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
