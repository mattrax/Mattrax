//! Minimal HTTP/1.1 client over rustls with a custom Keystore-backed client
//! certificate signer, pinned roots and SPKI-pin bootstrap verification.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::sign::{CertifiedKey, Signer, SigningKey};
use rustls::{
    DigitallySignedStruct, Error as RustlsError, RootCertStore, SignatureAlgorithm, SignatureScheme,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::crypto::{cert_der_spki_pin, rustls_certs_from_pem, verify_self_signed};
use crate::error::EngineError;
use crate::platform::{Platform, SigningAlgorithm};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_HEADER_BYTES: usize = 64 * 1024;

/// How to trust the management server certificate.
pub enum RootTrust {
    /// Trust exactly this DER-encoded Mattrax root CA.
    Pinned(Vec<u8>),
    /// Public WebPKI roots, used only for the discovery document.
    Public,
    /// Before enrollment: validate the chain to a self-signed root present in
    /// the chain whose SPKI matches `pin`, and record that root.
    BootstrapPin {
        pin: String,
        captured: Arc<Mutex<Option<Vec<u8>>>>,
    },
}

impl Clone for RootTrust {
    fn clone(&self) -> Self {
        match self {
            Self::Pinned(der) => Self::Pinned(der.clone()),
            Self::Public => Self::Public,
            Self::BootstrapPin { pin, captured } => Self::BootstrapPin {
                pin: pin.clone(),
                captured: Arc::clone(captured),
            },
        }
    }
}

/// A request to the management listener.
#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".to_owned(),
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn post_json(url: impl Into<String>, body: &[u8]) -> Self {
        Self {
            method: "POST".to_owned(),
            url: url.into(),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: Some(body.to_vec()),
        }
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// A collected HTTP response.
#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    #[allow(dead_code)]
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// The ring crypto provider used by the custom TLS client and tests.
pub(crate) fn crypto_provider() -> CryptoProvider {
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
}

impl HttpResponse {
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, EngineError> {
        serde_json::from_slice(&self.body).map_err(|error| {
            EngineError::new(
                "invalid_response",
                format!("could not decode response JSON: {error}"),
            )
        })
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn error_code(&self) -> String {
        format!("http_{}", self.status)
    }
}

/// Send one HTTP request with mTLS and read the complete response.
pub async fn send(
    platform: Arc<dyn Platform>,
    root: RootTrust,
    identity: Option<(String, String)>,
    request: HttpRequest,
) -> Result<HttpResponse, EngineError> {
    let exchange = tokio::time::timeout(
        REQUEST_TIMEOUT,
        exchange(platform, root, identity, &request, false),
    )
    .await
    .map_err(|_| EngineError::new("network_timeout", "request timed out"))??;
    let mut body_reader = BodyReader {
        stream: exchange.stream,
        buffer: exchange.leftover,
        mode: exchange.mode,
        remaining: exchange.remaining,
        done: false,
    };
    let mut body = Vec::new();
    while let Some(chunk) = body_reader.next_chunk().await? {
        body.extend_from_slice(&chunk);
    }
    Ok(HttpResponse {
        status: exchange.status,
        headers: exchange.headers,
        body,
    })
}

/// Open a long-lived SSE response. The caller reads frames with
/// [`SseConnection::next_event_data`].
pub async fn open_sse(
    platform: Arc<dyn Platform>,
    root: RootTrust,
    identity: Option<(String, String)>,
    url: String,
) -> Result<SseConnection, EngineError> {
    let request = HttpRequest::get(url)
        .header("Accept", "text/event-stream")
        .header("Cache-Control", "no-cache");
    let exchange = tokio::time::timeout(
        REQUEST_TIMEOUT,
        exchange(platform, root, identity, &request, true),
    )
    .await
    .map_err(|_| EngineError::new("network_timeout", "event stream connect timed out"))??;
    if exchange.status != 200 {
        return Err(EngineError::new(
            if exchange.status == 401 {
                "sse_unauthorized"
            } else {
                "sse_failed"
            },
            format!("event stream returned HTTP {}", exchange.status),
        ));
    }
    Ok(SseConnection {
        reader: BodyReader {
            stream: exchange.stream,
            buffer: exchange.leftover,
            mode: exchange.mode,
            remaining: exchange.remaining,
            done: false,
        },
        line_buffer: Vec::new(),
        data_lines: Vec::new(),
    })
}

struct Exchange {
    stream: TlsStream<TcpStream>,
    leftover: Vec<u8>,
    mode: BodyMode,
    remaining: Option<u64>,
    status: u16,
    headers: BTreeMap<String, String>,
}

async fn exchange(
    platform: Arc<dyn Platform>,
    root: RootTrust,
    identity: Option<(String, String)>,
    request: &HttpRequest,
    sse: bool,
) -> Result<Exchange, EngineError> {
    let url = url::Url::parse(&request.url)
        .map_err(|error| EngineError::new("invalid_url", error.to_string()))?;
    if url.scheme() != "https" {
        return Err(EngineError::new(
            "invalid_url",
            "management requests must use https",
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| EngineError::new("invalid_url", "URL has no host"))?
        .to_owned();
    let port = url.port().unwrap_or(443);
    let address = format!("{host}:{port}");
    let tcp = TcpStream::connect(&address).await.map_err(|error| {
        EngineError::new(
            "network_connect",
            format!("could not connect to {host}: {error}"),
        )
    })?;
    let _ = tcp.set_nodelay(true);

    let provider: Arc<CryptoProvider> = Arc::new(crypto_provider());
    let verifier = root_verifier(&root, Arc::clone(&provider))?;
    let builder = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|error| EngineError::new("tls_config", error.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let config = match identity {
        Some((alias, chain_pem)) => {
            let certs = rustls_certs_from_pem(&chain_pem)?;
            let signing_key: Arc<dyn SigningKey> = Arc::new(PlatformSigningKey {
                platform: Arc::clone(&platform),
                alias,
            });
            let certified = CertifiedKey::new(certs, signing_key);
            let resolver = SingleCertResolver {
                certified: Arc::new(certified),
            };
            builder.with_client_cert_resolver(Arc::new(resolver))
        }
        None => builder.with_no_client_auth(),
    };
    let connector = TlsConnector::from(Arc::new(config));
    let server_name = ServerName::try_from(host.clone())
        .map_err(|error| EngineError::new("invalid_host", error.to_string()))?;
    let mut stream = connector
        .connect(server_name, tcp)
        .await
        .map_err(|error| EngineError::new("tls_handshake", error.to_string()))?;

    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => {
            if url.path().is_empty() {
                "/".to_owned()
            } else {
                url.path().to_owned()
            }
        }
    };
    let host_header = if port == 443 {
        host.clone()
    } else {
        format!("{host}:{port}")
    };
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\n",
        request.method, path, host_header
    );
    let mut has_connection = false;
    let mut has_accept = false;
    for (name, value) in &request.headers {
        if name.eq_ignore_ascii_case("connection") {
            has_connection = true;
        }
        if name.eq_ignore_ascii_case("accept") {
            has_accept = true;
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if !has_connection {
        head.push_str(if sse {
            "Connection: keep-alive\r\n"
        } else {
            "Connection: close\r\n"
        });
    }
    if sse && !has_accept {
        head.push_str("Accept: text/event-stream\r\n");
    }
    if let Some(body) = &request.body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    } else if request.method != "GET" {
        head.push_str("Content-Length: 0\r\n");
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|error| EngineError::new("network_write", error.to_string()))?;
    if let Some(body) = &request.body {
        stream
            .write_all(body)
            .await
            .map_err(|error| EngineError::new("network_write", error.to_string()))?;
    }
    stream
        .flush()
        .await
        .map_err(|error| EngineError::new("network_write", error.to_string()))?;

    let (status, headers, leftover) = read_head(&mut stream).await?;
    let mode = if headers
        .get("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
    {
        BodyMode::Chunked
    } else if let Some(length) = headers
        .get("content-length")
        .and_then(|value| value.parse::<u64>().ok())
    {
        BodyMode::Length(length)
    } else {
        BodyMode::Close
    };
    let remaining = match &mode {
        BodyMode::Length(length) => Some(*length),
        _ => None,
    };
    Ok(Exchange {
        stream,
        leftover,
        mode,
        remaining,
        status,
        headers,
    })
}

#[cfg(test)]
fn test_public_roots() -> Vec<Vec<u8>> {
    TEST_PUBLIC_ROOTS
        .lock()
        .map(|roots| roots.clone())
        .unwrap_or_default()
}

#[cfg(test)]
static TEST_PUBLIC_ROOTS: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn add_test_public_root(der: Vec<u8>) {
    if let Ok(mut roots) = TEST_PUBLIC_ROOTS.lock() {
        roots.push(der);
    }
}

fn root_verifier(
    root: &RootTrust,
    provider: Arc<CryptoProvider>,
) -> Result<Arc<dyn ServerCertVerifier>, EngineError> {
    match root {
        RootTrust::Pinned(der) => {
            let mut roots = RootCertStore::empty();
            roots
                .add(CertificateDer::from(der.clone()))
                .map_err(|error| EngineError::new("invalid_root_ca", error.to_string()))?;
            let verifier =
                WebPkiServerVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
                    .build()
                    .map_err(|error| EngineError::new("tls_config", error.to_string()))?;
            Ok(verifier)
        }
        RootTrust::Public => {
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            #[cfg(test)]
            {
                for der in test_public_roots() {
                    let _ = roots.add(CertificateDer::from(der));
                }
            }
            let verifier =
                WebPkiServerVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
                    .build()
                    .map_err(|error| EngineError::new("tls_config", error.to_string()))?;
            Ok(verifier)
        }
        RootTrust::BootstrapPin { pin, captured } => Ok(Arc::new(BootstrapVerifier {
            pin: pin.clone(),
            captured: Arc::clone(captured),
            provider,
        })),
    }
}

struct PlatformSigningKey {
    platform: Arc<dyn Platform>,
    alias: String,
}

impl fmt::Debug for PlatformSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformSigningKey")
            .field("alias", &self.alias)
            .finish()
    }
}

impl SigningKey for PlatformSigningKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        offered
            .iter()
            .copied()
            .find(|scheme| *scheme == SignatureScheme::ECDSA_NISTP256_SHA256)
            .map(|scheme| {
                Box::new(PlatformSigner {
                    platform: Arc::clone(&self.platform),
                    alias: self.alias.clone(),
                    scheme,
                }) as Box<dyn Signer>
            })
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::ECDSA
    }
}

struct PlatformSigner {
    platform: Arc<dyn Platform>,
    alias: String,
    scheme: SignatureScheme,
}

impl fmt::Debug for PlatformSigner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformSigner")
            .field("alias", &self.alias)
            .finish()
    }
}

