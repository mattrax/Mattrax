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
use futures_util::{Sink, SinkExt as _, Stream, StreamExt as _};
use http::{HeaderMap, Method, StatusCode};
use url::Url;

/// Which client settings a request uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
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
    status: Option<StatusCode>,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
        }
    }

    /// The peer answered a WebSocket upgrade with `status` instead of switching protocols.
    pub fn refused(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: Some(status),
        }
    }

    /// The status a refused WebSocket upgrade was answered with.
    pub fn status(&self) -> Option<StatusCode> {
        self.status
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub type SendFuture<'a> = Pin<Box<dyn Future<Output = Result<Response, Error>> + Send + 'a>>;

/// An outbound WebSocket upgrade request.
#[derive(Clone, Debug)]
pub struct WebSocketRequest {
    pub url: Url,
    pub headers: HeaderMap,
}

impl WebSocketRequest {
    pub fn new(url: Url) -> Self {
        Self {
            url,
            headers: HeaderMap::new(),
        }
    }
}

/// An open WebSocket that carries text messages. The stream ends when the peer closes it.
pub struct WebSocket {
    pub sink: Pin<Box<dyn Sink<String, Error = Error> + Send>>,
    pub stream: Pin<Box<dyn Stream<Item = Result<String, Error>> + Send>>,
}

impl fmt::Debug for WebSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSocket").finish_non_exhaustive()
    }
}

pub type ConnectFuture<'a> = Pin<Box<dyn Future<Output = Result<WebSocket, Error>> + Send + 'a>>;

/// A response body, read as its bytes arrive.
pub type BodyStream = Pin<Box<dyn Stream<Item = Result<Bytes, Error>> + Send>>;

/// A response whose body is read as it arrives, such as a server-sent event stream.
pub struct StreamingResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: BodyStream,
}

impl fmt::Debug for StreamingResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamingResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .finish_non_exhaustive()
    }
}

pub type StreamingFuture<'a> =
    Pin<Box<dyn Future<Output = Result<StreamingResponse, Error>> + Send + 'a>>;

/// Sends one HTTP request and returns the whole response, or opens a WebSocket.
pub trait Egress: Send + Sync + 'static {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_>;

    /// Sends one HTTP request and returns its response with the body unread, so a
    /// long-lived stream arrives as the server sends it. Checks the request the same
    /// way [`Egress::send`] does. An egress that can't stream refuses every request.
    fn send_streaming(&self, policy: Policy, request: Request) -> StreamingFuture<'_> {
        let _ = policy;
        Box::pin(async move {
            Err(Error::new(format!(
                "{} can't be read as a stream",
                request.url
            )))
        })
    }

    /// Opens a WebSocket. An egress that knows no WebSocket host refuses every one.
    fn connect(&self, policy: Policy, request: WebSocketRequest) -> ConnectFuture<'_> {
        let _ = policy;
        Box::pin(async move {
            Err(Error::new(format!(
                "{} can't be reached over a WebSocket",
                request.url
            )))
        })
    }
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
    check_literal_host(url)
}

/// Refuses a WebSocket URL that isn't `wss`, or `ws` for a `Trusted` one, and a `Safe`
/// one whose host is an IP literal that isn't public.
pub fn check_websocket_url(policy: Policy, url: &Url) -> Result<(), Error> {
    match (policy, url.scheme()) {
        (_, "wss") | (Policy::Trusted, "ws") => {}
        (Policy::Safe, _) => return Err(Error::new(format!("{url} must use wss"))),
        (Policy::Trusted, _) => return Err(Error::new(format!("{url} must use ws or wss"))),
    }
    match policy {
        Policy::Safe => check_literal_host(url),
        Policy::Trusted => Ok(()),
    }
}

fn check_literal_host(url: &Url) -> Result<(), Error> {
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
    streaming_safe: reqwest::Client,
    streaming_trusted: reqwest::Client,
    user_agent: String,
    unrestricted: bool,
}

/// How long a streaming connection may sit idle before it is abandoned. The
/// server's keep-alive comments arrive every 15 seconds, so this is three of them.
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

const STREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

impl ReqwestEgress {
    pub fn new(user_agent: &str) -> Result<Self, Error> {
        Self::build(user_agent, false)
    }

