//! The tenant's enrollment URL, `/enroll/<tenant id>`: what the URL offers to
//! anyone who opens it (part 05, "Entry points"), and the tenant lookup every
//! enrollment entry point shares.

use std::sync::Arc;

use mttx_api::{ApprovalTenant, EnrollmentInfo, Enrollments, GET_ENROLLMENT, TenantPath};
use mttx_domain::{Tenant, TenantId};
use ruse::{Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::{PublicLayer, not_found};
use crate::http_util::OrInternal as _;
use crate::sso;
use crate::state::ApiState;

pub fn enrollments(state: Arc<ApiState>) -> Group<Enrollments> {
    Group::<Enrollments>::new()
        .annotate(OpenAPI::Description("Enrollment URLs for devices."))
        .with(enrollment_info(state))
}

/// The active tenant an enrollment URL names. A value that isn't a tenant ID,
/// or names a deleted tenant, names no tenant.
pub(crate) async fn enrollment_tenant(
    state: &ApiState,
    tenant: &str,
) -> Result<Option<Tenant>, mttx_depot::Error> {
    let Ok(id) = TenantId::parse(tenant) else {
        return Ok(None);
    };
    state.depot.tenant_get(&id).await
}

/// Whether Android and Apple enrollment are enabled in the tenant's active deployment.
async fn enabled_platforms<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<(bool, bool), ruse::Errors<L>> {
    let Some((config, _)) = state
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

/// What an enrollment URL offers. Public, so the page can show the choices
/// before anyone signs in.
pub fn enrollment_info(state: Arc<ApiState>) -> Handled<Enrollments> {
    GET_ENROLLMENT.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let TenantPath { tenant } = req.path;
            let record = state
                .depot
                .tenant_get(&tenant)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    not_found("enrollment-not-found", "no tenant enrolls with this URL")
                })?;
            let context = state.tenant_context(&record.id, false).await?;
            let providers = sso::sign_in_providers(&state, Some(&context)).providers;
            let (android, apple) = enabled_platforms(&state, &record.id).await?;
            let android_key_pin = if android {
                let key = state.management_key.info().await.or_internal()?;
                Some(
                    android_dm_protocol::envelope::spki_pin_b64(&key.public_key_spki_b64)
                        .or_internal()?,
                )
            } else {
                None
            };
            Ok(Responses::new(EnrollmentInfo {
                tenant: ApprovalTenant {
                    id: record.id.clone(),
                    name: record.name.clone(),
                },
                providers,
                android,
                android_key_pin,
                apple,
            }))
        }
    })
}
