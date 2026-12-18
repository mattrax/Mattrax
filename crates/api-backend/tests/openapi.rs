#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use mttx_api_backend::{auth_ui, enrollment, oauth, router as api_router, sso};
use mttx_testkit::TestServer;
use ruse::Router;

#[tokio::test]
async fn internal_endpoints_are_excluded_from_openapi() {
    let server = TestServer::new().await;
    let state = Arc::clone(&server.state);
    let router = Router::new()
        .group(auth_ui::auth_ui(Arc::clone(&state)))
        .group(enrollment::enrollment(Arc::clone(&state)))
        .group(sso::sso(Arc::clone(&state)))
        .group(oauth::oauth(Arc::clone(&state)))
        .nest("/api/v1", api_router(state));
    let spec = ruse_openapi::generate(&router, ruse_openapi::Info::new("Mattrax", "test")).unwrap();
    let document = spec.as_value();
    let paths = document["paths"].as_object().unwrap();
    for path in paths.keys() {
        for prefix in ["/auth/", "/enroll", "/api/v1/blobs"] {
            assert!(
                !path.starts_with(prefix),
                "internal path in OpenAPI: {path}"
            );
        }
    }
    for path in [
        "/api/v1/health",
        "/api/v1/tenants/{tenant}/enrollments",
        "/oauth/token",
    ] {
        assert!(paths.contains_key(path), "missing OpenAPI path: {path}");
    }
}
