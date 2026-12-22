//! Email delivery: SMTP and log mailers, the Mattrax Cloud templates and the
//! routing in [`route`] that hides which transport sends a message.

pub(crate) mod route;
pub(crate) mod templates;

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use mttx_domain::Email;
use rustls::RootCertStore;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use url::Url;

const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Anything that can go wrong sending a sign-in code.
#[derive(Debug)]
pub struct MailError(String);

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MailError {}

/// Delivers sign-in codes and simple template notifications.
#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send_code(&self, to: &Email, code: &str) -> Result<(), MailError>;

    /// Send a pre-rendered message. Used for local SMTP delivery of templates
    /// such as APNs expiry reminders when Services is not the transport.
    async fn send_raw(&self, to: &Email, subject: &str, body: &str) -> Result<(), MailError> {
        let _ = (to, subject, body);
        Err(MailError(
            "this mailer does not support template emails".to_owned(),
        ))
    }
}

/// Writes sign-in codes to the server log.
#[derive(Debug, Default)]
pub struct LogMailer;

#[async_trait]
impl Mailer for LogMailer {
    async fn send_code(&self, to: &Email, code: &str) -> Result<(), MailError> {
        println!("[mail] sign-in code for {to}: {code}");
        Ok(())
    }

    async fn send_raw(&self, to: &Email, subject: &str, body: &str) -> Result<(), MailError> {
        println!(
            "[mail] {to}: {subject}
{body}"
        );
        Ok(())
    }
}

/// Sends sign-in codes over SMTP.
#[derive(Clone)]
pub struct SmtpMailer {
    config: Arc<SmtpConfig>,
    from: Mailbox,
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send_code(&self, to: &Email, code: &str) -> Result<(), MailError> {
        let message = format_message(&self.from, to.as_str(), code);
        send_smtp(&self.config, &self.from.address, to.as_str(), &message)
            .await
            .map_err(|error| MailError(format!("could not send email: {error}")))
    }

    async fn send_raw(&self, to: &Email, subject: &str, body: &str) -> Result<(), MailError> {
        let message = format_raw_message(&self.from, to.as_str(), subject, body);
        send_smtp(&self.config, &self.from.address, to.as_str(), &message)
            .await
            .map_err(|error| MailError(format!("could not send email: {error}")))
    }
}

/// Build the mailer from `MATTRAX_SMTP_URL` and `MATTRAX_EMAIL_FROM`.
///
/// `MATTRAX_SMTP_URL=log:` logs codes. Returns `None` when email login is disabled.
pub fn from_env() -> Result<Option<Arc<dyn Mailer>>, MailError> {
    let url = std::env::var("MATTRAX_SMTP_URL").ok();
    let Some(url) = url
        .map(|value| value.trim().to_owned())
        .filter(|v| !v.is_empty())
    else {
        return Ok(None);
    };
    if url == "log:" || url == "log" {
        return Ok(Some(Arc::new(LogMailer)));
    }

    let from = std::env::var("MATTRAX_EMAIL_FROM")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            MailError("MATTRAX_EMAIL_FROM must be set when MATTRAX_SMTP_URL is set".to_owned())
        })?;
    let from = Mailbox::parse(&from)
        .map_err(|error| MailError(format!("invalid MATTRAX_EMAIL_FROM: {error}")))?;

    let config = SmtpConfig::parse(&url)
        .map_err(|error| MailError(format!("invalid MATTRAX_SMTP_URL: {error}")))?;

    Ok(Some(Arc::new(SmtpMailer {
        config: Arc::new(config),
        from,
    })))
}

#[derive(Clone, Debug)]
struct Mailbox {
    address: String,
    name: Option<String>,
}

impl Mailbox {
    fn parse(input: &str) -> Result<Self, String> {
        let input = input.trim();
        if input.is_empty() {
            return Err("empty mailbox".to_owned());
        }
        let (name, address) = if let Some(open) = input.find('<') {
            let close = input
                .rfind('>')
                .filter(|close| *close > open)
                .ok_or_else(|| "missing closing '>'".to_owned())?;
            let name = input[..open].trim().trim_matches('"').trim();
            let address = input[open + 1..close].trim();
            (
                (!name.is_empty()).then(|| name.to_owned()),
                address.to_owned(),
            )
        } else {
            (None, input.to_owned())
        };
        if name
            .as_deref()
            .is_some_and(|name| name.contains(['\r', '\n']))
            || address.contains(['\r', '\n'])
        {
            return Err("mailbox contains a line break".to_owned());
        }
        let email = Email::parse(&address).map_err(|error| error.to_string())?;
        Ok(Self {
            address: email.as_str().to_owned(),
            name,
        })
    }

