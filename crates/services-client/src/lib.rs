use reqwest::Client;
use serde::Serialize;
use serde::de::DeserializeOwned;
use services_api::{
    ApproveRequest, ApproveResponse, CreateLinkRequest, CreateLinkResponse, ErrorResponse,
    LinkStatusResponse, POLL_TOKEN_QUERY, SendEmailRequest, SendEmailResponse, VerifyCodeRequest,
    VerifyCodeResponse,
};
use std::fmt;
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
            } => {
                write!(f, "services API error ({status} {code}): {message}")
            }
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
macro_rules! post_endpoint {
    ($name:ident($($arg:ident: $ty:ty),*); $req:ty => $ret:ty, $segments:expr) => {
        pub async fn $name(&self $(, $arg: $ty)*, request: &$req) -> Result<$ret, Error> {
            self.post_json($segments, request).await
        }
    };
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
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Vec<u8>, Error> {
        let response = request.header("accept", "application/json").send().await?;
        let status = response.status();
        let bytes = response.bytes().await?;
        if !status.is_success() {
            return Err(api_error(status.as_u16(), &bytes));
        }
        Ok(bytes.to_vec())
    }
    async fn post_json<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        segments: &[&str],
        request: &Req,
    ) -> Result<Resp, Error> {
        let url = self.endpoint(segments)?;
        let bytes = self.send(self.http.post(url).json(request)).await?;
        decode_json(&bytes)
    }
    post_endpoint!(
        create_link(); CreateLinkRequest => CreateLinkResponse,
        &["v1", "apns", "links"]
    );
    post_endpoint!(
        send_email(link_id: &str); SendEmailRequest => SendEmailResponse,
        &["v1", "apns", "links", link_id, "email"]
    );
    post_endpoint!(
        verify_code(link_id: &str); VerifyCodeRequest => VerifyCodeResponse,
        &["v1", "apns", "links", link_id, "verify"]
    );
    post_endpoint!(
        approve(link_id: &str); ApproveRequest => ApproveResponse,
        &["v1", "apns", "links", link_id, "approve"]
    );
    pub async fn get_link(
        &self,
        link_id: &str,
        poll_token: &str,
    ) -> Result<LinkStatusResponse, Error> {
        let mut url = self.endpoint(&["v1", "apns", "links", link_id])?;
        url.query_pairs_mut()
            .append_pair(POLL_TOKEN_QUERY, poll_token);
        decode_json(&self.send(self.http.get(url)).await?)
    }
    pub async fn health(&self) -> Result<(), Error> {
        self.send(self.http.get(self.endpoint(&["health"])?))
            .await
            .map(|_| ())
    }
    fn endpoint(&self, segments: &[&str]) -> Result<Url, Error> {
        let mut url = Url::parse(&self.base_url).map_err(|err| Error::Url(err.to_string()))?;
        url.set_query(None);
        url.set_fragment(None);
        let mut path = url
            .path_segments_mut()
            .map_err(|_| Error::Url("base URL cannot be a base".into()))?;
        path.pop_if_empty().extend(segments.iter().copied());
        drop(path);
        Ok(url)
    }
}
fn api_error(status: u16, bytes: &[u8]) -> Error {
    let (code, message) = match serde_json::from_slice::<ErrorResponse>(bytes) {
        Ok(error) => (error.code, error.message),
        Err(_) => (
            "http_error".to_string(),
            String::from_utf8_lossy(bytes).chars().take(200).collect(),
        ),
    };
    Error::Api {
        status,
        code,
        message,
    }
}
fn decode_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(bytes).map_err(|err| Error::Decode(err.to_string()))
}
#[allow(deprecated)]
fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn invalid_base_url_is_reported() {
        let client = ServicesClient::new("not a url");
        assert!(matches!(client.endpoint(&["health"]), Err(Error::Url(_))));
        let client = ServicesClient::new("mailto:x@example.com");
        assert!(matches!(client.endpoint(&["health"]), Err(Error::Url(_))));
    }
}
