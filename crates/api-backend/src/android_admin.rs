//! Admin API handlers for Android devices.

use std::sync::Arc;

use android_dm_declarations::DeclarationState as EngineDeclarationState;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{DeviceId, DiscoveryDocument, EnrollmentSessionId};
use mttx_api::{
    CANCEL_DEVICE_ACTION, CREATE_DEVICE_ACTION, DELETE_DEVICE, DeclarationReport, DeclarationState,
    DeviceAction, DeviceActionKind, DeviceActionType, DeviceDetail, DeviceFactsReport, DeviceList,
    DeviceMode, DevicePlatform, DeviceStatus, DeviceSummary, DevicesManage, DevicesRead,
    GET_DEVICE, GET_DEVICE_ACTION, LIST_DEVICES,
};
use mttx_depot::{
    AppleDeviceFilter, AppleDeviceRecord, AppleDeviceState, AppleDeviceStateUpdate,
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionRecord, DeviceDeleteOutcome,
    DeviceFilter, DevicePlatform as DepotDevicePlatform, DeviceRecord, DeviceState,
    NewAppleCommand, NewDeviceAction,
};
use mttx_domain::TenantId;
use ruse::{Body, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::apple_device::ensure_device_information_queued;
use crate::auth::{TenantScopeLayer, internal, problem};
use crate::device_actions::{
    AppleCommandKind, action_parameters, android_capabilities, apple_capabilities,
    available_actions, pin_purpose, record_to_api, unsupported_message,
};
use crate::state::ApiState;

pub fn devices(state: Arc<ApiState>) -> Group<Devices> {
    Group::<Devices>::new()
        .annotate(OpenAPI::Description(
            "View managed devices and create, inspect or cancel their actions.",
        ))
        .with(list_devices(Arc::clone(&state)))
        .with(get_device(Arc::clone(&state)))
        .with(delete_device(Arc::clone(&state)))
        .with(create_action(Arc::clone(&state)))
        .with(get_action(Arc::clone(&state)))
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

async fn load_actions<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
    device_id: &str,
) -> Result<Vec<DeviceAction>, ruse::Errors<L>> {
    let records = state
        .depot
        .device_action_list(tenant, device_id)
        .await
        .map_err(internal)?;
    records
        .iter()
        .map(|record| record_to_api(record, None).map_err(internal))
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

fn summary(
    device: &DeviceRecord,
    desired_manifest: Option<&mttx_domain::Sha256>,
    actions: Vec<DeviceAction>,
) -> DeviceSummary {
    DeviceSummary {
        id: device.id.to_string(),
        platform: DevicePlatform::Android,
        mode: Some(mode_to_wire(device.mode)),
        state: state_to_wire(device.state),
        enrolled_at: device.enrolled_at,
        last_check_in_at: device.last_check_in_at,
        manifest_token: device.manifest_token.clone(),
        desired_manifest_token: desired_manifest.cloned(),
        converged: converged(device, desired_manifest),
        actions,
        last_error: device.last_error.clone(),
        name: None,
    }
}

fn detail(
    device: &DeviceRecord,
    desired_manifest: Option<&mttx_domain::Sha256>,
    certificate: Option<mttx_depot::IssuedCertificateRecord>,
    actions: Vec<DeviceAction>,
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
        supervised: None,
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
        summary: summary(device, desired_manifest, actions),
        facts,
        declarations: declaration_reports(device),
        certificate,
        approved_by: device.approved_by.clone(),
        available_actions: available_actions(&android_capabilities(device)),
    }
}

async fn desired_manifest_token<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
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

async fn load_detail<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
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
    let actions = load_actions(state, tenant, device.id.as_str()).await?;
    Ok(detail(device, desired.as_ref(), certificate, actions))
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

fn apple_summary(device: &AppleDeviceRecord, actions: Vec<DeviceAction>) -> DeviceSummary {
    DeviceSummary {
        id: device.id.clone(),
        platform: DevicePlatform::Apple,
        mode: None,
        state: apple_state_to_wire(device.state),
        enrolled_at: device.enrolled_at.unwrap_or(device.created_at),
        last_check_in_at: device.last_check_in_at,
        manifest_token: device.manifest_token.clone(),
        desired_manifest_token: None,
        converged: device.manifest_token.is_some(),
        actions,
        last_error: None,
        name: device.device_name.clone(),
    }
}

async fn apple_summary_with_actions<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
) -> Result<DeviceSummary, ruse::Errors<L>> {
    let actions = load_actions(state, tenant, &device.id).await?;
    Ok(apple_summary(device, actions))
}

