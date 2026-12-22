//! First-party reverse proxy for the Cloud web UI's PostHog analytics.
//!
//! Only mounted in Mattrax Cloud mode (`MATTRAX_CLOUD_PLATFORM_KEY` set), so
//! self-hosted servers never send anything to PostHog. The web UI sends each PostHog request to
//! `/ph_4DkU/<base64url of the PostHog path>`, because filter lists block
//! PostHog's endpoint paths on any domain. The landing site's Worker uses the
//! same prefix and encoding.
//!
//! Only headers PostHog needs are forwarded, so the caller's cookies and
//! `Authorization` never leave the server.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::{BodyExt, Limited};
use ruse::{Body, Router, StatusCode};

pub const PROXY_PREFIX: &str = "/ph_4DkU";

const INGESTION_HOST: &str = "us.i.posthog.com";
const ASSETS_HOST: &str = "us-assets.i.posthog.com";
const MAX_BODY_BYTES: usize = 1024 * 1024;

const FORWARDED_REQUEST_HEADERS: [http::HeaderName; 4] = [
    http::header::CONTENT_TYPE,
    http::header::CONTENT_ENCODING,
    http::header::USER_AGENT,
    http::HeaderName::from_static("x-forwarded-for"),
];
const FORWARDED_RESPONSE_HEADERS: [http::HeaderName; 4] = [
    http::header::CONTENT_TYPE,
    http::header::CONTENT_ENCODING,
    http::header::CACHE_CONTROL,
    http::header::ETAG,
];

/// The router to nest at [`PROXY_PREFIX`].
pub fn proxy() -> Router {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    Router::new().fallback(move |request: http::Request<Body>| {
        let client = client.clone();
        async move { forward(&client, request).await.unwrap_or_else(empty) }
    })
}

async fn forward(
    client: &reqwest::Client,
    request: http::Request<Body>,
) -> Result<http::Response<Body>, StatusCode> {
    let (parts, body) = request.into_parts();
    let path = decode_path(parts.uri.path()).ok_or(StatusCode::NOT_FOUND)?;
    let asset = path.starts_with("/static/") || path.starts_with("/array/");
    let host = if asset { ASSETS_HOST } else { INGESTION_HOST };
    let mut url = format!("https://{host}{path}");
    if let Some(query) = parts.uri.query() {
        url.push('?');
        url.push_str(query);
    }
    let url = reqwest::Url::parse(&url).map_err(|_| StatusCode::NOT_FOUND)?;
    if url.host_str() != Some(host) {
        return Err(StatusCode::NOT_FOUND);
    }

    let body = Limited::new(body, MAX_BODY_BYTES)
        .collect()
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?
        .to_bytes();
    let mut upstream = client.request(parts.method, url).body(body);
    for name in FORWARDED_REQUEST_HEADERS {
        for value in parts.headers.get_all(&name) {
            upstream = upstream.header(&name, value);
        }
    }
    let response = upstream.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;

    let mut builder = http::Response::builder().status(response.status());
    for name in FORWARDED_RESPONSE_HEADERS {
        if !asset && name == http::header::CACHE_CONTROL {
            continue;
        }
        for value in response.headers().get_all(&name) {
            builder = builder.header(&name, value);
        }
    }
    // PostHog's SDK files are versioned and immutable, so they may be cached.
    // Ingestion and config responses must never be.
    if !asset {
        builder = builder.header(http::header::CACHE_CONTROL, "no-store");
    }
    builder
        .body(Body::from_stream(response.bytes_stream()))
        .map_err(|_| StatusCode::BAD_GATEWAY)
}

/// Returns the PostHog path for a proxy path (relative to [`PROXY_PREFIX`]).
fn decode_path(path: &str) -> Option<String> {
    let encoded = path.trim_start_matches('/');
    let decoded = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    decoded.starts_with('/').then_some(decoded)
}

fn empty(status: StatusCode) -> http::Response<Body> {
    let mut response = http::Response::new(Body::empty());
    *response.status_mut() = status;
    response.headers_mut().insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::decode_path;

    #[test]
    fn decodes_encoded_posthog_paths() {
        assert_eq!(decode_path("/L2kvdjAvZS8").as_deref(), Some("/i/v0/e/"));
        assert_eq!(decode_path("/i/v0/e/"), None);
        assert_eq!(decode_path("/ZXZpbC5jb20"), None);
    }
}
