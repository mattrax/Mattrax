//! The bridge from Ruse's typed client to the host's egress seam.
//!
//! The endpoint constant supplies the method, path, request encoding and
//! response decoding. This transport adds the DPoP or bearer credential and
//! sends the request through `mttx_egress`.

use http::header::{ACCEPT, AUTHORIZATION, COOKIE};
use http::{HeaderName, HeaderValue, Method};
use mttx_egress::{Policy, Request};
use ruse::Body;
use ruse::client::{Transport, TransportFuture};
use url::Url;

use crate::error::Error;
use crate::host::context::Context;
use crate::host::dpop::{self, DpopKey};

const DPOP: HeaderName = HeaderName::from_static("dpop");

/// How a request proves who is calling.
#[derive(Clone)]
pub(crate) enum Auth {
    /// No credential, for public endpoints such as health and device authorization.
    None,
    /// A bearer token: an OIDC token from the environment or CI.
    Bearer(String),
    /// A stored session: the token, presented with a proof made by its key.
    Dpop { token: String, key: DpopKey },
    /// A DPoP proof signed by the key a device-flow token is being polled for,
    /// with no access token yet.
    ProofOnly { key: DpopKey },
}

pub(crate) struct RuseTransport {
    pub(crate) context: Context,
    pub(crate) auth: Auth,
}

impl Transport for RuseTransport {
    fn send(&self, request: http::Request<Body>) -> TransportFuture<'_> {
        let context = self.context.clone();
        let auth = self.auth.clone();
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let body = body
                .collect()
                .await
                .map_err(|error| error as ruse::BoxError)?;
            let url = Url::parse(&parts.uri.to_string())
                .map_err(|error| Box::new(error) as ruse::BoxError)?;
            let mut headers = parts.headers;
            headers.remove(AUTHORIZATION);
            headers.remove(COOKIE);
            headers.remove(DPOP);
            let mut request = Request::new(parts.method, url);
            request.headers = headers;
            request.body = body;

            apply_auth(&mut request, &auth, &context).map_err(|error| {
                Box::new(std::io::Error::other(error.to_string())) as ruse::BoxError
            })?;

            let response = context
                .egress
                .send(Policy::Trusted, request)
                .await
                .map_err(|error| Box::new(error) as ruse::BoxError)?;
            let mut built = http::Response::builder()
                .status(response.status)
                .body(Body::from(response.body))
                .map_err(|error| Box::new(error) as ruse::BoxError)?;
            *built.headers_mut() = response.headers;
            Ok(built)
        })
    }
}

pub(crate) fn apply_auth(
    request: &mut Request,
    auth: &Auth,
    context: &Context,
) -> Result<(), Error> {
    match auth {
        Auth::None => {}
        Auth::Bearer(token) => {
            request
                .headers
                .insert(AUTHORIZATION, header_value(&format!("Bearer {token}"))?);
        }
        Auth::Dpop { token, key } => {
            let proof = proof(context, key, &request.method, &request.url, Some(token))?;
            request
                .headers
                .insert(AUTHORIZATION, header_value(&format!("DPoP {token}"))?);
            request.headers.insert(DPOP, header_value(&proof)?);
        }
        Auth::ProofOnly { key } => {
            let proof = proof(context, key, &request.method, &request.url, None)?;
            request.headers.insert(DPOP, header_value(&proof)?);
        }
    }
    Ok(())
}

fn proof(
    context: &Context,
    key: &DpopKey,
    method: &Method,
    url: &Url,
    access_token: Option<&str>,
) -> Result<String, Error> {
    dpop::proof(
        key,
        context.entropy.as_ref(),
        context.clock.now().unix_millis(),
        method.as_str(),
        url,
        access_token,
    )
    .map_err(Error::Other)
}

pub(crate) fn json_request(method: Method, url: &str) -> Result<Request, Error> {
    let mut request = Request::new(method, parse_url(url)?);
    request
        .headers
        .insert(ACCEPT, HeaderValue::from_static("application/json"));
    Ok(request)
}

pub(crate) fn parse_url(url: &str) -> Result<Url, Error> {
    Url::parse(url).map_err(|error| Error::Other(format!("invalid URL '{url}': {error}")))
}

pub(crate) fn header_value(value: &str) -> Result<HeaderValue, Error> {
    HeaderValue::from_str(value).map_err(|error| Error::Other(format!("invalid header: {error}")))
}

/// Normalises a server address: trims blanks and trailing slashes, and drops a
/// trailing `/api/v1`, so `https://mdm.acme.com/api/v1/` and
/// `https://mdm.acme.com` name the same server.
pub fn normalise_server(server: &str) -> String {
    let trimmed = server.trim().trim_end_matches('/');
    let base = trimmed.strip_suffix("/api/v1").unwrap_or(trimmed);
    base.to_owned()
}
