//! Admin API handlers for Android devices.

use std::collections::BTreeMap;
use std::sync::Arc;

use android_dm_declarations::DeclarationState as EngineDeclarationState;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{DeviceId, EnrollmentSessionId};
use mttx_api::{
    CANCEL_DEVICE_ACTION, CREATE_DEVICE_ACTION, Compliance, DELETE_DEVICE, DeclarationReport,
    DeclarationState, DeviceAction, DeviceActionKind, DeviceActionList, DeviceActionType,
    DeviceDetail, DeviceFacts, DeviceList, DeviceMode, DevicePlatform, DevicePlatformDetails,
    DeviceState, DeviceSummary, DevicesManage, DevicesRead, GET_DEVICE, GET_DEVICE_ACTION, Issue,
    LIST_DEVICE_ACTIONS, LIST_DEVICES,
};
use mttx_depot::{
    AppleDeviceRecord, AppleDeviceState, AppleDeviceStateUpdate, DeviceActionCancelOutcome,
    DeviceActionCreateOutcome, DeviceActionCursor, DeviceActionListFilter, DeviceActionRecord,
    DeviceDeleteOutcome, DeviceListFilter, DevicePlatform as DepotDevicePlatform, DeviceRecord,
    DeviceState as StoredDeviceState, NewAppleCommand, NewDeviceAction, StoredDevice,
};
use mttx_domain::TenantId;
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::apple_device::ensure_device_information_queued;
use crate::auth::{TenantPermissionLayer, problem};
use crate::device_actions::{
    AppleCommandKind, action_parameters, action_state_from_wire, android_capabilities,
    apple_capabilities, available_actions, pin_purpose, record_to_api, unsupported_message,
};
use crate::http_util::OrInternal as _;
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
        .with(list_device_actions(Arc::clone(&state)))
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

fn state_to_wire(state: StoredDeviceState) -> DeviceState {
    match state {
        StoredDeviceState::Enrolling => DeviceState::Enrolling,
        StoredDeviceState::Enrolled => DeviceState::Enrolled,
        StoredDeviceState::Unenrolling => DeviceState::Unenrolling,
        StoredDeviceState::Unenrolled => DeviceState::Unenrolled,
        StoredDeviceState::UnenrollUnconfirmed => DeviceState::UnenrollUnconfirmed,
        StoredDeviceState::Revoked => DeviceState::Revoked,
    }
}

