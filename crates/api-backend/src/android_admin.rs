//! Admin API handlers for Android devices and enrollment.

use std::collections::BTreeMap;
use std::sync::Arc;

use android_dm_declarations::DeclarationState;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{DeviceId, DiscoveryDocument, EnrollmentSessionId};
use mttx_api::{
    CANCEL_DEVICE_UNENROLL, CREATE_ANDROID_ENROLLMENT, DeclarationReport, DeviceDetail,
    DeviceFactsReport, DeviceList, DeviceMode, DeviceStatus, DeviceSummary, DevicesManage,
    DevicesRead, Enrollment, EnrollmentTokenCreated, EnrollmentsCreate, GET_DEVICE, LIST_DEVICES,
    QUEUE_DEVICE_UNENROLL, SET_DEVICE_USER_UNENROLL,
};
use mttx_depot::{
    AppleDeviceFilter, AppleDeviceRecord, AppleDeviceState, DeviceFilter, DeviceRecord,
    DeviceState, NewAppleCommand, NewEnrollmentToken, UnenrollCancelOutcome, UnenrollQueueOutcome,
};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{TenantScopeLayer, internal, percent_encode, problem, tenant_not_found};
use crate::state::ApiState;

pub fn devices(state: Arc<ApiState>) -> Group<Devices> {
    Group::<Devices>::new()
        .annotate(OpenAPI::Description(
            "View managed devices and unenroll them.",
        ))
        .with(list_devices(Arc::clone(&state)))
        .with(get_device(Arc::clone(&state)))
        .with(queue_unenroll(Arc::clone(&state)))
        .with(cancel_unenroll(Arc::clone(&state)))
        .with(set_user_unenroll(state))
}

use mttx_api::Devices;

pub fn enrollment(state: Arc<ApiState>) -> Group<Enrollment> {
    Group::<Enrollment>::new()
        .annotate(OpenAPI::Description("Enroll devices into a tenant."))
        .with(create_enrollment(Arc::clone(&state)))
        .with(crate::apple_admin::create_apple_enrollment(state))
}

pub fn mode_to_wire(mode: ManagementMode) -> DeviceMode {
    match mode {
        ManagementMode::DeviceOwner => DeviceMode::DeviceOwner,
        ManagementMode::WorkProfile => DeviceMode::WorkProfile,
    }
}

pub fn mode_from_wire(mode: DeviceMode) -> ManagementMode {
    match mode {
        DeviceMode::DeviceOwner => ManagementMode::DeviceOwner,
        DeviceMode::WorkProfile => ManagementMode::WorkProfile,
    }
}

fn state_to_wire(state: DeviceState) -> DeviceStatus {
    match state {
        DeviceState::Enrolled => DeviceStatus::Enrolled,
        DeviceState::Unenrolling => DeviceStatus::Unenrolling,
        DeviceState::Unenrolled => DeviceStatus::Unenrolled,
        DeviceState::UnenrollUnconfirmed => DeviceStatus::UnenrollUnconfirmed,
        DeviceState::Revoked => DeviceStatus::Revoked,
    }
}

fn state_from_wire(state: DeviceStatus) -> DeviceState {
    match state {
        DeviceStatus::Enrolling => DeviceState::Enrolled,
        DeviceStatus::Enrolled => DeviceState::Enrolled,
        DeviceStatus::Unenrolling => DeviceState::Unenrolling,
        DeviceStatus::Unenrolled => DeviceState::Unenrolled,
        DeviceStatus::UnenrollUnconfirmed => DeviceState::UnenrollUnconfirmed,
        DeviceStatus::Revoked => DeviceState::Revoked,
    }
}

