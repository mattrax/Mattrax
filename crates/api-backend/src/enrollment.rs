//! The tenant's enrollment URL: its settings and rotation for administrators, and what the URL
//! offers to anyone who opens it (part 05, "Entry points").

use std::sync::Arc;

use mttx_api::access::DevicesManage;
use mttx_api::{
    ApprovalTenant, Enrollment, EnrollmentInfo, EnrollmentPath, Enrollments, GET_ENROLLMENT,
    GET_ENROLLMENT_SETTINGS, ROTATE_ENROLLMENT_TOKEN,
};
use mttx_domain::TenantId;
use ruse::{Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::{PublicLayer, TenantPermissionLayer, not_found, tenant_not_found};
use crate::handlers_tenants::enrollment_token;
use crate::http_util::OrInternal as _;
use crate::sso;
use crate::state::ApiState;

pub fn admin_enrollment(state: Arc<ApiState>) -> Group<Enrollments> {
    Group::<Enrollments>::new()
        .annotate(OpenAPI::Description("Enrollment URLs for devices."))
        .with(enrollment_info(Arc::clone(&state)))
        .with(get_enrollment_settings(Arc::clone(&state)))
        .with(rotate_token(state))
}

fn enrollment_url(state: &ApiState, token: &str) -> String {
    format!("{}/enroll/{token}", state.base_url().trim_end_matches('/'))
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

fn get_enrollment_settings(state: Arc<ApiState>) -> Handled<Enrollments> {
    let layer = TenantPermissionLayer::<DevicesManage>::new(&state);
    GET_ENROLLMENT_SETTINGS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = &req.path.tenant;
            let token = state
                .depot
                .tenant_enrollment_token(tenant)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            let (android, apple) = enabled_platforms(&state, tenant).await?;
            Ok(Responses::new(Enrollment {
                url: enrollment_url(&state, &token),
                android,
                apple,
            }))
        }
    })
}

fn rotate_token(state: Arc<ApiState>) -> Handled<Enrollments> {
    let layer = TenantPermissionLayer::<DevicesManage>::new(&state);
    ROTATE_ENROLLMENT_TOKEN.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let token = enrollment_token(&state);
            if !state
                .depot
                .tenant_enrollment_token_rotate(&tenant, &token)
                .await
                .or_internal()?
            {
                return Err(tenant_not_found());
            }
            let (android, apple) = enabled_platforms(&state, &tenant).await?;
            Ok(Responses::new(Enrollment {
                url: enrollment_url(&state, &token),
                android,
                apple,
            }))
        }
    })
}

/// What an enrollment URL offers. Public, so the page can show the choices
/// before anyone signs in.
pub fn enrollment_info(state: Arc<ApiState>) -> Handled<Enrollments> {
    GET_ENROLLMENT.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let EnrollmentPath { token } = req.path;
            let record = state
                .depot
                .tenant_get_by_enrollment_token(&token)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    not_found("enrollment-not-found", "no tenant enrolls with this token")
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