fn state_from_wire(state: DeviceState) -> StoredDeviceState {
    match state {
        DeviceState::Enrolling => StoredDeviceState::Enrolling,
        DeviceState::Enrolled => StoredDeviceState::Enrolled,
        DeviceState::Unenrolling => StoredDeviceState::Unenrolling,
        DeviceState::Unenrolled => StoredDeviceState::Unenrolled,
        DeviceState::UnenrollUnconfirmed => StoredDeviceState::UnenrollUnconfirmed,
        DeviceState::Revoked => StoredDeviceState::Revoked,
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

fn action_views<L: ruse::ResponseSet>(
    records: &[DeviceActionRecord],
) -> Result<Vec<DeviceAction>, ruse::Errors<L>> {
    records
        .iter()
        .map(|record| record_to_api(record, None).or_internal())
        .collect()
}

fn pending_of(counts: &BTreeMap<String, u32>, device_id: &str) -> u32 {
    counts.get(device_id).copied().unwrap_or(0)
}

fn compliance(device: &DeviceRecord, desired_manifest: Option<&mttx_domain::Sha256>) -> Compliance {
    let mut issues = Vec::new();
    let manifest_ok = match (desired_manifest, device.manifest_token.as_ref()) {
        (Some(desired), Some(reported)) => desired == reported,
        (None, _) => true,
        (Some(_), None) => false,
    };
    if !manifest_ok {
        issues.push(Issue {
            code: "manifest-outdated".to_owned(),
            pointer: "/platform_details/manifest_token".to_owned(),
            message: "the device has not reported the active deployment's manifest".to_owned(),
        });
    }
    for (index, status) in device.statuses.iter().enumerate() {
        match &status.state {
            EngineDeclarationState::Failed { code } => issues.push(Issue {
                code: "declaration-failed".to_owned(),
                pointer: format!("/declarations/{index}"),
                message: code.clone(),
            }),
            EngineDeclarationState::Unsupported { reason } => issues.push(Issue {
                code: "declaration-unsupported".to_owned(),
                pointer: format!("/declarations/{index}"),
                message: reason.clone(),
            }),
            _ => {}
        }
    }
    Compliance {
        converged: issues.is_empty(),
        issues,
    }
}

fn summary(
    device: &DeviceRecord,
    desired_manifest: Option<&mttx_domain::Sha256>,
    pending_actions: u32,
) -> DeviceSummary {
    DeviceSummary {
        id: device.id.to_string(),
        platform: DevicePlatform::Android,
        state: state_to_wire(device.state),
        enrolled_at: device.enrolled_at,
        last_check_in_at: device.last_check_in_at,
        compliance: compliance(device, desired_manifest),
        pending_actions,
        last_error: device.last_error.clone(),
        name: None,
    }
}

/// The person a device is recorded against, for the API.
pub(crate) fn device_user_view(
    user: Option<&mttx_depot::EnrolledUser>,
) -> Option<mttx_domain::Actor> {
    user.map(|user| mttx_domain::Actor {
        provider: user.provider.clone(),
        subject: user.subject.clone(),
        email: user
            .email
            .as_deref()
            .and_then(|email| mttx_domain::Email::parse(email).ok()),
    })
}

fn detail(
    device: &DeviceRecord,
    desired_manifest: Option<&mttx_domain::Sha256>,
    pending_actions: u32,
) -> DeviceDetail {
    let facts = DeviceFacts {
        os: Some("android".to_owned()),
        os_version: device.facts.os_version.clone(),
        model: None,
        serial_number: None,
    };
    let platform_details = DevicePlatformDetails::Android {
        mode: mode_to_wire(device.mode),
        sdk_int: device.facts.sdk_int,
        management_mode: device
            .facts
            .management_mode
            .map(|mode| mode.as_str().to_owned()),
        capabilities: device.facts.capabilities.iter().cloned().collect(),
        manifest_token: device.manifest_token.clone(),
        desired_manifest_token: desired_manifest.cloned(),
    };
    DeviceDetail {
        summary: summary(device, desired_manifest, pending_actions),
        facts,
        platform_details,
        declarations: declaration_reports(device),
        certificate: None,
        user: device_user_view(device.enrolled_user.as_ref()),
        available_actions: available_actions(&android_capabilities(device)),
    }
}

async fn desired_manifest_token<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Option<mttx_domain::Sha256>, ruse::Errors<L>> {
    let Some(tenant_record) = state.depot.tenant_get(tenant).await.or_internal()? else {
        return Ok(None);
    };
    let Some(version) = tenant_record.active_deployment else {
        return Ok(None);
    };
    state
        .depot
        .deployment_manifest_get(tenant, version)
        .await
        .or_internal()
}

async fn load_detail<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
    device: &DeviceRecord,
) -> Result<DeviceDetail, ruse::Errors<L>> {
    let desired = desired_manifest_token(state, tenant).await?;
    let counts = state
        .depot
        .device_action_pending_counts(tenant, &[device.id.to_string()])
        .await
        .or_internal()?;
    Ok(detail(
        device,
        desired.as_ref(),
        pending_of(&counts, &device.id.to_string()),
    ))
}

fn apple_state_to_wire(state: AppleDeviceState) -> DeviceState {
    match state {
        AppleDeviceState::Enrolling => DeviceState::Enrolling,
        AppleDeviceState::Enrolled => DeviceState::Enrolled,
        AppleDeviceState::Unenrolling => DeviceState::Unenrolling,
        AppleDeviceState::Unenrolled => DeviceState::Unenrolled,
        AppleDeviceState::Revoked => DeviceState::Revoked,
    }
}

fn apple_compliance(device: &AppleDeviceRecord) -> Compliance {
    let issues = if device.manifest_token.is_some() {
        Vec::new()
    } else {
        vec![Issue {
            code: "manifest-missing".to_owned(),
            pointer: String::new(),
            message: "the device has not reported a manifest yet".to_owned(),
        }]
    };
    Compliance {
        converged: issues.is_empty(),
        issues,
    }
}

fn apple_summary(device: &AppleDeviceRecord, pending_actions: u32) -> DeviceSummary {
    DeviceSummary {
        id: device.id.clone(),
        platform: DevicePlatform::Apple,
        state: apple_state_to_wire(device.state),
        enrolled_at: device.enrolled_at.unwrap_or(device.created_at),
        last_check_in_at: device.last_check_in_at,
        compliance: apple_compliance(device),
        pending_actions,
        last_error: None,
        name: device.device_name.clone(),
    }
}

async fn load_apple_detail<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
) -> Result<DeviceDetail, ruse::Errors<L>> {
    let counts = state
        .depot
        .device_action_pending_counts(tenant, std::slice::from_ref(&device.id))
        .await
        .or_internal()?;
    let summary = apple_summary(device, pending_of(&counts, &device.id));
    let certificate = match &device.certificate_id {
        Some(id) => state
            .depot
            .apple_certificate_get(tenant, id)
            .await
            .or_internal()?
            .map(|cert| mttx_api::DeviceCertificateInfo {
                certificate_id: cert.id,
                serial: cert.serial,
                issued_at: cert.issued_at,
                expires_at: cert.expires_at,
                revoked_at: cert.revoked_at,
            }),
        None => None,
    };
    Ok(DeviceDetail {
        summary,
        facts: crate::apple_deploy::device_facts(device),
        platform_details: crate::apple_deploy::device_platform_details(device),
        declarations: Vec::new(),
        certificate,
        user: device_user_view(device.enrolled_user.as_ref()),
        available_actions: available_actions(&apple_capabilities(device)),
    })
}

