//! Admin API handlers for Android devices.

use std::sync::Arc;

use android_dm_declarations::DeclarationState as EngineDeclarationState;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{DeviceId, DiscoveryDocument, EnrollmentSessionId};
use mttx_api::{
    CANCEL_DEVICE_ACTION, CREATE_DEVICE_ACTION, DeclarationReport, DeclarationState, DeviceAction,
    DeviceActionType, DeviceDetail, DeviceFactsReport, DeviceList, DeviceMode, DeviceStatus,
    DeviceSummary, DevicesManage, DevicesRead, GET_DEVICE, LIST_DEVICES,
};
use mttx_depot::{
    AppleCommandRecord, AppleDeviceFilter, AppleDeviceRecord, AppleDeviceState, DeviceFilter,
    DeviceRecord, DeviceState, NewAppleCommand, UnenrollCancelOutcome, UnenrollQueueOutcome,
};
use mttx_domain::Timestamp;
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{TenantScopeLayer, internal, problem};
use crate::state::ApiState;

pub fn devices(state: Arc<ApiState>) -> Group<Devices> {
    Group::<Devices>::new()
        .annotate(OpenAPI::Description(
            "View managed devices and create or cancel their actions.",
        ))
        .with(list_devices(Arc::clone(&state)))
        .with(get_device(Arc::clone(&state)))
        .with(create_action(Arc::clone(&state)))
        .with(cancel_action(state))
}

use mttx_api::Devices;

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

fn state_from_wire(state: DeviceStatus) -> Option<DeviceState> {
    match state {
        DeviceStatus::Enrolling => None,
        DeviceStatus::Enrolled => Some(DeviceState::Enrolled),
        DeviceStatus::Unenrolling => Some(DeviceState::Unenrolling),
        DeviceStatus::Unenrolled => Some(DeviceState::Unenrolled),
        DeviceStatus::UnenrollUnconfirmed => Some(DeviceState::UnenrollUnconfirmed),
        DeviceStatus::Revoked => Some(DeviceState::Revoked),
    }
}

