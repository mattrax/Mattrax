//! Android enrollment (part 05, "Android"). The device starts an approval
//! for its key, the person approves it in a browser, and the device completes
//! it with a proof signed by the same key.

use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    DeviceId, DiscoveryDocument, EnrollmentCompleteRequest, EnrollmentCompleteResponse,
    EnrollmentSessionId, EnrollmentStartRequest, EnrollmentStartResponse, envelope,
};
use mttx_config_schema::AndroidEnrollmentMode;
use mttx_depot::{Android, Device, DeviceEnrollOutcome, DeviceState, NewDeviceEnrollment};
use mttx_domain::Identifier as _;

use super::*;
use crate::approvals::{self, AndroidDevice, GrantError};

fn conflict(code: &str, detail: impl Into<String>) -> Response<RespBody> {
    problem(StatusCode::CONFLICT, code, detail)
}

/// The management mode the tenant's active deployment enrolls Android devices
/// in, or why it doesn't enroll them.
async fn android_enrollment_mode(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
) -> Result<ManagementMode, Response<RespBody>> {
    let Some((config, _)) = state
        .active_config_and_version(tenant)
        .await
        .map_err(internal_error)?
    else {
        return Err(conflict(
            "android-enrollment-disabled",
            "the tenant has no active deployment",
        ));
    };
    let Some(enrollment) = config
        .config
        .tenant
        .android
        .as_ref()
        .and_then(|android| android.enrollment.as_ref())
    else {
        return Err(conflict(
            "android-enrollment-disabled",
            "Android enrollment is not enabled in the active deployment",
        ));
    };
    Ok(match enrollment.mode {
        AndroidEnrollmentMode::DeviceOwner => ManagementMode::DeviceOwner,
        AndroidEnrollmentMode::WorkProfile => ManagementMode::WorkProfile,
    })
}

/// `GET /.well-known/mattrax-android-enrollment?domain=` or `?token=`: the
/// tenant a work email domain or an enrollment URL's tenant ID enrolls into, with
/// the server key and the management mode the device must use.
pub(super) async fn discovery(state: &ApiState, query: &str) -> ApiResult {
    let mut domain = None;
    let mut token = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let slot = match key.as_ref() {
            "domain" => &mut domain,
            "token" => &mut token,
            _ => continue,
        };
        if slot.replace(value.into_owned()).is_some() {
            return Err(bad_request(
                "duplicate-parameter",
                format!("the {key} query parameter is repeated"),
            ));
        }
    }
    let not_found = || {
        problem(
            StatusCode::NOT_FOUND,
            "tenant-not-found",
            "no tenant enrolls with this domain or token",
        )
    };
    let (tenant, domain) = match (domain, token) {
        (Some(domain), None) => {
            let domain = crate::android_deploy::valid_discovery_domain(&domain)
                .ok_or_else(|| bad_request("invalid-domain", "domain must be a valid host name"))?;
            let tenant = state
                .depot
                .tenant_find_by_domain(&domain)
                .await
                .map_err(internal_error)?
                .ok_or_else(not_found)?;
            (tenant, Some(domain))
        }
        (None, Some(token)) => {
            let tenant = crate::enrollment::enrollment_tenant(state, &token)
                .await
                .map_err(internal_error)?
                .ok_or_else(not_found)?;
            let domain = tenant.domain.clone();
            (tenant, domain)
        }
        _ => {
            return Err(bad_request(
                "discovery-target",
                "send exactly one of the domain or token query parameters",
            ));
        }
    };
    let mode = android_enrollment_mode(state, &tenant.id).await?;
    let key = state.management_key.info().await.map_err(internal_error)?;
    let server_url = state.base_url().trim_end_matches('/').to_owned();
    Ok(ok(&DiscoveryDocument {
        tenant_id: tenant.id,
        tenant_name: tenant.name,
        domain,
        enrollment_session_url: format!("{server_url}{MDM_PREFIX}/enroll/sessions"),
        server_url,
        server_key_id: key.key_id,
        server_public_key_spki_b64: key.public_key_spki_b64,
        supported_modes: vec![mode],
    }))
}

pub(super) async fn enroll_start(state: &ApiState, body: &[u8]) -> ApiResult {
    let request: EnrollmentStartRequest = serde_json::from_slice(body)
        .map_err(|error| bad_request("invalid-request", error.to_string()))?;
    let email = request.email.as_ref().map(|email| email.as_str());
    let transcript = envelope::enrollment_start_transcript(
        request.mode,
        &request.device_public_key_spki_b64,
        &request.device,
        request.token.as_deref(),
        email,
    );
    let signature = pem_b64::decode(&request.proof).map_err(|_| {
        unauthorized(
            "proof-invalid",
            "the enrollment request isn't signed by the device key",
        )
    })?;
    envelope::verify_signature(&request.device_public_key_spki_b64, &transcript, &signature)
        .map_err(|_| {
            unauthorized(
                "proof-invalid",
                "the enrollment request isn't signed by the device key",
            )
        })?;

    let tenant = match (&request.token, email) {
        (Some(token), None) => crate::enrollment::enrollment_tenant(state, token).await,
        (None, Some(email)) => {
            let domain = email
                .rsplit_once('@')
                .map(|(_, domain)| domain)
                .unwrap_or_default();
            state.depot.tenant_find_by_domain(domain).await
        }
        _ => {
            return Err(bad_request(
                "enrollment-target",
                "send exactly one of token or email",
            ));
        }
    }
    .map_err(internal_error)?
    .ok_or_else(|| {
        problem(
            StatusCode::NOT_FOUND,
            "enrollment-not-found",
            "no tenant enrolls with this token or email",
        )
    })?;

    let mode = android_enrollment_mode(state, &tenant.id).await?;
    if mode != request.mode {
        return Err(conflict(
            "enrollment-mode-mismatch",
            "the device asked for a different management mode than the tenant configures",
        ));
    }

    let device = AndroidDevice {
        device_public_key_spki: request.device_public_key_spki_b64.clone(),
        model: request.device.model.clone(),
        os: request.device.os.clone(),
        mode,
    };
    let started = approvals::create_android(state, &tenant.id, device)
        .await
        .map_err(|_| internal_error("could not record the enrollment approval"))?;
    let key = state.management_key.info().await.map_err(internal_error)?;
    Ok(ok(&EnrollmentStartResponse {
        session_id: EnrollmentSessionId::new(started.id.clone()),
        tenant_id: tenant.id.clone(),
        user_code: started.user_code,
        authorization_url: format!(
            "{}/approvals/{}",
            state.base_url().trim_end_matches('/'),
            started.id
        ),
        expires_at: started.expires_at,
        server_key_id: key.key_id,
        server_public_key_spki_b64: key.public_key_spki_b64,
    }))
}