fn declaration_reports(device: &DeviceRecord) -> Vec<DeclarationReport> {
    device
        .statuses
        .iter()
        .map(|status| {
            let (state, error) = match &status.state {
                DeclarationState::Inactive => ("inactive".to_owned(), None),
                DeclarationState::Active => ("active".to_owned(), None),
                DeclarationState::Applied => ("applied".to_owned(), None),
                DeclarationState::Failed { code } => ("failed".to_owned(), Some(code.clone())),
                DeclarationState::Unsupported { reason } => {
                    ("unsupported".to_owned(), Some(reason.clone()))
                }
                DeclarationState::Released => ("released".to_owned(), None),
            };
            DeclarationReport {
                id: status.id.to_string(),
                token: status.token.as_hex().to_owned(),
                state,
                error,
            }
        })
        .collect()
}

fn pending_commands(device: &DeviceRecord) -> Vec<String> {
    match (
        &device.unenroll_command_id,
        device.unenroll_completed_at,
        device.unenroll_cancelled_at,
    ) {
        (Some(id), None, None) => vec![id.to_string()],
        _ => Vec::new(),
    }
}

fn converged(device: &DeviceRecord, desired_manifest: Option<&mttx_domain::Sha256>) -> bool {
    let manifest_ok = match (desired_manifest, device.manifest_token.as_ref()) {
        (Some(desired), Some(reported)) => desired == reported,
        (None, _) => true,
        (Some(_), None) => false,
    };
    let statuses_ok = device.statuses.iter().all(|status| {
        !matches!(
            status.state,
            DeclarationState::Failed { .. } | DeclarationState::Unsupported { .. }
        )
    });
    manifest_ok && statuses_ok
}

fn summary(device: &DeviceRecord, desired_manifest: Option<&mttx_domain::Sha256>) -> DeviceSummary {
    DeviceSummary {
        id: device.id.to_string(),
        platform: mttx_api::DevicePlatform::Android,
        mode: Some(mode_to_wire(device.mode)),
        state: state_to_wire(device.state),
        enrolled_at: device.enrolled_at,
        last_check_in_at: device.last_check_in_at,
        manifest_token: device.manifest_token.clone(),
        desired_manifest_token: desired_manifest.cloned(),
        converged: converged(device, desired_manifest),
        user_unenroll_allowed: device.user_unenroll_allowed,
        pending_commands: pending_commands(device),
        unenroll_requested_at: device.unenroll_requested_at,
        unenroll_factory_reset: device.unenroll_factory_reset,
        unenroll_delivered_at: device.unenroll_delivered_at,
        unenroll_acknowledged_at: device.unenroll_acknowledged_at,
        unenroll_completed_at: device.unenroll_completed_at,
        last_error: device.last_error.clone(),
        name: None,
        udid: None,
        serial_number: None,
        model: None,
        push_topic: None,
    }
}

fn detail(
    device: &DeviceRecord,
    desired_manifest: Option<&mttx_domain::Sha256>,
    certificate: Option<mttx_depot::IssuedCertificateRecord>,
) -> DeviceDetail {
    let facts = DeviceFactsReport {
        os: Some("android".to_owned()),
        os_version: device.facts.os_version.clone(),
        sdk_int: device.facts.sdk_int,
        management_mode: device
            .facts
            .management_mode
            .map(|mode| mode.as_str().to_owned()),
        capabilities: device.facts.capabilities.iter().cloned().collect(),
        model: None,
        serial_number: None,
        udid: None,
    };
    let certificate = certificate.map(|cert| mttx_api::DeviceCertificateInfo {
        certificate_id: cert.id.to_string(),
        serial: cert.serial,
        issued_at: cert.issued_at,
        expires_at: cert.expires_at,
        revoked_at: cert.revoked_at,
        retired_at: cert.retired_at,
        pending_certificate_id: device
            .pending_certificate_id
            .as_ref()
            .map(ToString::to_string),
    });
    DeviceDetail {
        summary: summary(device, desired_manifest),
        facts,
        declarations: declaration_reports(device),
        certificate,
        approved_by: device.approved_by.clone(),
    }
}

async fn desired_manifest_token<L>(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
) -> Result<Option<mttx_domain::Sha256>, ruse::Errors<L>> {
    let Some(tenant_record) = state.depot.tenant_get(tenant).await.map_err(internal)? else {
        return Ok(None);
    };
    let Some(version) = tenant_record.active_deployment else {
        return Ok(None);
    };
    state
        .depot
        .deployment_manifest_get(tenant, version)
        .await
        .map_err(internal)
}

