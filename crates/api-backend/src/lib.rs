//! Implementations of the Mattrax HTTP API.

use std::sync::Arc;

use android::android_admin;
use apple::apple_admin;
use http::{
    handlers_audit, handlers_auth, handlers_deployments, handlers_domains, handlers_secrets,
    handlers_tenants, system,
};
use ruse::{Api, Router};

/// Installs the ring rustls crypto provider for reqwest and SMTP TLS clients.
#[allow(deprecated)]
pub fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub mod android;
pub mod app;
pub mod apple;
pub mod cloud;
pub mod deploy;
pub mod http;
mod http_util;
pub mod identity;
pub mod jobs;
pub mod net;
pub mod state;
pub mod util;
pub mod windows;

pub use app::{app_router, validate_app_access};
pub use state::ApiState;
pub use util::crypto::SecretCrypto;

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
