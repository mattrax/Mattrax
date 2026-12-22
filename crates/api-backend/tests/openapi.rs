#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The generated OpenAPI document.

use mttx_testkit::TestServer;

#[tokio::test]
async fn internal_endpoints_are_excluded_from_openapi() {
    let server = TestServer::new().await;
    let spec =
        ruse_openapi::generate(&server.router, ruse_openapi::Info::new("Mattrax", "test")).unwrap();
    let document = spec.as_value();
    let paths = document["paths"].as_object().unwrap();

    assert!(paths.contains_key("/api/v1/health"));
    assert!(paths.contains_key("/api/v1/tenants/{tenant}/enrollment-token"));
    assert!(paths.contains_key("/api/v1/oauth/token"));

    let internal: Vec<&String> = paths
        .keys()
        .filter(|path| {
            path.starts_with("/api/v1/blobs")
                || path.starts_with("/enroll")
                || path.starts_with("/mdm")
        })
        .collect();
    assert_eq!(internal, Vec::<&String>::new(), "internal paths in OpenAPI");
}
