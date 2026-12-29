//! The branding a tenant's sign-in and enrollment pages show: its name, icon
//! and support contact, read from the active deployment.

use mttx_api::{TenantBranding, TenantSupport};
use mttx_domain::{Sha256, Tenant, TenantId};
use ruse::Errors;

use crate::http::handlers::handlers_files::{download_url, missing_hashes};
use crate::http_util::OrInternal as _;
use crate::state::ApiState;

/// The tenant's branding from its active deployment. A piece the deployment
/// doesn't set, that its secrets can't resolve, or that storage can't serve is
/// left out, so public pages still load.
pub async fn tenant_branding<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &Tenant,
) -> Result<TenantBranding, Errors<L>> {
    let Some((config, _)) = state
        .env()
        .active_config_and_version(&tenant.id)
        .await
        .or_internal()?
    else {
        return Ok(TenantBranding {
            name: tenant.name.clone(),
            icon_url: None,
            support: None,
        });
    };
    let settings = &config.config.tenant;
    let icon_url = match &settings.icon {
        Some(icon) => icon_url(state, &tenant.id, &icon.file.sha256).await,
        None => None,
    };
    let support = settings.support.as_ref().and_then(|support| {
        Some(TenantSupport {
            name: crate::identity::providers::resolve_text(&support.name, &config.secrets).ok()?,
            email: crate::identity::providers::resolve_text(&support.email, &config.secrets)
                .ok()?,
        })
    });
    Ok(TenantBranding {
        name: tenant.name.clone(),
        icon_url,
        support,
    })
}

/// A download URL for the tenant's icon, or `None` when storage doesn't hold
/// the file or can't link to it.
async fn icon_url(state: &ApiState, tenant: &TenantId, sha256: &Sha256) -> Option<String> {
    let missing = match missing_hashes(state, tenant, std::slice::from_ref(sha256)).await {
        Ok(missing) => missing,
        Err(error) => {
            tracing::warn!(%tenant, %error, "branding: could not check the tenant icon");
            return None;
        }
    };
    if !missing.is_empty() {
        return None;
    }
    match download_url(state, tenant, sha256).await {
        Ok(target) => Some(target.url),
        Err(error) => {
            tracing::warn!(%tenant, %error, "branding: could not link the tenant icon");
            None
        }
    }
}