async fn load_detail<L>(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    device: &DeviceRecord,
) -> Result<DeviceDetail, ruse::Errors<L>> {
    let desired = desired_manifest_token(state, tenant).await?;
    let certificate = match &device.current_certificate_id {
        Some(id) => state
            .depot
            .certificate_get(tenant, id)
            .await
            .map_err(internal)?,
        None => None,
    };
    Ok(detail(device, desired.as_ref(), certificate))
}

fn apple_state_to_wire(state: AppleDeviceState) -> DeviceStatus {
    match state {
        AppleDeviceState::Enrolling => DeviceStatus::Enrolling,
        AppleDeviceState::Enrolled => DeviceStatus::Enrolled,
        AppleDeviceState::Unenrolling => DeviceStatus::Unenrolling,
        AppleDeviceState::Unenrolled => DeviceStatus::Unenrolled,
        AppleDeviceState::Revoked => DeviceStatus::Revoked,
    }
}

fn apple_state_from_wire(state: DeviceStatus) -> Option<AppleDeviceState> {
    match state {
        DeviceStatus::Enrolling => Some(AppleDeviceState::Enrolling),
        DeviceStatus::Enrolled => Some(AppleDeviceState::Enrolled),
        DeviceStatus::Unenrolling => Some(AppleDeviceState::Unenrolling),
        DeviceStatus::Unenrolled | DeviceStatus::UnenrollUnconfirmed => {
            Some(AppleDeviceState::Unenrolled)
        }
        DeviceStatus::Revoked => Some(AppleDeviceState::Revoked),
    }
}

fn apple_summary(device: &AppleDeviceRecord) -> DeviceSummary {
    DeviceSummary {
        id: device.id.clone(),
        platform: mttx_api::DevicePlatform::Apple,
        mode: None,
        state: apple_state_to_wire(device.state),
        enrolled_at: device.enrolled_at.unwrap_or(device.created_at),
        last_check_in_at: device.last_check_in_at,
        manifest_token: device.manifest_token.clone(),
        desired_manifest_token: None,
        converged: device.manifest_token.is_some(),
        user_unenroll_allowed: false,
        pending_commands: Vec::new(),
        unenroll_requested_at: None,
        unenroll_factory_reset: false,
        unenroll_delivered_at: None,
        unenroll_acknowledged_at: None,
        unenroll_completed_at: device.unenrolled_at,
        last_error: None,
        name: device.device_name.clone(),
        udid: Some(device.udid.clone()),
        serial_number: device.serial_number.clone(),
        model: device.model.clone(),
        push_topic: device.topic.clone(),
    }
}

async fn load_apple_detail<L>(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    device: &AppleDeviceRecord,
) -> Result<DeviceDetail, ruse::Errors<L>> {
    let commands = state
        .depot
        .apple_command_list(tenant, &device.id)
        .await
        .map_err(internal)?;
    let mut summary = apple_summary(device);
    summary.pending_commands = commands
        .iter()
        .filter(|command| command.acknowledged_at.is_none())
        .map(|command| command.id.clone())
        .collect();
    let certificate = match &device.certificate_id {
        Some(id) => state
            .depot
            .apple_certificate_get(tenant, id)
            .await
            .map_err(internal)?
            .map(|cert| mttx_api::DeviceCertificateInfo {
                certificate_id: cert.id,
                serial: cert.serial,
                issued_at: cert.issued_at,
                expires_at: cert.expires_at,
                revoked_at: cert.revoked_at,
                retired_at: None,
                pending_certificate_id: None,
            }),
        None => None,
    };
    Ok(DeviceDetail {
        summary,
        facts: crate::apple_deploy::device_facts_report(device),
        declarations: Vec::new(),
        certificate,
        approved_by: None,
    })
}