fn declaration_reports(device: &DeviceRecord) -> Vec<DeclarationReport> {
    device
        .statuses
        .iter()
        .map(|status| {
            let (state, error) = match &status.state {
                EngineDeclarationState::Inactive => (DeclarationState::Inactive, None),
                EngineDeclarationState::Active => (DeclarationState::Active, None),
                EngineDeclarationState::Applied => (DeclarationState::Applied, None),
                EngineDeclarationState::Failed { code } => {
                    (DeclarationState::Failed, Some(code.clone()))
                }
                EngineDeclarationState::Unsupported { reason } => {
                    (DeclarationState::Unsupported, Some(reason.clone()))
                }
                EngineDeclarationState::Released => (DeclarationState::Released, None),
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

fn android_actions(device: &DeviceRecord) -> Vec<DeviceAction> {
    let first_timestamp = device
        .unenroll_requested_at
        .or(device.unenroll_delivered_at)
        .or(device.unenroll_acknowledged_at)
        .or(device.unenroll_completed_at)
        .or(device.unenroll_cancelled_at);
    if device.unenroll_command_id.is_none()
        && !device.unenroll_factory_reset
        && first_timestamp.is_none()
    {
        return Vec::new();
    }
    let id = match &device.unenroll_command_id {
        Some(id) => id.to_string(),
        None => match first_timestamp {
            Some(at) => format!("unenroll-{}", at.unix_timestamp()),
            None => "unenroll".to_owned(),
        },
    };
    vec![DeviceAction {
        id,
        action_type: if device.unenroll_factory_reset {
            DeviceActionType::Wipe
        } else {
            DeviceActionType::Unenroll
        },
        requested_at: device.unenroll_requested_at,
        delivered_at: device.unenroll_delivered_at,
        acknowledged_at: device.unenroll_acknowledged_at,
        completed_at: device.unenroll_completed_at,
        cancelled_at: device.unenroll_cancelled_at,
    }]
}

fn apple_action(device: &AppleDeviceRecord, command: &AppleCommandRecord) -> DeviceAction {
    let action_type = match command.command_type.as_str() {
        "wipe" => DeviceActionType::Wipe,
        _ => DeviceActionType::Unenroll,
    };
    let completed_at = if command.acknowledged_at.is_some() {
        device.unenrolled_at
    } else {
        None
    };
    DeviceAction {
        id: command.id.clone(),
        action_type,
        requested_at: Some(command.created_at),
        delivered_at: command.delivered_at,
        acknowledged_at: command.acknowledged_at,
        completed_at,
        cancelled_at: None,
    }
}

fn apple_actions(device: &AppleDeviceRecord, commands: &[AppleCommandRecord]) -> Vec<DeviceAction> {
    commands
        .iter()
        .filter(|command| matches!(command.command_type.as_str(), "unenroll" | "wipe"))
        .map(|command| apple_action(device, command))
        .collect()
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
            EngineDeclarationState::Failed { .. } | EngineDeclarationState::Unsupported { .. }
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
        actions: android_actions(device),
        last_error: device.last_error.clone(),
        name: None,
    }
}

fn detail(
    device: &DeviceRecord,
    desired_manifest: Option<&mttx_domain::Sha256>,
    certificate: Option<mttx_depot::IssuedCertificateRecord>,
) -> DeviceDetail {
    let facts = DeviceFactsReport {
        name: None,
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
        DeviceStatus::Unenrolled => Some(AppleDeviceState::Unenrolled),
        DeviceStatus::UnenrollUnconfirmed => None,
        DeviceStatus::Revoked => Some(AppleDeviceState::Revoked),
    }
}

fn apple_summary(device: &AppleDeviceRecord, commands: &[AppleCommandRecord]) -> DeviceSummary {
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
        actions: apple_actions(device, commands),
        last_error: None,
        name: device.device_name.clone(),
    }
}

async fn apple_summary_with_commands<L>(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    device: &AppleDeviceRecord,
) -> Result<DeviceSummary, ruse::Errors<L>> {
    let commands = state
        .depot
        .apple_command_list(tenant, &device.id)
        .await
        .map_err(internal)?;
    Ok(apple_summary(device, &commands))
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
    let summary = apple_summary(device, &commands);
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
            let include_android = query.platform != Some(mttx_api::DevicePlatform::Apple);
            let include_apple =
                query.platform != Some(mttx_api::DevicePlatform::Android) && query.mode.is_none();
            let android_state = query.state.and_then(state_from_wire);
            let android_matches_state = query.state.is_none() || android_state.is_some();
            let apple_state = query.state.and_then(apple_state_from_wire);
            let apple_matches_state = query.state.is_none() || apple_state.is_some();
            let page_limit = limit.saturating_add(1);

            let android_page = if include_android && android_matches_state {
                let filter = DeviceFilter {
                    mode: query.mode.map(mode_from_wire),
                    state: android_state,
                    search: query.search.clone(),
                    limit: page_limit,
                    cursor: cursor.clone(),
                };
                Some(
                    state
                        .depot
                        .device_list(&tenant, filter)
                        .await
                        .map_err(internal)?,
                )
            } else {
                None
            };
            let apple_page = if include_apple && apple_matches_state {
                let filter = AppleDeviceFilter {
                    state: apple_state,
                    search: query.search.clone(),
                    limit: page_limit,
                    cursor: query.cursor.clone(),
                };
                Some(
                    state
                        .depot
                        .apple_device_list(&tenant, filter)
                        .await
                        .map_err(internal)?,
                )
            } else {
                None
            };

            let mut items: Vec<DeviceSummary> = Vec::new();
            if let Some(page) = &android_page {
                let desired = desired_manifest_token(&state, &tenant).await?;
                items.extend(
                    page.items
                        .iter()
                        .map(|device| summary(device, desired.as_ref())),
                );
            }
            if let Some(page) = &apple_page {
                for device in &page.items {
                    items.push(apple_summary_with_commands(&state, &tenant, device).await?);
                }
            }
            items.sort_by(|a, b| a.id.cmp(&b.id));
            let has_more = items.len() > limit as usize
                || android_page
                    .as_ref()
                    .is_some_and(|page| page.next_cursor.is_some())
                || apple_page
                    .as_ref()
                    .is_some_and(|page| page.next_cursor.is_some());
            items.truncate(limit as usize);
            let next_cursor = if has_more {
                items.last().map(|device| device.id.clone())
            } else {
                None
            };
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

fn create_action(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesManage>::new(&state);
    CREATE_DEVICE_ACTION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let id = DeviceId::new(&req.path.device);
            let action_type = req.payload;
            let factory_reset = matches!(action_type, DeviceActionType::Wipe);
            let now = Timestamp::now();
            match state
                .depot
                .device_queue_unenroll(&tenant, &id, factory_reset, now)
                .await
                .map_err(internal)?
            {
                UnenrollQueueOutcome::Queued(device)
                | UnenrollQueueOutcome::AlreadyQueued(device) => {
                    let action = android_actions(&device)
                        .into_iter()
                        .next()
                        .ok_or_else(|| internal("queued unenroll action is missing"))?;
                    Ok(Responses::new(action))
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
                    if action_type == DeviceActionType::Wipe {
                        return Err(problem(
                            StatusCode::CONFLICT,
                            "action-unsupported",
                            "Apple devices do not support wipe actions",
                        ));
                    }
                    if !matches!(
                        apple.state,
                        AppleDeviceState::Enrolling | AppleDeviceState::Enrolled
                    ) {
                        return Err(problem(
                            StatusCode::CONFLICT,
                            "invalid-device-state",
                            "device cannot be unenrolled in its current state",
                        ));
                    }
                    let command = state
                        .depot
                        .apple_command_queue(NewAppleCommand {
                            id: format!("acmd_{}", ulid::Ulid::generate()),
                            tenant_id: tenant.clone(),
                            device_id: apple.id.clone(),
                            user_id: None,
                            command_type: "unenroll".to_owned(),
                            payload: "{}".to_owned(),
                            created_at: now,
                        })
                        .await
                        .map_err(internal)?;
                    let updated = state
                        .depot
                        .apple_device_set_state(
                            &tenant,
                            &apple.id,
                            AppleDeviceState::Unenrolling,
                            now,
                        )
                        .await
                        .map_err(internal)?
                        .unwrap_or(apple);
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    let push_device = updated.clone();
                    tokio::spawn(async move {
                        crate::apple_push::push_device(&push_state, &push_tenant, &push_device)
                            .await;
                    });
                    Ok(Responses::new(apple_action(&updated, &command)))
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

fn action_already_delivered<L>() -> ruse::Errors<L> {
    problem(
        StatusCode::CONFLICT,
        "action-already-delivered",
        "the action has already been delivered to the device",
    )
}

fn cancel_action(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesManage>::new(&state);
    CANCEL_DEVICE_ACTION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let id = DeviceId::new(&req.path.device);
            let action_id = req.path.action.clone();
            let now = Timestamp::now();
            if let Some(device) = state
                .depot
                .device_get(&tenant, &id)
                .await
                .map_err(internal)?
            {
                let Some(action) = android_actions(&device)
                    .into_iter()
                    .find(|action| action.id == action_id)
                else {
                    return Err(problem(
                        StatusCode::NOT_FOUND,
                        "action-not-found",
                        "device action not found",
                    ));
                };
                if action.delivered_at.is_some()
                    || action.acknowledged_at.is_some()
                    || action.completed_at.is_some()
                {
                    return Err(action_already_delivered());
                }
                if action.cancelled_at.is_some() {
                    return Err(problem(
                        StatusCode::CONFLICT,
                        "action-not-cancellable",
                        "the action has already been cancelled",
                    ));
                }
                return match state
                    .depot
                    .device_cancel_unenroll(&tenant, &id, now)
                    .await
                    .map_err(internal)?
                {
                    UnenrollCancelOutcome::Cancelled(_) => {
                        let mut cancelled = action;
                        cancelled.cancelled_at = Some(now);
                        Ok(Responses::new(cancelled))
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
                            "the action has already been delivered to the device".to_owned()
                        } else {
                            "there is no pending action to cancel".to_owned()
                        };
                        Err(problem(
                            StatusCode::CONFLICT,
                            "action-not-cancellable",
                            message,
                        ))
                    }
                };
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
            let commands = state
                .depot
                .apple_command_list(&tenant, &apple.id)
                .await
                .map_err(internal)?;
            let Some(action) = apple_actions(&apple, &commands)
                .into_iter()
                .find(|action| action.id == action_id)
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "action-not-found",
                    "device action not found",
                ));
            };
            if action.delivered_at.is_some()
                || action.acknowledged_at.is_some()
                || action.completed_at.is_some()
            {
                return Err(action_already_delivered());
            }
            if action.cancelled_at.is_some() {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "action-not-cancellable",
                    "the action has already been cancelled",
                ));
            }
            Err(problem(
                StatusCode::CONFLICT,
                "action-not-cancellable",
                "cancelling an Apple device action is not supported",
            ))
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
