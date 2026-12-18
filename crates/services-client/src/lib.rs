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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn endpoint(base: &str, segments: &[&str]) -> String {
        ServicesClient::new(base)
            .endpoint(segments)
            .unwrap()
            .to_string()
    }

    #[test]
    fn endpoint_appends_to_the_base_path() {
        for base in [
            "https://svc.example",
            "https://svc.example/",
            " https://svc.example// ",
        ] {
            assert_eq!(
                endpoint(base, &["v1", "apns", "links"]),
                "https://svc.example/v1/apns/links",
                "{base:?}"
            );
        }
        assert_eq!(
            endpoint("https://svc.example/prefix/", &["health"]),
            "https://svc.example/prefix/health"
        );
        assert_eq!(
            endpoint("https://svc.example/prefix?x=1#frag", &["health"]),
            "https://svc.example/prefix/health"
        );
    }

    #[test]
    fn link_id_cannot_escape_its_path_segment() {
        assert_eq!(
            endpoint(
                "https://svc.example",
                &["v1", "apns", "links", "a/b?c#d", "approve"]
            ),
            "https://svc.example/v1/apns/links/a%2Fb%3Fc%23d/approve"
        );
    }

    #[test]
    fn invalid_base_url_is_reported() {
        let client = ServicesClient::new("not a url");
        assert!(matches!(client.endpoint(&["health"]), Err(Error::Url(_))));
        let client = ServicesClient::new("mailto:x@example.com");
        assert!(matches!(client.endpoint(&["health"]), Err(Error::Url(_))));
    }

    #[test]
    fn api_error_uses_the_service_error_body_when_present() {
        let error = api_error(429, br#"{"code":"rate_limited","message":"Slow down."}"#);
        assert!(matches!(
            error,
            Error::Api { status: 429, ref code, ref message }
                if code == "rate_limited" && message == "Slow down."
        ));
    }

    #[test]
    fn api_error_falls_back_to_a_truncated_body() {
        let body = "é".repeat(300);
        let Error::Api {
            status,
            code,
            message,
        } = api_error(502, body.as_bytes())
        else {
            panic!("expected api error");
        };
        assert_eq!((status, code.as_str()), (502, "http_error"));
        assert_eq!(message.chars().count(), 200);
    }

    /// Serve one HTTP response and return the raw request head it received.
    async fn serve_once(
        status: &'static str,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buf).await.unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..read]);
            }
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });
        (base, handle)
    }

    fn request_line(request: &str) -> &str {
        request.lines().next().unwrap()
    }

    #[tokio::test]
    async fn get_link_encodes_the_poll_token_and_link_id() {
        let (base, server) =
            serve_once("403 Forbidden", r#"{"code":"forbidden","message":"No."}"#).await;
        let client = ServicesClient::new(base);
        let err = client.get_link("a/b", "tok&en=+/").await.unwrap_err();
        assert!(matches!(err, Error::Api { status: 403, ref code, .. } if code == "forbidden"));

        let request = server.await.unwrap();
        assert_eq!(
            request_line(&request),
            "GET /v1/apns/links/a%2Fb?poll_token=tok%26en%3D%2B%2F HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn success_with_an_unexpected_body_is_a_decode_error() {
        let (base, server) = serve_once("200 OK", r#"{"unexpected":true}"#).await;
        let client = ServicesClient::new(base);
        let err = client
            .approve(
                "link",
                &ApproveRequest {
                    session_token: "token".into(),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Decode(_)), "{err}");
        assert_eq!(
            request_line(&server.await.unwrap()),
            "POST /v1/apns/links/link/approve HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn health_reports_non_success_statuses() {
        let (base, _server) = serve_once(
            "503 Service Unavailable",
            r#"{"code":"unhealthy","message":"Vendor identity is missing."}"#,
        )
        .await;
        let err = ServicesClient::new(base).health().await.unwrap_err();
        assert!(matches!(err, Error::Api { status: 503, ref code, .. } if code == "unhealthy"));
    }
}