    /// Sends Safe requests without the https and public-address checks, so a
    /// local identity provider can be reached. Only debug builds use it.
    pub fn unrestricted(user_agent: &str) -> Result<Self, Error> {
        Self::build(user_agent, true)
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "this is the production implementation of Egress"
    )]
    fn build(user_agent: &str, unrestricted: bool) -> Result<Self, Error> {
        let safe = reqwest::Client::builder()
            .user_agent(user_agent)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10));
        let safe = if unrestricted {
            safe
        } else {
            safe.dns_resolver(Arc::new(SafeResolver))
        };
        let safe = safe
            .build()
            .map_err(|error| Error::new(error.to_string()))?;
        let trusted = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| Error::new(error.to_string()))?;
        let streaming_safe = stream_builder(user_agent).redirect(reqwest::redirect::Policy::none());
        let streaming_safe = if unrestricted {
            streaming_safe
        } else {
            streaming_safe.dns_resolver(Arc::new(SafeResolver))
        };
        let streaming_safe = streaming_safe
            .build()
            .map_err(|error| Error::new(error.to_string()))?;
        let streaming_trusted = stream_builder(user_agent)
            .build()
            .map_err(|error| Error::new(error.to_string()))?;
        Ok(Self {
            safe,
            trusted,
            streaming_safe,
            streaming_trusted,
            user_agent: user_agent.to_owned(),
            unrestricted,
        })
    }

    fn client(&self, policy: Policy) -> &reqwest::Client {
        match policy {
            Policy::Safe => &self.safe,
            Policy::Trusted => &self.trusted,
        }
    }

    fn streaming_client(&self, policy: Policy) -> &reqwest::Client {
        match policy {
            Policy::Safe => &self.streaming_safe,
            Policy::Trusted => &self.streaming_trusted,
        }
    }
}

/// Settings for a streaming client. It has no total timeout, since a stream
/// lasts as long as it is open; it gives up on a connection that goes silent.
#[expect(
    clippy::disallowed_methods,
    reason = "this is the production implementation of Egress"
)]
fn stream_builder(user_agent: &str) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(user_agent)
        .connect_timeout(STREAM_CONNECT_TIMEOUT)
        .read_timeout(STREAM_IDLE_TIMEOUT)
}

#[expect(
    clippy::disallowed_methods,
    reason = "this is the production implementation of Egress"
)]
fn identity_client(identity: &ClientIdentity, user_agent: &str) -> Result<reqwest::Client, Error> {
    let identity = reqwest::Identity::from_pem(&identity.pem)
        .map_err(|error| Error::new(format!("could not build client identity: {error}")))?;
    reqwest::Client::builder()
        .user_agent(user_agent)
        .identity(identity)
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| Error::new(error.to_string()))
}

fn identity_stream_client(
    identity: &ClientIdentity,
    user_agent: &str,
) -> Result<reqwest::Client, Error> {
    let identity = reqwest::Identity::from_pem(&identity.pem)
        .map_err(|error| Error::new(format!("could not build client identity: {error}")))?;
    stream_builder(user_agent)
        .identity(identity)
        .build()
        .map_err(|error| Error::new(error.to_string()))
}