    fn header(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} <{}>", self.address),
            None => self.address.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SmtpTls {
    None,
    Opportunistic,
    Required,
    Wrapper,
}

#[derive(Clone, Debug)]
struct SmtpConfig {
    host: String,
    port: u16,
    tls: SmtpTls,
    hello_name: Option<String>,
    credentials: Option<(String, String)>,
}

impl SmtpConfig {
    fn parse(input: &str) -> Result<Self, String> {
        let url = Url::parse(input).map_err(|error| error.to_string())?;
        if url.fragment().is_some() {
            return Err(
                "a fragment (`#`) isn't supported, a `#` in a password has to be encoded as %23"
                    .to_owned(),
            );
        }
        let mut tls_param = None;
        for (key, value) in url.query_pairs() {
            if key != "tls" {
                return Err("unknown parameter, only `tls` is supported".to_owned());
            }
            if tls_param.is_some() {
                return Err("tls parameter set more than once".to_owned());
            }
            tls_param = Some(value.into_owned());
        }
        let host = url
            .host_str()
            .ok_or_else(|| "smtp host undefined".to_owned())?
            .to_owned();
        let tls = match (url.scheme(), tls_param.as_deref()) {
            ("smtp", None) => SmtpTls::None,
            ("smtp", Some("required")) => SmtpTls::Required,
            ("smtp", Some("opportunistic")) => SmtpTls::Opportunistic,
            ("smtps", _) => SmtpTls::Wrapper,
            (scheme, tls) => {
                return Err(format!(
                    "unknown scheme '{scheme}' or tls parameter '{tls:?}'"
                ));
            }
        };
        let port = url.port().unwrap_or(match (url.scheme(), tls) {
            ("smtps", _) => 465,
            (_, SmtpTls::None) => 25,
            _ => 587,
        });
        let hello_name = (url.path().len() > 1)
            .then(|| url.path().trim_matches('/').to_owned())
            .filter(|name| !name.is_empty());
        if hello_name
            .as_deref()
            .is_some_and(|name| name.contains(['\r', '\n']))
        {
            return Err("hello name contains a line break".to_owned());
        }
        let credentials = match url.password() {
            Some(password) => Some((percent_decode(url.username())?, percent_decode(password)?)),
            None => None,
        };
        Ok(Self {
            host,
            port,
            tls,
            hello_name,
            credentials,
        })
    }
}

fn percent_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = bytes
                .get(index + 1)
                .and_then(|byte| (*byte as char).to_digit(16))
                .ok_or_else(|| "invalid percent escape".to_owned())?;
            let low = bytes
                .get(index + 2)
                .and_then(|byte| (*byte as char).to_digit(16))
                .ok_or_else(|| "invalid percent escape".to_owned())?;
            output.push(((high << 4) | low) as u8);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).map_err(|error| error.to_string())
}

fn format_message(from: &Mailbox, to: &str, code: &str) -> String {
    let date = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc2822)
        .unwrap_or_else(|_| "Thu, 01 Jan 1970 00:00:00 +0000".to_owned());
    let body = format!(
        "Your Mattrax sign-in code is {code}.\r\n\r\nIt expires in 10 minutes. If you did not try to sign in you can ignore this email.\r\n"
    );
    format!(
        "Date: {date}\r\nFrom: {}\r\nTo: <{to}>\r\nSubject: Your Mattrax sign-in code\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{body}",
        from.header()
    )
}

fn format_raw_message(from: &Mailbox, to: &str, subject: &str, body: &str) -> String {
    let date = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc2822)
        .unwrap_or_else(|_| "Thu, 01 Jan 1970 00:00:00 +0000".to_owned());
    let body = body.replace("\r\n", "\n").replace('\n', "\r\n");
    format!(
        "Date: {date}\r\nFrom: {}\r\nTo: <{to}>\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{body}",
        from.header()
    )
}