async fn load_apple_detail<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
) -> Result<DeviceDetail, ruse::Errors<L>> {
    let actions = load_actions(state, tenant, &device.id).await?;
    let summary = apple_summary(device, actions);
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
        available_actions: available_actions(&apple_capabilities(device)),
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
            let include_android = query.platform != Some(DevicePlatform::Apple);
            let include_apple =
                query.platform != Some(DevicePlatform::Android) && query.mode.is_none();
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
                for device in &page.items {
                    let actions = load_actions(&state, &tenant, device.id.as_str()).await?;
                    items.push(summary(device, desired.as_ref(), actions));
                }
            }
            if let Some(page) = &apple_page {
                for device in &page.items {
                    items.push(apple_summary_with_actions(&state, &tenant, device).await?);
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

fn no_content() -> http::Response<Body> {
    http::Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(Body::empty())
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn device_not_found<L: ruse::ResponseSet>() -> ruse::Errors<L> {
    problem(
        StatusCode::NOT_FOUND,
        "device-not-found",
        "device not found",
    )
}

fn action_not_found<L: ruse::ResponseSet>() -> ruse::Errors<L> {
    problem(
        StatusCode::NOT_FOUND,
        "action-not-found",
        "device action not found",
    )
}

async fn device_exists<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
    device_id: &str,
) -> Result<bool, ruse::Errors<L>> {
    if state
        .depot
        .device_get(tenant, &DeviceId::new(device_id))
        .await
        .map_err(internal)?
        .is_some()
    {
        return Ok(true);
    }
    Ok(state
        .depot
        .apple_device_get(tenant, device_id)
        .await
        .map_err(internal)?
        .is_some())
}

fn action_pending<L: ruse::ResponseSet>(record: &DeviceActionRecord) -> ruse::Errors<L> {
    problem(
        StatusCode::CONFLICT,
        "action-pending",
        format!(
            "an '{}' action is already pending for the device (action {})",
            record.action_type, record.id
        ),
    )
}

fn create_action(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesManage>::new(&state);
    CREATE_DEVICE_ACTION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &mttx_api::TenantCaller<DevicesManage> = req.provided.get();
            let actor = caller.actor();
            let tenant = req.path.tenant.clone();
            let device_id = req.path.device.clone();
            let action_type = req.payload;
            let kind = action_type.kind();
            let now = state.now();
            let parameters = action_parameters(&action_type);

            if let Some(device) = state
                .depot
                .device_get(&tenant, &DeviceId::new(&device_id))
                .await
                .map_err(internal)?
            {
                let existing = state
                    .depot
                    .device_action_list(&tenant, &device_id)
                    .await
                    .map_err(internal)?;
                if let Some(pending) = existing.iter().find(|record| {
                    record.action_type == kind.as_str()
                        && record.completed_at.is_none()
                        && record.cancelled_at.is_none()
                        && record.failed_at.is_none()
                }) {
                    return Err(action_pending(pending));
                }
                let caps = android_capabilities(&device);
                if !available_actions(&caps).contains(&kind) {
                    return Err(problem(
                        StatusCode::CONFLICT,
                        "action-unsupported",
                        unsupported_message(&caps, kind),
                    ));
                }
                if matches!(
                    &action_type,
                    DeviceActionType::Lock {
                        message: Some(_),
                        ..
                    } | DeviceActionType::Lock {
                        phone_number: Some(_),
                        ..
                    }
                ) {
                    return Err(problem(
                        StatusCode::CONFLICT,
                        "action-unsupported",
                        "Android devices do not support lock message or phone number",
                    ));
                }
                let action_id = format!("act_{}", ulid::Ulid::generate());
                let outcome = state
                    .depot
                    .device_action_create(NewDeviceAction {
                        id: action_id,
                        tenant_id: tenant.clone(),
                        device_id,
                        platform: DepotDevicePlatform::Android,
                        action_type: kind.as_str().to_owned(),
                        parameters,
                        encrypted_secret: None,
                        requested_at: now,
                        requested_by: actor,
                    })
                    .await
                    .map_err(internal)?;
                return match outcome {
                    DeviceActionCreateOutcome::Created(record) => Ok(Responses::new(
                        record_to_api(&record, None).map_err(internal)?,
                    )),
                    DeviceActionCreateOutcome::AlreadyPending(record) => {
                        Err(action_pending(&record))
                    }
                    DeviceActionCreateOutcome::DeviceNotFound => Err(device_not_found()),
                };
            }

            let Some(apple) = state
                .depot
                .apple_device_get(&tenant, &device_id)
                .await
                .map_err(internal)?
            else {
                return Err(device_not_found());
            };
            let existing = state
                .depot
                .device_action_list(&tenant, &device_id)
                .await
                .map_err(internal)?;
            if let Some(pending) = existing.iter().find(|record| {
                record.action_type == kind.as_str()
                    && record.completed_at.is_none()
                    && record.cancelled_at.is_none()
                    && record.failed_at.is_none()
            }) {
                return Err(action_pending(pending));
            }
            let mut refresh_queued = false;
            if apple.state == AppleDeviceState::Enrolled && apple.supervised.is_none() {
                refresh_queued = ensure_device_information_queued(&state, &tenant, &apple.id, now)
                    .await
                    .map_err(internal)?;
            }
            let caps = apple_capabilities(&apple);
            if !available_actions(&caps).contains(&kind) {
                if refresh_queued {
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    let refresh_device = apple.clone();
                    tokio::spawn(async move {
                        let _ = crate::apple_push::push_device(
                            &push_state,
                            &push_tenant,
                            &refresh_device,
                        )
                        .await;
                    });
                }
                return Err(problem(
                    StatusCode::CONFLICT,
                    "action-unsupported",
                    unsupported_message(&caps, kind),
                ));
            }
            let needs_pin = matches!(kind, DeviceActionKind::Lock | DeviceActionKind::Wipe)
                && caps.os == Some(apple_dm_policy::Os::Macos);
            let pin = needs_pin.then(crate::crypto::generate_login_code);
            let action_id = format!("act_{}", ulid::Ulid::generate());
            let encrypted_secret = match &pin {
                Some(pin) => Some(
                    state
                        .crypto
                        .encrypt_bytes(&pin_purpose(&action_id), pin.as_bytes())
                        .map_err(internal)?,
                ),
                None => None,
            };
            let outcome = state
                .depot
                .device_action_create(NewDeviceAction {
                    id: action_id.clone(),
                    tenant_id: tenant.clone(),
                    device_id: apple.id.clone(),
                    platform: DepotDevicePlatform::Apple,
                    action_type: kind.as_str().to_owned(),
                    parameters: parameters.clone(),
                    encrypted_secret,
                    requested_at: now,
                    requested_by: actor,
                })
                .await
                .map_err(internal)?;
            let record = match outcome {
                DeviceActionCreateOutcome::Created(record) => record,
                DeviceActionCreateOutcome::AlreadyPending(record) => {
                    return Err(action_pending(&record));
                }
                DeviceActionCreateOutcome::DeviceNotFound => return Err(device_not_found()),
            };
            if let Some(command_kind) = AppleCommandKind::from_action_kind(kind) {
                state
                    .depot
                    .apple_command_queue(NewAppleCommand {
                        id: action_id,
                        tenant_id: tenant.clone(),
                        device_id: apple.id.clone(),
                        user_id: None,
                        command_type: command_kind.as_str().to_owned(),
                        payload: parameters,
                        created_at: now,
                    })
                    .await
                    .map_err(internal)?;
            }
            if kind == DeviceActionKind::Sync {
                ensure_device_information_queued(&state, &tenant, &apple.id, now)
                    .await
                    .map_err(internal)?;
            }
            let mut updated = apple.clone();
            if kind == DeviceActionKind::Unenroll
                && matches!(
                    apple.state,
                    AppleDeviceState::Enrolling | AppleDeviceState::Enrolled
                )
                && let AppleDeviceStateUpdate::Updated(changed) = state
                    .depot
                    .apple_device_set_state(&tenant, &apple.id, AppleDeviceState::Unenrolling, now)
                    .await
                    .map_err(internal)?
            {
                updated = changed;
            }
            let push_state = Arc::clone(&state);
            let push_tenant = tenant.clone();
            let sync_action = (kind == DeviceActionKind::Sync).then(|| record.id.clone());
            tokio::spawn(async move {
                match sync_action {
                    Some(action_id) => {
                        crate::apple_push::push_sync(
                            &push_state,
                            &push_tenant,
                            &updated,
                            &action_id,
                        )
                        .await;
                    }
                    None => {
                        let _ = crate::apple_push::push_device(&push_state, &push_tenant, &updated)
                            .await;
                    }
                }
            });
            Ok(Responses::new(
                record_to_api(&record, pin).map_err(internal)?,
            ))
        }
    })
}