fn list_devices(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesRead>::new(&state);
    LIST_DEVICES.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let query = req.query;
            let limit = query.limit.unwrap_or(20).clamp(1, 100);
            let cursor =
                match query.cursor.clone() {
                    Some(cursor) => Some(cursor.parse::<DeviceId>().map_err(|error| {
                        problem(StatusCode::BAD_REQUEST, "invalid-cursor", error)
                    })?),
                    None => None,
                };
            if query.platform == Some(mttx_api::DevicePlatform::Apple) {
                let filter = AppleDeviceFilter {
                    state: query.state.and_then(apple_state_from_wire),
                    search: query.search.clone(),
                    limit,
                    cursor: query.cursor.clone(),
                };
                let page = state
                    .depot
                    .apple_device_list(&tenant, filter)
                    .await
                    .map_err(internal)?;
                let items = page.items.iter().map(apple_summary).collect();
                return Ok(Responses::new(DeviceList {
                    items,
                    next_cursor: page.next_cursor,
                }));
            }
            let filter = DeviceFilter {
                mode: query.mode.map(mode_from_wire),
                state: query.state.map(state_from_wire),
                search: query.search.clone(),
                limit,
                cursor: cursor.clone(),
            };
            let page = state
                .depot
                .device_list(&tenant, filter)
                .await
                .map_err(internal)?;
            let desired = desired_manifest_token(&state, &tenant).await?;
            let mut items: Vec<DeviceSummary> = page
                .items
                .iter()
                .map(|device| summary(device, desired.as_ref()))
                .collect();
            let mut next_cursor = page.next_cursor.map(|id| id.to_string());
            if query.platform.is_none() {
                let apple_filter = AppleDeviceFilter {
                    state: query.state.and_then(apple_state_from_wire),
                    search: query.search.clone(),
                    limit,
                    cursor: query.cursor.clone(),
                };
                let apple_page = state
                    .depot
                    .apple_device_list(&tenant, apple_filter)
                    .await
                    .map_err(internal)?;
                items.extend(apple_page.items.iter().map(apple_summary));
                items.sort_by(|a, b| a.id.cmp(&b.id));
                if items.len() > limit as usize {
                    items.truncate(limit as usize);
                    next_cursor = items.last().map(|device| device.id.clone());
                } else if apple_page.next_cursor.is_some() && next_cursor.is_none() {
                    next_cursor = items.last().map(|device| device.id.clone());
                }
            }
            Ok(Responses::new(DeviceList { items, next_cursor }))
        }
    })
}

fn get_device(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesRead>::new(&state);
    GET_DEVICE.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let id = DeviceId::new(&req.path.device);
            if let Some(device) = state
                .depot
                .device_get(&tenant, &id)
                .await
                .map_err(internal)?
            {
                return Ok(Responses::new(load_detail(&state, &tenant, &device).await?));
            }
            let Some(apple) = state
                .depot
                .apple_device_get(&tenant, req.path.device.as_str())
                .await
                .map_err(internal)?
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "device-not-found",
                    "device not found",
                ));
            };
            Ok(Responses::new(
                load_apple_detail(&state, &tenant, &apple).await?,
            ))
        }
    })
}