async fn send_smtp(config: &SmtpConfig, from: &str, to: &str, message: &str) -> Result<(), String> {
    let tcp = timeout(
        IO_TIMEOUT,
        TcpStream::connect((config.host.as_str(), config.port)),
    )
    .await
    .map_err(|_| "SMTP connection timed out".to_owned())?
    .map_err(|error| format!("could not connect: {error}"))?;

    let mut connection = if config.tls == SmtpTls::Wrapper {
        SmtpConnection::upgrade_tls_from_tcp(tcp, &config.host).await?
    } else {
        SmtpConnection::new(Stream::Plain(tcp))
    };

    let greeting = connection.read_response().await?;
    if greeting.code != 220 {
        return Err(format!("unexpected SMTP greeting: {}", greeting.summary()));
    }

    let hello = config.hello_name.as_deref().unwrap_or("localhost");
    let mut ehlo = connection.command(&format!("EHLO {hello}"), &[250]).await;
    if ehlo.is_err() {
        ehlo = connection.command(&format!("HELO {hello}"), &[250]).await;
    }
    let mut capabilities = ehlo?;

    if config.tls != SmtpTls::Wrapper {
        let has_starttls = capabilities.has_capability("STARTTLS");
        if config.tls == SmtpTls::Required && !has_starttls {
            return Err("SMTP server does not support STARTTLS".to_owned());
        }
        if config.tls != SmtpTls::None && has_starttls {
            connection.command("STARTTLS", &[220]).await?;
            connection = connection.upgrade_tls(&config.host).await?;
            capabilities = connection.command(&format!("EHLO {hello}"), &[250]).await?;
        }
    }

    if let Some((user, password)) = &config.credentials {
        let mechanisms = capabilities.auth_mechanisms();
        if mechanisms.iter().any(|mechanism| mechanism == "PLAIN") {
            let token =
                base64::engine::general_purpose::STANDARD.encode(format!("\0{user}\0{password}"));
            connection
                .command(&format!("AUTH PLAIN {token}"), &[235])
                .await?;
        } else if mechanisms.iter().any(|mechanism| mechanism == "LOGIN") {
            connection.command("AUTH LOGIN", &[334]).await?;
            connection
                .command(
                    &base64::engine::general_purpose::STANDARD.encode(user),
                    &[334],
                )
                .await?;
            connection
                .command(
                    &base64::engine::general_purpose::STANDARD.encode(password),
                    &[235],
                )
                .await?;
        } else {
            return Err("SMTP server does not advertise AUTH PLAIN or AUTH LOGIN".to_owned());
        }
    }

    connection
        .command(&format!("MAIL FROM:<{from}>"), &[250])
        .await?;
    connection
        .command(&format!("RCPT TO:<{to}>"), &[250, 251])
        .await?;
    connection.command("DATA", &[354]).await?;
    connection.write_data(message).await?;
    let response = connection.read_response().await?;
    if response.code != 250 {
        return Err(format!("SMTP DATA failed: {}", response.summary()));
    }
    let _ = connection.command("QUIT", &[221]).await;
    Ok(())
}

struct SmtpResponse {
    code: u16,
    lines: Vec<String>,
}

impl SmtpResponse {
    fn summary(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.get(4..).unwrap_or(line).trim())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn has_capability(&self, capability: &str) -> bool {
        self.lines.iter().skip(1).any(|line| {
            line.get(4..)
                .unwrap_or("")
                .split_whitespace()
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(capability))
        })
    }

    fn auth_mechanisms(&self) -> Vec<String> {
        let mut mechanisms = Vec::new();
        for line in self.lines.iter().skip(1) {
            let content = line.get(4..).unwrap_or("").trim();
            let mut tokens = content.split_whitespace();
            let Some(first) = tokens.next() else {
                continue;
            };
            if first.eq_ignore_ascii_case("AUTH") {
                mechanisms.extend(tokens.map(|mechanism| mechanism.to_ascii_uppercase()));
            } else if let Some(mechanism) = first
                .strip_prefix("AUTH=")
                .or_else(|| first.strip_prefix("auth="))
            {
                mechanisms.push(mechanism.to_ascii_uppercase());
                mechanisms.extend(tokens.map(|mechanism| mechanism.to_ascii_uppercase()));
            }
        }
        mechanisms
    }
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.as_mut().get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            Stream::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.as_mut().get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            Stream::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.as_mut().get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Stream::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.as_mut().get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Stream::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

struct SmtpConnection {
    reader: BufReader<Stream>,
}

