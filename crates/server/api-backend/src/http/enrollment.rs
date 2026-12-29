//! Enrollment options for a tenant, and the tenant lookup every enrollment
//! entry point shares.

use mttx_authz::Authority;
use std::sync::Arc;

use mttx_api::access::Enroll;
use mttx_api::{GET_TENANT_ENROLLMENT, TenantEnrollment, TenantPath, Tenants};
use mttx_domain::{Tenant, TenantId};
use ruse::{Errors, Handled, Responses};

use crate::http::sign_in::auth::TenantLayer;
use crate::http_util::OrInternal as _;
use crate::state::ApiState;

/// The active tenant an enrollment URL names. A value that isn't a tenant ID,
/// or names a deleted tenant, names no tenant.
pub(crate) async fn enrollment_tenant(
    state: &ApiState,
    tenant: &str,
) -> Result<Option<Tenant>, mttx_depot::Error> {
    let Ok(id) = TenantId::parse(tenant) else {
        return Ok(None);
    };
    state.store.depot.tenant_get(&id).await
}

/// Whether Android and Apple enrollment are enabled in the tenant's active deployment.
async fn enabled_platforms<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<(bool, bool), Errors<L>> {
    let Some((config, _)) = state
        .env()
        .active_config_and_version(tenant)
        .await
        .or_internal()?
    else {
        return Ok((false, false));
    };
    let android = config
        .config
        .tenant
        .android
        .as_ref()
        .and_then(|android| android.enrollment.as_ref())
        .is_some();
    let apple = config
        .config
        .tenant
        .apple
        .as_ref()
        .and_then(|apple| apple.enrollment.as_ref())
        .is_some();
    Ok((android, apple))
}

/// The platforms enrollment is enabled on, and the Android key pin, for a
/// caller who may enroll devices in the tenant.
pub fn tenant_enrollment(state: Arc<ApiState>, authority: Authority) -> Handled<Tenants> {
    let layer = TenantLayer::<Enroll>::new(&state, &authority);
    GET_TENANT_ENROLLMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let TenantPath { tenant } = &req.path;
            let (android, apple) = enabled_platforms(&state, tenant).await?;
            let android_key_pin = if android {
                let key = state.secrets.management_key.info().await.or_internal()?;
                Some(
                    android_dm_protocol::envelope::spki_pin_b64(&key.public_key_spki_b64)
                        .or_internal()?,
                )
            } else {
                None
            };
            Ok(Responses::new(TenantEnrollment {
                android,
                android_key_pin,
                apple,
            }))
        }
    })
}
