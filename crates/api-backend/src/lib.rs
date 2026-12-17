//! Implementations of the Mattrax HTTP API.

use std::sync::Arc;

use ruse::Router;

pub mod android_admin;
pub mod android_pages;
pub mod android_deploy;
pub mod auth;
pub mod blob_token;
pub mod crypto;
pub mod handlers_auth;
pub mod handlers_deployments;
pub mod handlers_files;
pub mod handlers_secrets;
pub mod handlers_tenants;
pub mod login;
pub mod management;
pub mod mail;
pub mod oidc;
pub mod pki;
pub mod purge;
pub mod state;
pub mod worker;
pub mod system;

pub use crypto::SecretCrypto;
pub use state::ApiState;

/// Build the API router containing every resource group.
pub fn router(state: Arc<ApiState>) -> Router {
    Router::new()
        .group(handlers_auth::auth(Arc::clone(&state)))
        .group(handlers_tenants::tenants(Arc::clone(&state)))
        .group(handlers_secrets::secrets(Arc::clone(&state)))
        .group(handlers_files::files(Arc::clone(&state)))
        .group(handlers_deployments::deployments(Arc::clone(&state)))
        .group(android_admin::devices(Arc::clone(&state)))
        .group(android_admin::enrollment(Arc::clone(&state)))
        .group(android_pages::pages(Arc::clone(&state)))
        .group(system::system(state))
}