fn list_devices(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantPermissionLayer::<DevicesRead>::new(&state);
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
            let filter = DeviceListFilter {
                platform: query.platform.map(|platform| match platform {
                    DevicePlatform::Android => DepotDevicePlatform::Android,
                    DevicePlatform::Apple => DepotDevicePlatform::Apple,
                }),
                mode: query.mode.map(mode_from_wire),
                state: query.state.map(state_from_wire),
                search: query.search.clone(),
                limit,
                cursor,
            };
            let page = state
                .depot
                .device_list_all(&tenant, filter)
                .await
                .or_internal()?;
            let desired = desired_manifest_token(&state, &tenant).await?;
            let device_ids: Vec<String> = page
                .items
                .iter()
                .map(|device| match device {
                    StoredDevice::Android(device) => device.id.to_string(),
                    StoredDevice::Apple(device) => device.id.clone(),
                })
                .collect();
            let counts = state
                .depot
                .device_action_pending_counts(&tenant, &device_ids)
                .await
                .or_internal()?;
            let items = page
                .items
                .iter()
                .map(|device| match device {
                    StoredDevice::Android(device) => summary(
                        device,
                        desired.as_ref(),
                        pending_of(&counts, &device.id.to_string()),
                    ),
                    StoredDevice::Apple(device) => {
                        apple_summary(device, pending_of(&counts, &device.id))
                    }
                })
                .collect();
            Ok(Responses::new(DeviceList {
                items,
                next_cursor: page.next_cursor.map(|cursor| cursor.to_string()),
            }))
        }
    })
}

