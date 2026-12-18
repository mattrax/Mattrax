#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use mttx_api::Registration;
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::{ApiState, auth_ui, enrollment, oauth, router as api_router, sso};
use mttx_depot::Depot;
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::Timestamp;
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;
use ruse::Router;

#[tokio::test]
async fn internal_endpoints_are_excluded_from_openapi() {
    let dir = std::env::temp_dir().join(format!(
        "mattrax-openapi-test-{}-{}",
        std::process::id(),
        Timestamp::now().unix_timestamp()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let storage: Arc<dyn Storage> =
        Arc::new(FsStorage::from_url(&format!("fs://{}", dir.join("storage").display())).unwrap());
    let depot: Arc<dyn Depot> = Arc::new(SqliteDepot::connect("sqlite::memory:").await.unwrap());
    let state = ApiState::new(
        storage,
        depot,
        SecretCrypto::new([7u8; 32]),
        None,
        Some("http://mattrax.test".to_owned()),
        None,
        Registration::Disabled,
    );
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