fn queue_unenroll(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesManage>::new(&state);
    QUEUE_DEVICE_UNENROLL.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let id = DeviceId::new(&req.path.device);
            let factory_reset = req.payload.factory_reset.unwrap_or(false);
            let now = state.now();
            match state
                .depot
                .device_queue_unenroll(&tenant, &id, factory_reset, now)
                .await
                .map_err(internal)?
            {
                UnenrollQueueOutcome::Queued(device)
                | UnenrollQueueOutcome::AlreadyQueued(device) => {
                    Ok(Responses::new(load_detail(&state, &tenant, &device).await?))
                }
                UnenrollQueueOutcome::NotFound => {
                    let Some(apple) = state
                        .depot
                        .apple_device_get(&tenant, req.path.device.as_str())
                        .await
                        .map_err(internal)?
                    else {
                        return Err(problem(
                            StatusCode::NOT_FOUND,
                            "device-not-found",
                            "device not found",
                        ));
                    };
                    if !apple.state.is_active() {
                        return Err(problem(
                            StatusCode::CONFLICT,
                            "invalid-device-state",
                            "device cannot be unenrolled in its current state",
                        ));
                    }
                    state
                        .depot
                        .apple_command_queue(NewAppleCommand {
                            id: format!("acmd_{}", ulid::Ulid::new()),
                            tenant_id: tenant.clone(),
                            device_id: apple.id.clone(),
                            user_id: None,
                            command_type: "unenroll".to_owned(),
                            payload: "{}".to_owned(),
                            created_at: now,
                        })
                        .await
                        .map_err(internal)?;
                    let updated = match state
                        .depot
                        .apple_device_set_state(
                            &tenant,
                            &apple.id,
                            AppleDeviceState::Unenrolling,
                            now,
                        )
                        .await
                        .map_err(internal)?
                    {
                        mttx_depot::AppleDeviceStateUpdate::Updated(updated) => updated,
                        mttx_depot::AppleDeviceStateUpdate::NotFound => {
                            return Err(problem(
                                StatusCode::NOT_FOUND,
                                "device-not-found",
                                "device not found",
                            ));
                        }
                        mttx_depot::AppleDeviceStateUpdate::InvalidTransition(device) => {
                            return Err(problem(
                                StatusCode::CONFLICT,
                                "invalid-device-state",
                                format!(
                                    "device cannot be unenrolled from state '{}'",
                                    apple_state_to_wire(device.state).as_str()
                                ),
                            ));
                        }
                    };
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    let push_device = updated.clone();
                    tokio::spawn(async move {
                        crate::apple_push::push_device(&push_state, &push_tenant, &push_device)
                            .await;
                    });
                    Ok(Responses::new(
                        load_apple_detail(&state, &tenant, &updated).await?,
                    ))
                }
                UnenrollQueueOutcome::InvalidState(device) => {
                    let message = format!(
                        "device cannot be unenrolled from state '{}'",
                        state_to_wire(device.state).as_str()
                    );
                    Err(problem(
                        StatusCode::CONFLICT,
                        "invalid-device-state",
                        message,
                    ))
                }
            }
        }
    })
}

trait DeviceStatusStr {
    fn as_str(&self) -> &'static str;
}

impl DeviceStatusStr for DeviceStatus {
    fn as_str(&self) -> &'static str {
        match self {
            DeviceStatus::Enrolling => "enrolling",
            DeviceStatus::Enrolled => "enrolled",
            DeviceStatus::Unenrolling => "unenrolling",
            DeviceStatus::Unenrolled => "unenrolled",
            DeviceStatus::UnenrollUnconfirmed => "unenroll_unconfirmed",
            DeviceStatus::Revoked => "revoked",
        }
    }
}

fn cancel_unenroll(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesManage>::new(&state);
    CANCEL_DEVICE_UNENROLL.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let id = DeviceId::new(&req.path.device);
            match state
                .depot
                .device_cancel_unenroll(&tenant, &id, state.now())
                .await
                .map_err(internal)?
            {
                UnenrollCancelOutcome::Cancelled(device) => {
                    Ok(Responses::new(load_detail(&state, &tenant, &device).await?))
                }
                UnenrollCancelOutcome::NotFound => Err(problem(
                    StatusCode::NOT_FOUND,
                    "device-not-found",
                    "device not found",
                )),
                UnenrollCancelOutcome::InvalidState(device) => {
                    let message = if device.unenroll_delivered_at.is_some()
                        || device.unenroll_acknowledged_at.is_some()
                        || device.unenroll_completed_at.is_some()
                    {
                        "the unenroll command has already been delivered to the device".to_owned()
                    } else {
                        "there is no pending unenroll command for this device".to_owned()
                    };
                    Err(problem(
                        StatusCode::CONFLICT,
                        "unenroll-not-cancellable",
                        message,
                    ))
                }
            }
        }
    })
}