fn list_device_actions(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantPermissionLayer::<DevicesRead>::new(&state);
    LIST_DEVICE_ACTIONS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let device_id = req.path.device.clone();
            let query = req.query;
            if !device_exists(&state, &tenant, &device_id).await? {
                return Err(device_not_found());
            }
            let cursor = match query.cursor {
                Some(action_id) => {
                    let Some(record) = state
                        .depot
                        .device_action_get(&tenant, &device_id, &action_id)
                        .await
                        .or_internal()?
                    else {
                        return Err(problem(
                            StatusCode::BAD_REQUEST,
                            "invalid-cursor",
                            "the cursor is not an action of this device",
                        ));
                    };
                    Some(DeviceActionCursor {
                        requested_at: record.requested_at,
                        id: record.id,
                    })
                }
                None => None,
            };
            let page = state
                .depot
                .device_action_page(
                    &tenant,
                    &device_id,
                    DeviceActionListFilter {
                        state: query.state.map(action_state_from_wire),
                        limit: query.limit.unwrap_or(20).clamp(1, 100),
                        cursor,
                    },
                )
                .await
                .or_internal()?;
            Ok(Responses::new(DeviceActionList {
                items: action_views(&page.items)?,
                next_cursor: page.next_cursor,
            }))
        }
    })
}