fn enrolled_android(device: &Device) -> Result<&Android, String> {
    device
        .android()
        .ok_or_else(|| "the device is not an Android device".to_owned())
}

pub(super) async fn enroll_complete(state: &ApiState, raw_id: &str, body: &[u8]) -> ApiResult {
    let request: EnrollmentCompleteRequest = serde_json::from_slice(body)
        .map_err(|error| bad_request("invalid-request", error.to_string()))?;
    let device_key = envelope::verify_enrollment_proof(&request.proof, raw_id).map_err(|_| {
        unauthorized(
            "proof-invalid",
            "the completion isn't signed by the device key for this enrollment",
        )
    })?;
    let tenant = state
        .depot
        .tenant_get(&request.tenant_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| problem(StatusCode::NOT_FOUND, "tenant-not-found", "no such tenant"))?;
    let key = state.management_key.info().await.map_err(internal_error)?;
    let response = |device: &Device, android: &Android| EnrollmentCompleteResponse {
        device_id: device.id.clone(),
        tenant_id: device.tenant_id.clone(),
        mode: android.mode,
        server_url: state.base_url().to_owned(),
        server_key_id: key.key_id.clone(),
        server_public_key_spki_b64: key.public_key_spki_b64.clone(),
        enrolled_at: device.enrolled_at,
    };

    if let Some(existing) = state
        .depot
        .device_by_key(&tenant.id, &device_key)
        .await
        .map_err(internal_error)?
    {
        if let Some(android) = existing.android()
            && existing.state == DeviceState::Enrolled
            && android.approval_id == raw_id
        {
            return Ok(ok(&response(&existing, android)));
        }
        return Err(conflict(
            "device-retired",
            "this device key was enrolled before and can't enroll again",
        ));
    }

    let grant = match approvals::android_grant(state, raw_id, &tenant.id, &device_key).await {
        Ok(grant) => grant,
        Err(GrantError::Pending) => {
            return Err(conflict(
                "approval-pending",
                "the enrollment hasn't been approved yet",
            ));
        }
        Err(GrantError::Gone) => {
            return Err(problem(
                StatusCode::GONE,
                "approval-gone",
                "the enrollment approval has expired or was denied",
            ));
        }
        Err(GrantError::WrongTenant) => {
            return Err(forbidden(
                "wrong-tenant",
                "the enrollment is for another tenant",
            ));
        }
        Err(GrantError::WrongKey) => {
            return Err(forbidden(
                "wrong-key",
                "the enrollment is for another device key",
            ));
        }
        Err(GrantError::Failed(detail)) => return Err(internal_error(detail)),
    };
    let max_devices = state
        .active_config_and_version(&tenant.id)
        .await
        .map_err(internal_error)?
        .and_then(|(config, _)| config.config.tenant.max_devices);
    let max_devices = crate::services::device_limit(state, &tenant.id, max_devices)
        .await
        .map_err(internal_error)?;

    let outcome = state
        .depot
        .device_enroll(NewDeviceEnrollment {
            tenant_id: tenant.id.clone(),
            device_id: DeviceId::generate(&*state.clock, &*state.entropy),
            mode: grant.mode,
            device_public_key_spki: device_key,
            approval_id: raw_id.to_owned(),
            enrolled_user: grant.enrolled_user,
            max_devices,
            now: state.now(),
        })
        .await
        .map_err(internal_error)?;
    match outcome {
        DeviceEnrollOutcome::Enrolled(device) => {
            crate::services::enrolled(state, &tenant.id).await;
            let android = enrolled_android(&device).map_err(internal_error)?;
            Ok(ok(&response(&device, android)))
        }
        DeviceEnrollOutcome::Existing(device) => {
            let android = enrolled_android(&device).map_err(internal_error)?;
            Ok(ok(&response(&device, android)))
        }
        DeviceEnrollOutcome::Retired(_) => Err(conflict(
            "device-retired",
            "this device key was enrolled before and can't enroll again",
        )),
        DeviceEnrollOutcome::LimitReached => Err(conflict(
            "device-limit-reached",
            "the tenant has reached its device limit",
        )),
    }
}