impl SmtpConnection {
    fn new(stream: Stream) -> Self {
        Self {
            reader: BufReader::new(stream),
        }
    }

    async fn upgrade_tls_from_tcp(tcp: TcpStream, host: &str) -> Result<Self, String> {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(ring_provider())
            .with_safe_default_protocol_versions()
            .map_err(|error| error.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(config));
        let server_name =
            ServerName::try_from(host.to_owned()).map_err(|error| error.to_string())?;
        let stream = timeout(IO_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| "SMTP TLS handshake timed out".to_owned())?
            .map_err(|error| format!("TLS handshake failed: {error}"))?;
        Ok(Self::new(Stream::Tls(Box::new(stream))))
    }

    async fn upgrade_tls(self, host: &str) -> Result<Self, String> {
        let tcp = match self.reader.into_inner() {
            Stream::Plain(tcp) => tcp,
            Stream::Tls(_) => return Err("SMTP connection is already encrypted".to_owned()),
        };
        Self::upgrade_tls_from_tcp(tcp, host).await
    }

    async fn write_line(&mut self, line: &str) -> Result<(), String> {
        let mut data = Vec::with_capacity(line.len() + 2);
        data.extend_from_slice(line.as_bytes());
        data.extend_from_slice(b"\r\n");
        timeout(IO_TIMEOUT, self.reader.get_mut().write_all(&data))
            .await
            .map_err(|_| "SMTP write timed out".to_owned())?
            .map_err(|error| format!("SMTP write failed: {error}"))?;
        timeout(IO_TIMEOUT, self.reader.get_mut().flush())
            .await
            .map_err(|_| "SMTP flush timed out".to_owned())?
            .map_err(|error| format!("SMTP flush failed: {error}"))
    }

    async fn read_response(&mut self) -> Result<SmtpResponse, String> {
        let mut lines = Vec::new();
        let mut code = None;
        loop {
            let mut line = String::new();
            let read = timeout(IO_TIMEOUT, self.reader.read_line(&mut line))
                .await
                .map_err(|_| "SMTP read timed out".to_owned())?
                .map_err(|error| format!("SMTP read failed: {error}"))?;
            if read == 0 {
                return Err("SMTP connection closed".to_owned());
            }
            if line.len() < 3 || !line.as_bytes()[..3].iter().all(u8::is_ascii_digit) {
                return Err(format!("invalid SMTP response: {line:?}"));
            }
            let response_code: u16 = line[..3]
                .parse()
                .map_err(|_| format!("invalid SMTP response code: {line:?}"))?;
            if code.is_none() {
                code = Some(response_code);
            }
            lines.push(line.trim_end_matches(['\r', '\n']).to_owned());
            if line.as_bytes().get(3) != Some(&b'-') {
                break;
            }
        }
        Ok(SmtpResponse {
            code: code.unwrap_or(0),
            lines,
        })
    }

    async fn command(&mut self, line: &str, expected: &[u16]) -> Result<SmtpResponse, String> {
        self.write_line(line).await?;
        let response = self.read_response().await?;
        if !expected.contains(&response.code) {
            return Err(format!(
                "SMTP command `{}` failed: {}",
                line.split_whitespace().next().unwrap_or(line),
                response.summary()
            ));
        }
        Ok(response)
    }

    async fn write_data(&mut self, message: &str) -> Result<(), String> {
        let normalized = message.replace("\r\n", "\n").replace('\r', "\n");
        let body = normalized.strip_suffix('\n').unwrap_or(&normalized);
        let mut data = Vec::with_capacity(message.len() + 16);
        for line in body.split('\n') {
            if line.starts_with('.') {
                data.push(b'.');
            }
            data.extend_from_slice(line.as_bytes());
            data.extend_from_slice(b"\r\n");
        }
        data.extend_from_slice(b".\r\n");
        timeout(IO_TIMEOUT, self.reader.get_mut().write_all(&data))
            .await
            .map_err(|_| "SMTP write timed out".to_owned())?
            .map_err(|error| format!("SMTP write failed: {error}"))?;
        timeout(IO_TIMEOUT, self.reader.get_mut().flush())
            .await
            .map_err(|_| "SMTP flush timed out".to_owned())?
            .map_err(|error| format!("SMTP flush failed: {error}"))
    }
}

#[allow(deprecated)]
fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
