//! Implementations of the Mattrax HTTP API.

use std::sync::Arc;

use ruse::{Api, Router};

/// Installs the ring rustls crypto provider for reqwest and SMTP TLS clients.
#[allow(deprecated)]
pub fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub mod analytics;
pub mod android_admin;
pub mod android_deploy;
pub mod apple_admin;
pub mod apple_deploy;
pub mod apple_device;
pub mod apple_pki;
pub mod apple_push;
pub mod auth;
pub mod auth_ui;
pub mod blob_token;
pub mod cloud;
pub mod crypto;
pub mod deployment_secrets;
pub mod device_actions;
pub mod enrollment;
mod expiring;
pub mod handlers_account;
pub mod handlers_deployments;
pub mod handlers_files;
pub mod handlers_secrets;
pub mod handlers_services;
pub mod handlers_tenants;
mod http_util;
mod lease;
pub mod login;
pub mod mail;
pub mod management;
pub mod management_key;
pub mod oauth;
pub mod oidc;
pub mod purge;
pub mod services;
pub mod sso;
pub mod state;
pub mod system;
pub mod worker;

pub use crypto::SecretCrypto;
pub use state::ApiState;

pub fn router(state: Arc<ApiState>) -> Router {
    Api::<mttx_api::V1>::new()
        .group(handlers_account::me(Arc::clone(&state)))
        .group(handlers_tenants::tenants(Arc::clone(&state)))
        .group(handlers_secrets::secrets(Arc::clone(&state)))
        .group(handlers_files::files(Arc::clone(&state)))
        .group(handlers_deployments::deployments(Arc::clone(&state)))
        .group(android_admin::devices(Arc::clone(&state)))
        .group(enrollment::admin_enrollment(Arc::clone(&state)))
        .group(apple_admin::apple(Arc::clone(&state)))
        .group(handlers_services::services(Arc::clone(&state)))
        .group(system::system(state))
        .into_router()
}

pub fn validate_access_control(router: &Router) -> Result<(), String> {
    for endpoint in router.endpoints() {
        let middleware: Vec<&str> = endpoint.middleware().collect();
        let is_public = middleware.iter().any(|name| name.ends_with("::Public"));
        if !is_public && endpoint.scopes().next().is_none() {
            return Err(format!(
                "endpoint {:?} {} has no declared scope and is not Public",
                endpoint.method(),
                endpoint.path()
            ));
        }
        let is_tenant_scoped = middleware
            .iter()
            .any(|name| name.contains("::TenantScope<"));
        if is_tenant_scoped && !endpoint.path_params().any(|name| name == "tenant") {
            return Err(format!(
                "tenant-scoped endpoint {:?} {} is missing the :tenant path parameter",
                endpoint.method(),
                endpoint.path()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use mttx_api::access::{ALL_SCOPES, OfflineAccess, Scope};
    use std::collections::BTreeSet;

    #[tokio::test]
    async fn router_scopes_match_all_scopes() {
        let dir = std::env::temp_dir().join(format!(
            "mattrax-access-test-{}-{}",
            std::process::id(),
            ulid::Ulid::generate()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let storage: Arc<dyn mttx_storage::Storage> = Arc::new(
            mttx_storage_fs::FsStorage::from_url(&format!(
                "fs://{}",
                dir.join("storage").display()
            ))
            .unwrap(),
        );
        let depot_impl = mttx_depot_sqlite::SqliteDepot::connect("sqlite::memory:")
            .await
            .unwrap();
        let depot: Arc<dyn mttx_depot::Depot> = Arc::new(depot_impl);
        let state = ApiState::new(
            storage,
            depot,
            SecretCrypto::new([7u8; 32]),
            None,
            Some("http://mattrax.test".to_owned()),
            None,
            mttx_api::Registration::Disabled,
        );
        let router = router(state);
        validate_access_control(&router).expect("valid access declarations");
        let declared: BTreeSet<&'static str> = router
            .endpoints()
            .iter()
            .flat_map(|endpoint| endpoint.scopes())
            .collect();
        let expected: BTreeSet<&'static str> = ALL_SCOPES
            .iter()
            .map(|scope| scope.name)
            .filter(|name| *name != OfflineAccess::NAME)
            .collect();
        assert_eq!(declared, expected);
    }
}