fn get_action(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesManage>::new(&state);
    GET_DEVICE_ACTION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let device_id = req.path.device.clone();
            if !device_exists(&state, &tenant, &device_id).await? {
                return Err(device_not_found());
            }
            let Some(record) = state
                .depot
                .device_action_get(&tenant, &device_id, &req.path.action)
                .await
                .map_err(internal)?
            else {
                return Err(action_not_found());
            };
            let pin = match &record.encrypted_secret {
                Some(secret) => {
                    let bytes = state
                        .crypto
                        .decrypt_bytes(&pin_purpose(&record.id), secret)
                        .map_err(internal)?;
                    Some(String::from_utf8(bytes).map_err(internal)?)
                }
                None => None,
            };
            Ok(Responses::new(
                record_to_api(&record, pin).map_err(internal)?,
            ))
        }
    })
}

fn action_already_delivered<L: ruse::ResponseSet>() -> ruse::Errors<L> {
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
            let device_id = req.path.device.clone();
            let action_id = req.path.action.clone();
            let now = state.now();
            if !device_exists(&state, &tenant, &device_id).await? {
                return Err(device_not_found());
            }
            let Some(record) = state
                .depot
                .device_action_get(&tenant, &device_id, &action_id)
                .await
                .map_err(internal)?
            else {
                return Err(action_not_found());
            };
            if record.delivered_at.is_some()
                || record.acknowledged_at.is_some()
                || record.completed_at.is_some()
            {
                return Err(action_already_delivered());
            }
            if record.failed_at.is_some() {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "action-not-cancellable",
                    "the action has already failed",
                ));
            }
            if record.cancelled_at.is_some() {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "action-not-cancellable",
                    "the action has already been cancelled",
                ));
            }
            match state
                .depot
                .device_action_cancel(&tenant, &device_id, &action_id, now)
                .await
                .map_err(internal)?
            {
                DeviceActionCancelOutcome::Cancelled(record) => {
                    if record.platform == DepotDevicePlatform::Apple
                        && matches!(
                            crate::device_actions::parse_action_kind(&record.action_type),
                            Some(DeviceActionKind::Unenroll | DeviceActionKind::Wipe)
                        )
                        && let Some(apple) = state
                            .depot
                            .apple_device_get(&tenant, &device_id)
                            .await
                            .map_err(internal)?
                        && apple.state == AppleDeviceState::Unenrolling
                    {
                        let next_state = if apple.enrolled_at.is_some() {
                            AppleDeviceState::Enrolled
                        } else {
                            AppleDeviceState::Enrolling
                        };
                        let _ = state
                            .depot
                            .apple_device_set_state(&tenant, &apple.id, next_state, now)
                            .await;
                    }
                    Ok(Responses::new(
                        record_to_api(&record, None).map_err(internal)?,
                    ))
                }
                DeviceActionCancelOutcome::NotFound => Err(action_not_found()),
                DeviceActionCancelOutcome::InvalidState(record) => {
                    if record.delivered_at.is_some()
                        || record.acknowledged_at.is_some()
                        || record.completed_at.is_some()
                    {
                        Err(action_already_delivered())
                    } else {
                        Err(problem(
                            StatusCode::CONFLICT,
                            "action-not-cancellable",
                            "the action cannot be cancelled",
                        ))
                    }
                }
            }
        }
    })
}

fn delete_device(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantScopeLayer::<DevicesManage>::new(&state);
    DELETE_DEVICE.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let device_id = req.path.device.clone();
            let platform = if state
                .depot
                .device_get(&tenant, &DeviceId::new(&device_id))
                .await
                .map_err(internal)?
                .is_some()
            {
                DepotDevicePlatform::Android
            } else if state
                .depot
                .apple_device_get(&tenant, &device_id)
                .await
                .map_err(internal)?
                .is_some()
            {
                DepotDevicePlatform::Apple
            } else {
                return Err(device_not_found());
            };
            match state
                .depot
                .device_delete(&tenant, platform, &device_id)
                .await
                .map_err(internal)?
            {
                DeviceDeleteOutcome::Deleted => Ok(Responses::raw(no_content())),
                DeviceDeleteOutcome::NotFound => Err(device_not_found()),
                DeviceDeleteOutcome::StillManaged => Err(problem(
                    StatusCode::CONFLICT,
                    "device-still-managed",
                    "device is still managed; unenroll it before removing it",
                )),
            }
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
