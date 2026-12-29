//! The TLS "ask" endpoint. A reverse proxy that issues certificates on demand (Caddy's
//! contract) asks `GET /.well-known/mattrax-tls?domain=<host>` before it issues one: `200`
//! when this server serves the host, `404` otherwise. Public, and it answers with no body.

use std::sync::Arc;

use http::StatusCode;
use mttx_config_schema::normalise_hostname;
use ruse::{Body, Endpoint, ErasedEndpoint, Input, Response, Responses, status};
use ruse_openapi::OpenAPI;

use crate::http_util::{build, problem_body};
use crate::net::hosts::{HostKind, normalise_host};
use crate::state::ApiState;

/// `GET /.well-known/mattrax-tls`, answered from the server's hosts and depot.
pub fn ask_endpoint(state: Arc<ApiState>) -> ErasedEndpoint {
    Endpoint::<Input, Response<status::Code<200>, Body>>::get(
        "getWellKnownMattraxTls",
        "/.well-known/mattrax-tls",
    )
    .annotate(OpenAPI::Exclude(true))
    .responses(Response::<status::Code<200>, Body>::new().content_type("text/plain"))
    .handle(move |request| {
        let state = Arc::clone(&state);
        async move {
            let response = answer(&state, &request.raw().uri).await;
            Ok(Responses::raw(response))
        }
    })
}

/// The response to one ask: `200` empty when the requested host is served, `404`
/// when it isn't, `400` when the `domain` parameter is missing or not a hostname.
pub async fn answer(state: &ApiState, uri: &http::Uri) -> http::Response<Body> {
    let Some(domain) = requested_domain(uri.query()) else {
        return problem(
            StatusCode::BAD_REQUEST,
            "invalid-domain",
            "send one hostname in the domain query parameter",
        );
    };
    match serves(state, &domain).await {
        Ok(true) => no_content(StatusCode::OK),
        Ok(false) => no_content(StatusCode::NOT_FOUND),
        Err(error) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            error.to_string(),
        ),
    }
}

/// Whether this server serves `host`: the public host, a tenant's default management
/// host while the tenant exists, or any host a live tenant claims as its management
/// host or as `enterpriseenrollment.<domain>`.
pub async fn serves(state: &ApiState, host: &str) -> Result<bool, mttx_depot::Error> {
    let host = normalise_host(host);
    match state.hosts().classify(&host) {
        HostKind::Public => return Ok(true),
        HostKind::Tenant(tenant) => {
            if state.store.depot.tenant_get(&tenant).await?.is_some() {
                return Ok(true);
            }
        }
        HostKind::Other(_) => {}
    }
    Ok(state
        .store
        .depot
        .tenant_find_by_host(&host)
        .await?
        .is_some())
}

/// The one hostname in the `domain` query parameter, normalised.
fn requested_domain(query: Option<&str>) -> Option<String> {
    let mut domains = url::form_urlencoded::parse(query?.as_bytes())
        .filter(|(key, _)| key == "domain")
        .map(|(_, value)| value.into_owned());
    let domain = domains.next()?;
    if domains.next().is_some() {
        return None;
    }
    normalise_hostname(&domain)
}

fn no_content(status: StatusCode) -> http::Response<Body> {
    build(status, &[("cache-control", "no-store")], Body::empty())
}

fn problem(status: StatusCode, code: &str, detail: impl Into<String>) -> http::Response<Body> {
    let body = problem_body(status, code, &detail.into());
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    build(
        status,
        &[
            ("content-type", "application/problem+json"),
            ("cache-control", "no-store"),
        ],
        bytes,
    )
}
