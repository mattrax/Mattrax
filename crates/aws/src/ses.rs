//! The one SES v2 call Mattrax makes: SendEmail with simple content.

use std::fmt;
use std::time::Duration;

use jiff::Timestamp;
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::{CredentialsError, CredentialsProvider, Request, sign};

const TIMEOUT: Duration = Duration::from_secs(15);

/// One message to one recipient.
#[derive(Clone, Debug)]
pub struct OutboundEmail<'a> {
    /// A display name and address, such as `Mattrax <hello@mattrax.app>`.
    pub from: &'a str,
    pub to: &'a str,
    pub subject: &'a str,
    pub text: &'a str,
    pub html: Option<&'a str>,
}

/// Sends email through Amazon SES v2.
#[derive(Clone, Debug)]
pub struct Ses {
    region: String,
    endpoint: Url,
    credentials: CredentialsProvider,
    http: reqwest::Client,
}

/// Why SES did not take a message.
#[derive(Debug)]
pub enum SesError {
    Credentials(CredentialsError),
    Request(reqwest::Error),
    /// SES answered with an error. `code` is its error type, such as
    /// `TooManyRequestsException` or `MessageRejected`.
    Response {
        status: StatusCode,
        code: String,
        message: String,
    },
}

impl SesError {
    /// Whether trying again later may work.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Credentials(_) | Self::Request(_) => true,
            Self::Response { status, code, .. } => {
                status.is_server_error()
                    || *status == StatusCode::TOO_MANY_REQUESTS
                    || code == "TooManyRequestsException"
                    || code == "LimitExceededException"
                    || code == "SendingPausedException"
            }
        }
    }
}

impl fmt::Display for SesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Credentials(error) => write!(f, "{error}"),
            Self::Request(error) => write!(f, "could not reach SES: {error}"),
            Self::Response {
                status,
                code,
                message,
            } => write!(f, "SES SendEmail returned {status} {code}: {message}"),
        }
    }
}

impl std::error::Error for SesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Credentials(error) => Some(error),
            Self::Request(error) => Some(error),
            Self::Response { .. } => None,
        }
    }
}

#[derive(Deserialize)]
struct SendEmailResponse {
    #[serde(rename = "MessageId")]
    message_id: Option<String>,
}

#[derive(Deserialize)]
struct ErrorResponse {
    #[serde(alias = "Message")]
    message: Option<String>,
    #[serde(rename = "__type")]
    kind: Option<String>,
    code: Option<String>,
}

impl Ses {
    /// SES in `region` at its public endpoint.
    pub fn new(region: &str, credentials: CredentialsProvider) -> Result<Self, reqwest::Error> {
        let endpoint = Url::parse(&format!("https://email.{region}.amazonaws.com"))
            .unwrap_or_else(|_| unreachable!("a region makes a valid URL"));
        Self::with_endpoint(region, endpoint, credentials)
    }

    /// SES at another endpoint, for tests.
    pub fn with_endpoint(
        region: &str,
        endpoint: Url,
        credentials: CredentialsProvider,
    ) -> Result<Self, reqwest::Error> {
        install_tls_provider();
        let http = reqwest::Client::builder().timeout(TIMEOUT).build()?;
        Ok(Self {
            region: region.to_owned(),
            endpoint,
            credentials,
            http,
        })
    }

    /// Send one message and return SES's message ID.
    pub async fn send(&self, email: &OutboundEmail<'_>) -> Result<String, SesError> {
        let credentials = self
            .credentials
            .get(&self.http)
            .await
            .map_err(SesError::Credentials)?;
        let mut body = json!({ "Text": { "Data": email.text, "Charset": "UTF-8" } });
        if let Some(html) = email.html {
            body["Html"] = json!({ "Data": html, "Charset": "UTF-8" });
        }
        let body = json!({
            "FromEmailAddress": email.from,
            "Destination": { "ToAddresses": [email.to] },
            "Content": {
                "Simple": {
                    "Subject": { "Data": email.subject, "Charset": "UTF-8" },
                    "Body": body,
                },
            },
        })
        .to_string();
        let mut url = self.endpoint.clone();
        url.set_path("/v2/email/outbound-emails");
        let signed = sign(
            &credentials,
            &self.region,
            "ses",
            &Request {
                method: "POST",
                url: &url,
                headers: &[("content-type", "application/json")],
                body: body.as_bytes(),
            },
            Timestamp::now(),
        );
        let mut request = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .body(body);
        for (name, value) in signed.headers {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|error| SesError::Request(error.without_url()))?;
        let status = response.status();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(':').next().unwrap_or(value).to_owned());
        let text = response
            .text()
            .await
            .map_err(|error| SesError::Request(error.without_url()))?;
        if !status.is_success() {
            let parsed = serde_json::from_str::<ErrorResponse>(&text).ok();
            let code = error_type
                .or_else(|| {
                    parsed
                        .as_ref()
                        .and_then(|error| error.kind.clone().or_else(|| error.code.clone()))
                })
                .map(|kind| kind.rsplit('#').next().unwrap_or(&kind).to_owned())
                .unwrap_or_else(|| status.as_u16().to_string());
            let message = parsed
                .and_then(|error| error.message)
                .unwrap_or_else(|| text.chars().take(200).collect());
            return Err(SesError::Response {
                status,
                code,
                message,
            });
        }
        let message_id = serde_json::from_str::<SendEmailResponse>(&text)
            .ok()
            .and_then(|response| response.message_id)
            .unwrap_or_default();
        Ok(message_id)
    }
}

#[allow(deprecated)]
fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
