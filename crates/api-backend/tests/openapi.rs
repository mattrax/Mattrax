#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::state::{ApiState, Seams};
use mttx_api_backend::{
    auth_ui, enrollment, install_tls_provider, oauth, router as api_router, sso,
};
use mttx_depot::Depot;
use mttx_depot_sqlite::SqliteDepot;
use mttx_egress::{Egress, ReqwestEgress};
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;
use ruse::Router;

#[tokio::test]
async fn internal_endpoints_are_excluded_from_openapi() {
    let dir = std::env::temp_dir().join(format!(
        "mattrax-openapi-test-{}-{}",
        std::process::id(),
        mttx_testkit::new_ulid()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let storage: Arc<dyn Storage> =
        Arc::new(FsStorage::from_url(&format!("fs://{}", dir.join("storage").display())).unwrap());
    let depot: Arc<dyn Depot> = Arc::new(
        SqliteDepot::connect("sqlite::memory:", Arc::new(mttx_domain::SystemClock))
            .await
            .unwrap(),
    );
    install_tls_provider();
    let settings = Settings::for_tests("http://mattrax.test");
    let egress: Arc<dyn Egress> = Arc::new(ReqwestEgress::new().unwrap());
    let state = ApiState::new(
        &settings,
        storage,
        depot,
        SecretCrypto::new([7u8; 32], Arc::new(mttx_domain::SystemEntropy)),
        Seams::production(egress),
    )
    .unwrap();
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
        assert!(
            !path.starts_with("/auth/"),
            "internal path in OpenAPI: {path}"
        );
        assert!(
            !path.starts_with("/enroll"),
            "internal path in OpenAPI: {path}"
        );
        assert!(
            !path.starts_with("/api/v1/blobs"),
            "internal blob path in OpenAPI: {path}"
        );
    }
    assert!(paths.contains_key("/api/v1/health"));
    assert!(paths.contains_key("/api/v1/tenants/{tenant}/enrollments"));
    assert!(paths.contains_key("/oauth/token"));
}
