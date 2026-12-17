//! Typed HTTP client for the hosted APNs CSR signing service.

use std::fmt;

use reqwest::Client;
use serde::de::DeserializeOwned;
use services_api::{
    ApproveRequest, ApproveResponse, CreateLinkRequest, CreateLinkResponse, ErrorResponse,
    LinkStatusResponse, POLL_TOKEN_QUERY, SendEmailRequest, SendEmailResponse, VerifyCodeRequest,
    VerifyCodeResponse,
};
use url::Url;

#[derive(Debug)]
pub enum Error {
    Http(reqwest::Error),
    Url(String),
    Decode(String),
    Api {
        status: u16,
        code: String,
        message: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => write!(f, "request failed: {error}"),
            Self::Url(message) => write!(f, "invalid base URL: {message}"),
            Self::Decode(message) => write!(f, "could not decode response: {message}"),
            Self::Api {
                status,
                code,
                message,
            } => write!(f, "services API error ({status} {code}): {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(error) => Some(error),
            _ => None,
        }
    }
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error)
    }
}

#[derive(Clone, Debug)]
pub struct ServicesClient {
    base_url: String,
    http: Client,
}

impl ServicesClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        install_tls_provider();
        Self::with_client(base_url, Client::new())
    }

    pub fn with_client(base_url: impl Into<String>, http: Client) -> Self {
        Self {
            base_url: base_url.into().trim().trim_end_matches('/').to_string(),
            http,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn create_link(
        &self,
        request: &CreateLinkRequest,
    ) -> Result<CreateLinkResponse, Error> {
        let url = self.endpoint(&["v1", "apns", "links"])?;
        let response = self
            .http
            .post(url)
            .header("accept", "application/json")
            .json(request)
            .send()
            .await?;
        decode_json(response).await
    }

    pub async fn send_email(
        &self,
        link_id: &str,
        request: &SendEmailRequest,
    ) -> Result<SendEmailResponse, Error> {
        let url = self.endpoint(&["v1", "apns", "links", link_id, "email"])?;
        let response = self
            .http
            .post(url)
            .header("accept", "application/json")
            .json(request)
            .send()
            .await?;
        decode_json(response).await
    }

    pub async fn verify_code(
        &self,
        link_id: &str,
        request: &VerifyCodeRequest,
    ) -> Result<VerifyCodeResponse, Error> {
        let url = self.endpoint(&["v1", "apns", "links", link_id, "verify"])?;
        let response = self
            .http
            .post(url)
            .header("accept", "application/json")
            .json(request)
            .send()
            .await?;
        decode_json(response).await
    }

    pub async fn approve(
        &self,
        link_id: &str,
        request: &ApproveRequest,
    ) -> Result<ApproveResponse, Error> {
        let url = self.endpoint(&["v1", "apns", "links", link_id, "approve"])?;
        let response = self
            .http
            .post(url)
            .header("accept", "application/json")
            .json(request)
            .send()
            .await?;
        decode_json(response).await
    }

    pub async fn get_link(
        &self,
        link_id: &str,
        poll_token: &str,
    ) -> Result<LinkStatusResponse, Error> {
        let mut url = self.endpoint(&["v1", "apns", "links", link_id])?;
        url.query_pairs_mut()
            .append_pair(POLL_TOKEN_QUERY, poll_token);
        let response = self
            .http
            .get(url)
            .header("accept", "application/json")
            .send()
            .await?;
        decode_json(response).await
    }

    pub async fn health(&self) -> Result<(), Error> {
        let url = self.endpoint(&["health"])?;
        let response = self
            .http
            .get(url)
            .header("accept", "application/json")
            .send()
            .await?;
        let status = response.status();
        let bytes = response.bytes().await?;
        if status.is_success() {
            return Ok(());
        }
        Err(api_error(status.as_u16(), &bytes))
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url, Error> {
        let mut url = Url::parse(&self.base_url).map_err(|err| Error::Url(err.to_string()))?;
        url.set_query(None);
        url.set_fragment(None);
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| Error::Url("base URL cannot be a base".into()))?;
            path.pop_if_empty();
            for segment in segments {
                path.push(segment);
            }
        }
        Ok(url)
    }
}

fn api_error(status: u16, bytes: &[u8]) -> Error {
    match serde_json::from_slice::<ErrorResponse>(bytes) {
        Ok(error) => Error::Api {
            status,
            code: error.code,
            message: error.message,
        },
        Err(_) => Error::Api {
            status,
            code: "http_error".to_string(),
            message: String::from_utf8_lossy(bytes).chars().take(200).collect(),
        },
    }
}

async fn decode_json<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, Error> {
    let status = response.status();
    let bytes = response.bytes().await?;
    if !status.is_success() {
        return Err(api_error(status.as_u16(), &bytes));
    }
    serde_json::from_slice(&bytes).map_err(|err| Error::Decode(err.to_string()))
}

#[allow(deprecated)]
fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