impl Signer for PlatformSigner {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, RustlsError> {
        futures_executor::block_on(self.platform.keystore_sign(
            &self.alias,
            message,
            SigningAlgorithm::Sha256WithEcdsa,
        ))
        .map_err(|error| RustlsError::General(format!("keystore signing failed: {}", error.code)))
    }

    fn scheme(&self) -> SignatureScheme {
        self.scheme
    }
}

#[derive(Debug)]
struct SingleCertResolver {
    certified: Arc<CertifiedKey>,
}

impl rustls::client::ResolvesClientCert for SingleCertResolver {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.certified))
    }

    fn has_certs(&self) -> bool {
        true
    }
}

struct BootstrapVerifier {
    pin: String,
    captured: Arc<Mutex<Option<Vec<u8>>>>,
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for BootstrapVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BootstrapVerifier")
            .field("pin", &self.pin)
            .finish()
    }
}

impl ServerCertVerifier for BootstrapVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let root = intermediates
            .last()
            .ok_or_else(|| {
                RustlsError::General(
                    "bootstrap chain did not include a self-signed root certificate".to_owned(),
                )
            })?
            .to_vec();
        verify_self_signed(&root).map_err(|error| RustlsError::General(error.message))?;
        let actual_pin =
            cert_der_spki_pin(&root).map_err(|error| RustlsError::General(error.message))?;
        if actual_pin != self.pin {
            return Err(RustlsError::General(
                "root certificate public key does not match the enrollment pin".to_owned(),
            ));
        }
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(root.clone()))
            .map_err(|error| RustlsError::General(error.to_string()))?;
        let inner = WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::clone(&self.provider),
        )
        .build()
        .map_err(|error| RustlsError::General(error.to_string()))?;
        let intermediates_without_root = &intermediates[..intermediates.len() - 1];
        inner.verify_server_cert(
            end_entity,
            intermediates_without_root,
            server_name,
            ocsp_response,
            now,
        )?;
        if let Ok(mut captured) = self.captured.lock() {
            *captured = Some(root);
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

async fn read_head(
    stream: &mut TlsStream<TcpStream>,
) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), EngineError> {
    let mut buffer = Vec::new();
    let header_end = loop {
        if let Some(index) = find_bytes(&buffer, b"\r\n\r\n") {
            break index;
        }
        if buffer.len() > MAX_HEADER_BYTES {
            return Err(EngineError::new(
                "invalid_response",
                "response headers are too large",
            ));
        }
        let mut chunk = [0u8; 4096];
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| EngineError::new("network_read", error.to_string()))?;
        if read == 0 {
            return Err(EngineError::new(
                "network_eof",
                "connection closed before response headers",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let leftover = buffer[header_end + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| EngineError::new("invalid_response", "missing status line"))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| EngineError::new("invalid_response", "invalid status line"))?;
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    Ok((status, headers, leftover))
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[derive(Clone, Copy)]
enum BodyMode {
    Chunked,
    Length(u64),
    Close,
}

struct BodyReader {
    stream: TlsStream<TcpStream>,
    buffer: Vec<u8>,
    mode: BodyMode,
    remaining: Option<u64>,
    done: bool,
}

impl BodyReader {
    async fn fill(&mut self) -> Result<bool, EngineError> {
        let mut chunk = [0u8; 8192];
        let read = self
            .stream
            .read(&mut chunk)
            .await
            .map_err(|error| EngineError::new("network_read", error.to_string()))?;
        if read == 0 {
            return Ok(false);
        }
        self.buffer.extend_from_slice(&chunk[..read]);
        Ok(true)
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, EngineError> {
        if self.done {
            return Ok(None);
        }
        match self.mode {
            BodyMode::Length(0) => {
                self.done = true;
                Ok(None)
            }
            BodyMode::Length(_) => {
                let remaining = self.remaining.unwrap_or(0);
                if remaining == 0 {
                    self.done = true;
                    return Ok(None);
                }
                if self.buffer.is_empty() && !self.fill().await? {
                    self.done = true;
                    return Ok(None);
                }
                let take = (self.buffer.len() as u64).min(remaining) as usize;
                let out = self.buffer.drain(..take).collect::<Vec<_>>();
                let left = remaining - take as u64;
                self.remaining = Some(left);
                if left == 0 {
                    self.done = true;
                }
                Ok(Some(out))
            }
            BodyMode::Close => {
                if self.buffer.is_empty() && !self.fill().await? {
                    self.done = true;
                    return Ok(None);
                }
                if self.buffer.is_empty() {
                    self.done = true;
                    return Ok(None);
                }
                Ok(Some(std::mem::take(&mut self.buffer)))
            }
            BodyMode::Chunked => self.next_chunked().await,
        }
    }

    async fn read_line(&mut self) -> Result<Option<Vec<u8>>, EngineError> {
        loop {
            if let Some(index) = find_bytes(&self.buffer, b"\r\n") {
                let line = self.buffer[..index].to_vec();
                self.buffer.drain(..index + 2);
                return Ok(Some(line));
            }
            if !self.fill().await? {
                return Ok(None);
            }
        }
    }

    async fn next_chunked(&mut self) -> Result<Option<Vec<u8>>, EngineError> {
        let Some(line) = self.read_line().await? else {
            self.done = true;
            return Ok(None);
        };
        let line = String::from_utf8_lossy(&line);
        let size_text = line.split(';').next().unwrap_or("").trim();
        let size = u64::from_str_radix(size_text, 16)
            .map_err(|_| EngineError::new("invalid_response", "invalid chunked encoding size"))?;
        if size == 0 {
            // Consume optional trailers until the blank line.
            while let Some(trailer) = self.read_line().await? {
                if trailer.is_empty() {
                    break;
                }
            }
            self.done = true;
            return Ok(None);
        }
        while (self.buffer.len() as u64) < size + 2 {
            if !self.fill().await? {
                return Err(EngineError::new(
                    "network_eof",
                    "connection closed inside a chunk",
                ));
            }
        }
        let chunk = self.buffer.drain(..size as usize).collect::<Vec<_>>();
        if self.buffer.len() >= 2 {
            self.buffer.drain(..2);
        }
        Ok(Some(chunk))
    }
}

/// A live Server-Sent Events connection.
pub struct SseConnection {
    reader: BodyReader,
    line_buffer: Vec<u8>,
    data_lines: Vec<String>,
}

impl SseConnection {
    /// Read the next event's data payload. Comments and heartbeats are skipped.
    /// Returns `None` when the server closes the stream.
    pub async fn next_event_data(&mut self) -> Result<Option<String>, EngineError> {
        loop {
            if let Some(index) = self.line_buffer.iter().position(|byte| *byte == b'\n') {
                let mut line = self.line_buffer.drain(..=index).collect::<Vec<_>>();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                let line = String::from_utf8_lossy(&line).to_string();
                if line.is_empty() {
                    if self.data_lines.is_empty() {
                        continue;
                    }
                    let data = self.data_lines.join("\n");
                    self.data_lines.clear();
                    return Ok(Some(data));
                }
                if line.starts_with(':') {
                    continue;
                }
                if let Some(data) = line.strip_prefix("data:") {
                    let data = data.strip_prefix(' ').unwrap_or(data);
                    self.data_lines.push(data.to_owned());
                }
                continue;
            }
            match self.reader.next_chunk().await? {
                Some(chunk) => self.line_buffer.extend_from_slice(&chunk),
                None => {
                    if self.line_buffer.is_empty() && self.data_lines.is_empty() {
                        return Ok(None);
                    }
                    // Flush a final unterminated line as an event boundary.
                    self.line_buffer.push(b'\n');
                }
            }
        }
    }
}
