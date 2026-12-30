//! The routes a Mattrax server answers, shared by `mattrax serve` and the test
//! harnesses so that every harness serves what the server serves.

use std::sync::Arc;

use mttx_authz::Authority;
use ruse::{Body, Endpoint, ErasedEndpoint, Input, PeerAddr, Response, Responses, Router, status};
use ruse_openapi::{ExternalDocs, OpenAPI};

use crate::http::domains::tls;
use crate::http::domains::windows_discovery;
use crate::http::management;
use crate::http::platform::apple_device;
use crate::state::ApiState;
use crate::{internal_router, root_auth_router, router, validate_access_control};

/// The API under `/api/v1`, the web UI's routes under `/internal`, the sign-in and
/// OAuth routes at the root, the device protocols, discovery and the origin's redirect.
///
/// Routes that are not part of the admin API contract are excluded from the
/// OpenAPI document. The server adds its own layers, documentation, static
/// assets and Android device fallback on top.
pub fn app_router(state: Arc<ApiState>, authority: Authority) -> Router {
    let mut app = Router::new()
        .nest("/api/v1", router(Arc::clone(&state), authority.clone()))
        .nest("/internal", internal_router(Arc::clone(&state)))
        .merge(root_auth_router(Arc::clone(&state)))
        .with(well_known(Arc::clone(&state), authority.clone()))
        .with(security_txt())
        .with(tls::ask_endpoint(Arc::clone(&state)))
        .with(root())
        .annotate(OpenAPI::Transform(mttx_api::openapi::collapse_phase_twins))
        .annotate(OpenAPI::Transform(mttx_api::openapi::order_tags))
        .annotate(OpenAPI::Summary(
            "Open-source device management for Windows, Apple and Android.",
        ))
        .annotate(OpenAPI::Description(
            "Manage Mattrax tenants, deployments, secrets, files, devices and enrollment. Clients get access tokens through the OAuth 2.1 endpoints.",
        ))
        .annotate(OpenAPI::ExternalDocs(&ExternalDocs {
            url: "https://mattrax.app",
            description: Some("Mattrax website"),
        }));
    for endpoint in apple_device::routes(Arc::clone(&state), authority)
        .into_iter()
        .chain(windows_discovery::routes(state))
    {
        app = app.with(endpoint);
    }
    app
}

/// Checks the access declarations of the API and sign-in routes, the only
/// routes that declare access policy. The device protocols, discovery and the
/// origin's redirect are public by design and authenticate in their handlers.
pub fn validate_app_access(state: Arc<ApiState>, authority: Authority) -> Result<(), String> {
    validate_access_control(&router(Arc::clone(&state), authority))?;
    validate_access_control(&internal_router(Arc::clone(&state)))?;
    validate_access_control(&root_auth_router(state))
}

/// GET /: send visitors to the sign-in UI.
fn root() -> ErasedEndpoint {
    Endpoint::<Input, Response<status::Code<302>, ()>>::get("getRoot", "/")
        .annotate(OpenAPI::Exclude(true))
        .responses(
            Response::<status::Code<302>, ()>::new()
                .header("location", "/login")
                .no_content(),
        )
        .handle(|_request| async { Ok(Responses::new(())) })
}

/// RFC 9116 security contact, shared with the public site.
pub const SECURITY_TXT: &str =
    include_str!("../../../../apps/landing/public/.well-known/security.txt");

/// GET /.well-known/security.txt: where to report a vulnerability.
fn security_txt() -> ErasedEndpoint {
    Endpoint::<Input, Response<status::Code<200>, Body>>::get(
        "getSecurityTxt",
        "/.well-known/security.txt",
    )
    .annotate(OpenAPI::Exclude(true))
    .responses(Response::<status::Code<200>, Body>::new().content_type("text/plain"))
    .handle(|_request| async {
        Ok(Responses::raw(crate::http_util::build(
            http::StatusCode::OK,
            &[("content-type", "text/plain; charset=utf-8")],
            Body::from(SECURITY_TXT),
        )))
    })
}

/// GET /.well-known/mattrax-android-enrollment: public tenant discovery.
fn well_known(state: Arc<ApiState>, authority: Authority) -> ErasedEndpoint {
    Endpoint::<Input, Response<status::Code<200>, Body>>::get(
        "getWellKnownAndroidEnrollment",
        "/.well-known/mattrax-android-enrollment",
    )
    .annotate(OpenAPI::Exclude(true))
    .responses(Response::<status::Code<200>, Body>::new().content_type("application/json"))
    .handle(move |request| {
        let state = Arc::clone(&state);
        let authority = authority.clone();
        async move {
            let raw = request.raw();
            let response = management::handle_request(
                &state,
                &raw.method,
                &raw.uri,
                &raw.headers,
                request.peer_addr().map(|PeerAddr(addr)| addr.ip()),
                Default::default(),
                authority.clone(),
            )
            .await;
            Ok(Responses::raw(response))
        }
    })
}