fn get_device(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantPermissionLayer::<DevicesRead>::new(&state);
    GET_DEVICE.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let id = DeviceId::new(&req.path.device);
            let Some(device) = state
                .depot
                .device_get_any(&tenant, &id)
                .await
                .or_internal()?
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "device-not-found",
                    "device not found",
                ));
            };
            match device {
                StoredDevice::Android(device) => {
                    Ok(Responses::new(load_detail(&state, &tenant, &device).await?))
                }
                StoredDevice::Apple(device) => Ok(Responses::new(
                    load_apple_detail(&state, &tenant, &device).await?,
                )),
            }
        }
    })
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
    Ok(state
        .depot
        .device_get_any(tenant, &DeviceId::new(device_id))
        .await
        .or_internal()?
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
    let layer = TenantPermissionLayer::<DevicesManage>::new(&state);
    CREATE_DEVICE_ACTION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &mttx_api::TenantCaller = req.provided.get();
            let actor = caller.actor().clone();
            let tenant = req.path.tenant.clone();
            let device_id = req.path.device.clone();
            let action_type = req.payload;
            let kind = action_type.kind();
            let now = state.now();
            let parameters = action_parameters(&action_type);

            let Some(entry) = state
                .depot
                .device_get_any(&tenant, &DeviceId::new(&device_id))
                .await
                .or_internal()?
            else {
                return Err(device_not_found());
            };
            let existing = state
                .depot
                .device_action_list(&tenant, &device_id)
                .await
                .or_internal()?;
            if let Some(pending) = existing.iter().find(|record| {
                record.action_type == kind.as_str()
                    && record.completed_at.is_none()
                    && record.cancelled_at.is_none()
                    && record.failed_at.is_none()
            }) {
                return Err(action_pending(pending));
            }

            match entry {
                StoredDevice::Android(device) => {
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
                    let action_id = format!(
                        "act_{}",
                        mttx_domain::new_ulid(&*state.clock, &*state.entropy)
                    );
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
                        .or_internal()?;
                    match outcome {
                        DeviceActionCreateOutcome::Created(record) => {
                            Ok(Responses::new(record_to_api(&record, None).or_internal()?))
                        }
                        DeviceActionCreateOutcome::AlreadyPending(record) => {
                            Err(action_pending(&record))
                        }
                        DeviceActionCreateOutcome::DeviceNotFound => Err(device_not_found()),
                    }
                }
                StoredDevice::Apple(apple) => {
                    let apple = *apple;
                    let mut refresh_queued = false;
                    if apple.state == AppleDeviceState::Enrolled && apple.supervised.is_none() {
                        refresh_queued =
                            ensure_device_information_queued(&state, &tenant, &apple.id, now)
                                .await
                                .or_internal()?;
                    }
                    let caps = apple_capabilities(&apple);
                    if !available_actions(&caps).contains(&kind) {
                        if refresh_queued {
                            let push_state = Arc::clone(&state);
                            let push_tenant = tenant.clone();
                            let refresh_device = apple.clone();
                            state.spawn(async move {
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
                    let pin =
                        needs_pin.then(|| crate::crypto::generate_login_code(&*state.entropy));
                    let action_id = format!(
                        "act_{}",
                        mttx_domain::new_ulid(&*state.clock, &*state.entropy)
                    );
                    let encrypted_secret = match &pin {
                        Some(pin) => Some(
                            state
                                .crypto
                                .encrypt_string(&pin_purpose(&action_id), pin)
                                .or_internal()?,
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
                        .or_internal()?;
                    let record = match outcome {
                        DeviceActionCreateOutcome::Created(record) => record,
                        DeviceActionCreateOutcome::AlreadyPending(record) => {
                            return Err(action_pending(&record));
                        }
                        DeviceActionCreateOutcome::DeviceNotFound => {
                            return Err(device_not_found());
                        }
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
                            .or_internal()?;
                    }
                    if kind == DeviceActionKind::Sync {
                        ensure_device_information_queued(&state, &tenant, &apple.id, now)
                            .await
                            .or_internal()?;
                    }
                    let mut updated = apple.clone();
                    if kind == DeviceActionKind::Unenroll
                        && matches!(
                            apple.state,
                            AppleDeviceState::Enrolling | AppleDeviceState::Enrolled
                        )
                        && let AppleDeviceStateUpdate::Updated(changed) = state
                            .depot
                            .apple_device_set_state(
                                &tenant,
                                &apple.id,
                                AppleDeviceState::Unenrolling,
                                now,
                            )
                            .await
                            .or_internal()?
                    {
                        updated = changed;
                    }
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    let sync_action = (kind == DeviceActionKind::Sync).then(|| record.id.clone());
                    state.spawn(async move {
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
                                let _ = crate::apple_push::push_device(
                                    &push_state,
                                    &push_tenant,
                                    &updated,
                                )
                                .await;
                            }
                        }
                    });
                    Ok(Responses::new(record_to_api(&record, pin).or_internal()?))
                }
            }
        }
    })
}

fn get_action(state: Arc<ApiState>) -> Handled<Devices> {
    let layer = TenantPermissionLayer::<DevicesManage>::new(&state);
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
                .or_internal()?
            else {
                return Err(action_not_found());
            };
            let pin = match &record.encrypted_secret {
                Some(secret) => Some(
                    state
                        .crypto
                        .decrypt_string(&pin_purpose(&record.id), secret)
                        .or_internal()?,
                ),
                None => None,
            };
            Ok(Responses::new(record_to_api(&record, pin).or_internal()?))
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
    let layer = TenantPermissionLayer::<DevicesManage>::new(&state);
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
                .or_internal()?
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
                .or_internal()?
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
                            .or_internal()?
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
                    Ok(Responses::new(record_to_api(&record, None).or_internal()?))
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
    let layer = TenantPermissionLayer::<DevicesManage>::new(&state);
    DELETE_DEVICE.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let device_id = req.path.device.clone();
            let Some(entry) = state
                .depot
                .device_get_any(&tenant, &DeviceId::new(&device_id))
                .await
                .or_internal()?
            else {
                return Err(device_not_found());
            };
            let platform = match entry {
                StoredDevice::Android(_) => DepotDevicePlatform::Android,
                StoredDevice::Apple(_) => DepotDevicePlatform::Apple,
            };
            match state
                .depot
                .device_delete(&tenant, platform, &device_id)
                .await
                .or_internal()?
            {
                DeviceDeleteOutcome::Deleted => Ok(Responses::new(())),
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

pub fn parse_session_id(value: &str) -> Result<EnrollmentSessionId, String> {
    value.parse()
}