fn set_user_unenroll(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesManage>::new(&state);
    SET_DEVICE_USER_UNENROLL.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let id = DeviceId::new(&req.path.device);
            let allowed = req.payload.allowed;
            let Some(device) = state
                .depot
                .device_set_user_unenroll(&tenant, &id, allowed, state.now())
                .await
                .map_err(internal)?
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "device-not-found",
                    "device not found",
                ));
            };
            Ok(Responses::new(load_detail(&state, &tenant, &device).await?))
        }
    })
}

fn create_enrollment(state: Arc<ApiState>) -> Handled<Enrollment> {
    let layer = TenantScopeLayer::<EnrollmentsCreate>::new(&state);
    CREATE_ANDROID_ENROLLMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            if state
                .depot
                .tenant_get(&tenant)
                .await
                .map_err(internal)?
                .is_none()
            {
                return Err(tenant_not_found());
            }
            let mode = req
                .payload
                .mode
                .map(mode_from_wire)
                .unwrap_or(ManagementMode::DeviceOwner);
            let ttl_minutes = req
                .payload
                .expires_in_seconds
                .map(|seconds| i64::from(seconds).div_euclid(60).clamp(1, 1440))
                .unwrap_or(state.mdm.enrollment_ttl_minutes.clamp(1, 1440));
            let now = state.now();
            let expires_at = now.add_minutes(ttl_minutes);
            let token = format!("mtenr_{}", crate::crypto::generate_secret());
            let hash = crate::crypto::hash_secret(&token);
            state
                .depot
                .enrollment_token_create(NewEnrollmentToken {
                    token_sha256: hash,
                    tenant_id: tenant.clone(),
                    mode: Some(mode),
                    expires_at,
                    created_at: now,
                })
                .await
                .map_err(internal)?;
            let root = state.pki.ensure_root().await.map_err(internal)?;
            let server_url = state.mdm.server_url.clone();
            let mode_text = mode.as_str();
            let enroll_uri = format!(
                "mattrax://enroll?v=1&server={}&ca={}&token={}&mode={}",
                percent_encode(&server_url),
                percent_encode(&root.spki_pin),
                percent_encode(&token),
                mode_text,
            );
            let mut provisioning_extras = BTreeMap::new();
            provisioning_extras.insert("server".to_owned(), server_url.clone());
            provisioning_extras.insert("ca".to_owned(), root.spki_pin.clone());
            provisioning_extras.insert("token".to_owned(), token.clone());
            provisioning_extras.insert("mode".to_owned(), mode_text.to_owned());
            Ok(Responses::new(EnrollmentTokenCreated {
                token,
                expires_at,
                mode: Some(mode_to_wire(mode)),
                server_url,
                ca_pin: root.spki_pin,
                enroll_uri: enroll_uri.clone(),
                qr_payload: enroll_uri,
                provisioning_extras,
            }))
        }
    })
}

/// Build the discovery document for a tenant matching the requested domain.
pub async fn discovery_document_for(
    state: &ApiState,
    domain: &str,
) -> Result<DiscoveryDocument, ruse::Errors<()>> {
    let Some(domain) = crate::android_deploy::valid_discovery_domain(domain) else {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid-domain",
            "domain must be a valid host name",
        ));
    };
    let Some(tenant) = state
        .depot
        .tenant_find_by_domain(&domain)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "tenant-not-found",
            "no tenant is configured for this domain",
        ));
    };
    let root = state.pki.ensure_root().await.map_err(internal)?;
    Ok(DiscoveryDocument {
        tenant_id: tenant.id.clone(),
        tenant_name: tenant.name,
        domain,
        server_url: state.mdm.server_url.clone(),
        renewal_url: state.mdm.renewal_url.clone(),
        root_ca_pem: root.cert_pem,
        root_ca_spki_sha256: root.spki_pin,
        supported_modes: vec![ManagementMode::DeviceOwner, ManagementMode::WorkProfile],
        enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", state.mdm.server_url),
    })
}

/// Helper used by the management listener for enrollment completion responses.
pub fn server_urls(state: &ApiState) -> (String, String) {
    (state.mdm.server_url.clone(), state.mdm.renewal_url.clone())
}

pub fn parse_session_id(value: &str) -> Result<EnrollmentSessionId, String> {
    value.parse()
}