impl Egress for ReqwestEgress {
    fn connect(&self, policy: Policy, request: WebSocketRequest) -> ConnectFuture<'_> {
        Box::pin(connect_websocket(policy, request))
    }

    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_> {
        let client = match &request.client_identity {
            Some(identity) => identity_client(identity, &self.user_agent),
            None => Ok(self.client(policy).clone()),
        };
        let check = policy == Policy::Safe && !self.unrestricted;
        Box::pin(async move {
            if check {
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

    fn send_streaming(&self, policy: Policy, request: Request) -> StreamingFuture<'_> {
        let client = match &request.client_identity {
            Some(identity) => identity_stream_client(identity, &self.user_agent),
            None => Ok(self.streaming_client(policy).clone()),
        };
        let check = policy == Policy::Safe && !self.unrestricted;
        Box::pin(async move {
            if check {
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
                .bytes_stream()
                .map(|chunk| chunk.map_err(|error| Error::new(error.to_string())));
            Ok(StreamingResponse {
                status,
                headers,
                body: Box::pin(body),
            })
        })
    }
}

async fn connect_websocket(policy: Policy, request: WebSocketRequest) -> Result<WebSocket, Error> {
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

    check_websocket_url(policy, &request.url)?;
    let url = request.url;
    let host = url
        .host_str()
        .ok_or_else(|| Error::new(format!("{url} has no host")))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| Error::new(format!("{url} has no port")))?;
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|error| Error::new(format!("could not resolve {host}: {error}")))?
        .filter(|address| policy == Policy::Trusted || is_public_ip(address.ip()))
        .collect();
    if addresses.is_empty() {
        return Err(Error::new(format!(
            "{host} resolves only to addresses that are not public"
        )));
    }
    let stream = tokio::time::timeout(
        WEBSOCKET_TIMEOUT,
        tokio::net::TcpStream::connect(addresses.as_slice()),
    )
    .await
    .map_err(|_| Error::new(format!("connecting to {host} timed out")))?
    .map_err(|error| Error::new(format!("could not connect to {host}: {error}")))?;
    let mut upgrade = url
        .as_str()
        .into_client_request()
        .map_err(|error| Error::new(error.to_string()))?;
    upgrade.headers_mut().extend(request.headers);
    let connector = if url.scheme() == "wss" {
        use rustls_platform_verifier::ConfigVerifierExt as _;
        let config = rustls::ClientConfig::with_platform_verifier()
            .map_err(|error| Error::new(format!("could not build TLS settings: {error}")))?;
        tokio_tungstenite::Connector::Rustls(Arc::new(config))
    } else {
        tokio_tungstenite::Connector::Plain
    };
    let (socket, _) = tokio::time::timeout(
        WEBSOCKET_TIMEOUT,
        tokio_tungstenite::client_async_tls_with_config(upgrade, stream, None, Some(connector)),
    )
    .await
    .map_err(|_| Error::new(format!("the WebSocket upgrade to {host} timed out")))?
    .map_err(|error| match error {
        tokio_tungstenite::tungstenite::Error::Http(response) => Error::refused(
            response.status(),
            format!(
                "{host} refused the WebSocket upgrade with {}",
                response.status()
            ),
        ),
        error => Error::new(error.to_string()),
    })?;
    let (sink, stream) = socket.split();
    let sink = sink
        .sink_map_err(|error| Error::new(error.to_string()))
        .with(|text: String| async move { Ok::<_, Error>(Message::text(text)) });
    let stream = stream
        .take_while(|message| std::future::ready(!matches!(message, Ok(Message::Close(_)))))
        .filter_map(|message| {
            std::future::ready(match message {
                Ok(Message::Text(text)) => Some(Ok(text.as_str().to_owned())),
                Ok(_) => None,
                Err(error) => Some(Err(Error::new(error.to_string()))),
            })
        });
    Ok(WebSocket {
        sink: Box::pin(sink),
        stream: Box::pin(stream),
    })
}

const WEBSOCKET_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    #[allow(deprecated)]
    fn egress() -> ReqwestEgress {
        let _ = rustls::crypto::ring::default_provider().install_default();
        ReqwestEgress::new("mttx-test").unwrap()
    }

    fn refused<T>(result: Result<T, Error>) -> String {
        match result {
            Ok(_) => panic!("the request was not refused"),
            Err(error) => error.to_string(),
        }
    }

    #[tear_pbt::test]
    fn a_safe_stream_to_a_private_address_is_refused_before_it_connects(a: u8, b: u8, c: u8) {
        let url = Url::parse(&format!("https://10.{a}.{b}.{c}/events")).unwrap();
        let egress = egress();
        let message = refused(
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(
                    egress.send_streaming(Policy::Safe, Request::new(Method::GET, url.clone())),
                ),
        );
        assert!(message.contains("private address"), "{message}");
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(10, a, b, c))));
    }

    #[tear_pbt::test]
    fn a_safe_stream_must_use_https(a: u8, b: u8, c: u8, d: u8) {
        let url = Url::parse(&format!("http://{a}.{b}.{c}.{d}/events")).unwrap();
        let egress = egress();
        let message = refused(
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(egress.send_streaming(Policy::Safe, Request::new(Method::GET, url))),
        );
        assert!(
            message.contains("must use https") || message.contains("private address"),
            "{message}"
        );
    }
}
