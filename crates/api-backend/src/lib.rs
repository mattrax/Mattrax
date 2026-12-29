//! Implementations of the Mattrax HTTP API.

use std::sync::Arc;

use ruse::{Api, Router};

/// Installs the ring rustls crypto provider for reqwest and SMTP TLS clients.
#[allow(deprecated)]
pub fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub mod access;
pub mod analytics;
pub mod android_admin;
pub mod android_deploy;
pub mod app;
pub mod apple_admin;
pub mod apple_deploy;
pub mod apple_device;
pub mod apple_pki;
pub mod apple_push;
pub mod auth;
pub mod blob_token;
pub mod branding;
pub mod catalog_cache;
pub mod cloud_link;
pub mod config_cache;
pub mod creation;
pub mod crypto;
mod deployment_lint;
mod deployment_prepare;
pub mod deployment_secrets;
pub mod device_actions;
pub mod dns;
pub mod domain_connect;
pub mod dpop;
pub mod enrollment;
pub mod env;
pub mod fetch_cache;
pub mod handlers_audit;
pub mod handlers_auth;
pub mod handlers_deployments;
pub mod handlers_domains;
pub mod handlers_files;
pub mod handlers_secrets;
pub mod handlers_tenants;
pub mod handoff_machine;
pub mod handoffs;
pub mod hosts;
mod http_util;
pub mod identity;
pub mod keys;
mod lease;
mod lru;
pub mod management;
pub mod management_key;
pub mod oidc;
pub mod origin;
pub mod providers;
pub mod purge;
pub mod services;
pub mod sessions;
pub mod settings;
pub mod sso;
pub mod state;
pub mod sweep;
pub mod system;
mod time;
pub mod tls;
pub mod warnings;
pub mod windows_deploy;
pub mod windows_discovery;
pub mod worker;

pub use app::{app_router, validate_app_access};
pub use crypto::SecretCrypto;
pub use state::ApiState;

/// The sign-in protocol and OAuth routes at the origin root, where identity
/// providers, browsers and clients reach them.
pub fn root_auth_router(state: Arc<ApiState>) -> Router {
    Api::<mttx_api::V1>::new()
        .group(handlers_auth::sso_protocol(Arc::clone(&state)))
        .group(handlers_auth::oauth(state))
        .into_router()
}

/// The routes for the web UI this server ships, which have no stability promise. Mounted at `/internal`.
pub fn internal_router(state: Arc<ApiState>) -> Router {
    Api::<mttx_api::V1>::new()
        .group(handlers_auth::web_ui(state))
        .into_router()
}

pub fn router(state: Arc<ApiState>) -> Router {
    Api::<mttx_api::V1>::new()
        .group(handlers_tenants::tenants(Arc::clone(&state)))
        .group(handlers_secrets::secrets(Arc::clone(&state)))
        .group(handlers_deployments::deployments(Arc::clone(&state)))
        .group(handlers_domains::domains(Arc::clone(&state)))
        .group(android_admin::devices(Arc::clone(&state)))
        .group(handlers_audit::audit(Arc::clone(&state)))
        .group(handlers_auth::auth(Arc::clone(&state)))
        .group(apple_admin::apple(Arc::clone(&state)))
        .into_router()
        .with(system::health(state))
}

/// Checks that every non-public endpoint names an access middleware, and that
/// tenant-scoped endpoints take the `:tenant` path parameter. The API's
/// access policy already rejects endpoints without a middleware at compile time.
pub fn validate_access_control(router: &Router) -> Result<(), String> {
    for endpoint in router.endpoints() {
        let middleware: Vec<&str> = endpoint.middleware().collect();
        let is_public = middleware.iter().any(|name| name.ends_with("::Public"));
        let is_tenant_scoped = middleware
            .iter()
            .any(|name| name.contains("::InTenant") || name.contains("::InDeletedTenant"));
        if !is_public
            && !is_tenant_scoped
            && !middleware.iter().any(|name| name.ends_with("::Session"))
        {
            return Err(format!(
                "endpoint {:?} {} names no access middleware",
                endpoint.method(),
                endpoint.path()
            ));
        }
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
