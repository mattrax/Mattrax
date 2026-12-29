//! Admin API handlers for Android devices.

use mttx_authz::Authority;
use std::collections::BTreeMap;
use std::sync::Arc;

use android_dm_declarations::DeclarationState as EngineDeclarationState;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{CommandId, DeviceId, EnrollmentSessionId};
use mttx_api::{
    CANCEL_DEVICE_ACTION, CREATE_DEVICE_ACTION, Compliance, DELETE_DEVICE, DeclarationReport,
    DeclarationState, DeviceAction, DeviceActionKind, DeviceActionList, DeviceCertificateInfo,
    DeviceDetail, DeviceFacts, DeviceList, DeviceMode, DevicePlatform, DevicePlatformDetails,
    DeviceState, DeviceSummary, DevicesManage, DevicesRead, GET_DEVICE, GET_DEVICE_ACTION, Issue,
    LIST_DEVICE_ACTIONS, LIST_DEVICES,
};
use mttx_depot::{
    Android, CommandState, Device, DeviceActionCancelOutcome, DeviceActionCreateOutcome,
    DeviceActionCursor, DeviceActionListFilter, DeviceActionRecord, DeviceActionRequest,
    DeviceDeleteOutcome, DeviceListFilter, Platform,
};
use mttx_domain::TenantId;
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::http::device_actions::{
    action_parameters, available_actions, capabilities, check_action, pin_purpose, record_to_api,
};
use crate::http::platform::apple_device::ensure_device_information_queued;
use crate::http::sign_in::auth::TenantLayer;
use crate::http_util::OrInternal as _;
use crate::http_util::problem;
use crate::state::ApiState;
use mttx_api::Grant;
use mttx_authz::Granted;

pub fn devices(state: Arc<ApiState>, authority: Authority) -> Group<Devices> {
    Group::<Devices>::new()
        .annotate(OpenAPI::Description(
            "View managed devices and create, inspect or cancel their actions.",
        ))
        .with(list_devices(Arc::clone(&state), authority.clone()))
        .with(get_device(Arc::clone(&state), authority.clone()))
        .with(delete_device(Arc::clone(&state), authority.clone()))
        .with(create_action(Arc::clone(&state), authority.clone()))
        .with(list_device_actions(Arc::clone(&state), authority.clone()))
        .with(get_action(Arc::clone(&state), authority.clone()))
        .with(cancel_action(state, authority.clone()))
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

fn declaration_reports(android: &Android) -> Vec<DeclarationReport> {
    android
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

fn pending_of(counts: &BTreeMap<DeviceId, u32>, device_id: &DeviceId) -> u32 {
    counts.get(device_id).copied().unwrap_or(0)
}

/// Whether the device has what Mattrax expects of it, and what is missing.
fn compliance(device: &Device, desired_manifest: Option<&mttx_domain::Sha256>) -> Compliance {
    let mut issues = Vec::new();
    match &device.platform {
        Platform::Android(android) => {
            let manifest_ok = match (desired_manifest, device.manifest_token.as_ref()) {
                (Some(desired), Some(reported)) => desired == reported,
                (None, _) => true,
                (Some(_), None) => false,
            };
            if !manifest_ok {
                issues.push(Issue::error(
                    "manifest-outdated",
                    "/platform_details/manifest_token".to_owned(),
                    "the device has not reported the active deployment's manifest".to_owned(),
                ));
            }
            for (index, status) in android.statuses.iter().enumerate() {
                match &status.state {
                    EngineDeclarationState::Failed { code } => issues.push(Issue::error(
                        "declaration-failed",
                        format!("/declarations/{index}"),
                        code.clone(),
                    )),
                    EngineDeclarationState::Unsupported { reason } => issues.push(Issue::error(
                        "declaration-unsupported",
                        format!("/declarations/{index}"),
                        reason.clone(),
                    )),
                    _ => {}
                }
            }
        }
        Platform::Apple(_) => {
            if device.manifest_token.is_none() {
                issues.push(Issue::error(
                    "manifest-missing",
                    String::new(),
                    "the device has not reported a manifest yet".to_owned(),
                ));
            }
        }
    }
    Compliance {
        converged: issues.is_empty(),
        issues,
    }
}

/// The admin view of a device. Lists use its summary.
fn device_view(
    device: &Device,
    desired_manifest: Option<&mttx_domain::Sha256>,
    pending_actions: u32,
    certificate: Option<DeviceCertificateInfo>,
) -> DeviceDetail {
    let (platform, facts, platform_details, declarations, last_error, name) = match &device.platform
    {
        Platform::Android(android) => (
            DevicePlatform::Android,
            DeviceFacts {
                os: Some("android".to_owned()),
                os_version: android.facts.os_version.clone(),
                model: None,
                serial_number: None,
            },
            DevicePlatformDetails::Android {
                mode: mode_to_wire(android.mode),
                sdk_int: android.facts.sdk_int,
                management_mode: android
                    .facts
                    .management_mode
                    .map(|mode| mode.as_str().to_owned()),
                capabilities: android.facts.capabilities.iter().cloned().collect(),
                manifest_token: device.manifest_token.clone(),
                desired_manifest_token: desired_manifest.cloned(),
            },
            declaration_reports(android),
            android.last_error.clone(),
            None,
        ),
        Platform::Apple(apple) => (
            DevicePlatform::Apple,
            crate::http::platform::apple_device::view::device_facts(apple),
            crate::http::platform::apple_device::view::device_platform_details(apple),
            Vec::new(),
            None,
            apple.facts.device_name.clone(),
        ),
    };
    DeviceDetail {
        summary: DeviceSummary {
            id: device.id.clone(),
            platform,
            state: device.state,
            enrolled_at: device.enrolled_at,
            last_check_in_at: device.last_check_in_at,
            compliance: compliance(device, desired_manifest),
            pending_actions,
            last_error,
            name,
        },
        facts,
        platform_details,
        declarations,
        certificate,
        user: device_user_view(device.enrolled_user.as_ref()),
        available_actions: available_actions(&capabilities(device)),
        removable: !mttx_domain::still_managed(platform, device.state),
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

async fn desired_manifest_token<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Option<mttx_domain::Sha256>, ruse::Errors<L>> {
    let Some(tenant_record) = state.store.depot.tenant_get(tenant).await.or_internal()? else {
        return Ok(None);
    };
    let Some(deployment) = tenant_record.active_deployment else {
        return Ok(None);
    };
    crate::deploy::android_deploy::deployment_manifest_token(&state.deploy(), tenant, &deployment)
        .await
        .or_internal()
}

/// The admin view of a device, with the deployment and certificate it is compared against.
async fn load_detail<L: ruse::ResponseSet>(
    state: &ApiState,
    grant: &Grant<DevicesRead>,
    device: &Device,
) -> Result<DeviceDetail, ruse::Errors<L>> {
    let tenant = grant.tenant();
    let counts = state
        .store
        .depot
        .device_action_pending_counts(grant, std::slice::from_ref(&device.id))
        .await
        .or_internal()?;
    let pending = pending_of(&counts, &device.id);
    let (desired, certificate) = match &device.platform {
        Platform::Android(_) => (desired_manifest_token(state, tenant).await?, None),
        Platform::Apple(apple) => match &apple.certificate_id {
            Some(id) => (
                None,
                state
                    .store
                    .depot
                    .apple_certificate_get(tenant, id)
                    .await
                    .or_internal()?
                    .map(|cert| DeviceCertificateInfo {
                        certificate_id: cert.id,
                        serial: cert.serial,
                        issued_at: cert.issued_at,
                        expires_at: cert.expires_at,
                        revoked_at: cert.revoked_at,
                    }),
            ),
            None => (None, None),
        },
    };
    Ok(device_view(device, desired.as_ref(), pending, certificate))
}

fn list_devices(state: Arc<ApiState>, authority: Authority) -> Handled<Devices> {
    let layer = TenantLayer::<DevicesRead>::new(&state, &authority);
    LIST_DEVICES.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DevicesRead> = req.provided.get();
            let query = req.query;
            let limit = query.limit.unwrap_or(20).clamp(1, 100);
            let cursor = match query.cursor.clone() {
                Some(cursor) => Some(cursor.parse::<DeviceId>().map_err(|error| {
                    problem(StatusCode::BAD_REQUEST, "invalid-cursor", error.to_string())
                })?),
                None => None,
            };
            let filter = DeviceListFilter {
                platform: query.platform,
                mode: query.mode.map(mode_from_wire),
                state: query.state,
                search: query.search.clone(),
                limit,
                cursor,
            };
            let page = state
                .store
                .depot
                .device_list(grant, filter)
                .await
                .or_internal()?;
            let desired = desired_manifest_token(&state, grant.tenant()).await?;
            let device_ids: Vec<DeviceId> =
                page.items.iter().map(|device| device.id.clone()).collect();
            let counts = state
                .store
                .depot
                .device_action_pending_counts(grant, &device_ids)
                .await
                .or_internal()?;
            let items = page
                .items
                .iter()
                .map(|device| {
                    device_view(
                        device,
                        desired.as_ref(),
                        pending_of(&counts, &device.id),
                        None,
                    )
                    .summary
                })
                .collect();
            Ok(Responses::new(DeviceList {
                items,
                next_cursor: page.next_cursor.map(|cursor| cursor.to_string()),
            }))
        }
    })
}

fn list_device_actions(state: Arc<ApiState>, authority: Authority) -> Handled<Devices> {
    let layer = TenantLayer::<DevicesRead>::new(&state, &authority);
    LIST_DEVICE_ACTIONS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DevicesRead> = req.provided.get();
            let device_id = req.path.device.clone();
            let query = req.query;
            let Some(bound) = state
                .store
                .depot
                .device_bind(grant, &device_id)
                .await
                .or_internal()?
            else {
                return Err(device_not_found());
            };
            let cursor = match query.cursor {
                Some(action_id) => {
                    let action_id = CommandId::parse(&action_id).map_err(|error| {
                        problem(StatusCode::BAD_REQUEST, "invalid-cursor", error.to_string())
                    })?;
                    let Some(record) = state
                        .store
                        .depot
                        .device_action_get(&bound, &action_id)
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
                .store
                .depot
                .device_action_page(
                    &bound,
                    DeviceActionListFilter {
                        state: query.state,
                        limit: query.limit.unwrap_or(20).clamp(1, 100),
                        cursor,
                    },
                )
                .await
                .or_internal()?;
            Ok(Responses::new(DeviceActionList {
                items: action_views(&page.items)?,
                next_cursor: page.next_cursor.map(|id| id.to_string()),
            }))
        }
    })
}

fn get_device(state: Arc<ApiState>, authority: Authority) -> Handled<Devices> {
    let layer = TenantLayer::<DevicesRead>::new(&state, &authority);
    GET_DEVICE.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DevicesRead> = req.provided.get();
            let id = req.path.device.clone();
            let Some(bound) = state
                .store
                .depot
                .device_bind(grant, &id)
                .await
                .or_internal()?
            else {
                return Err(device_not_found());
            };
            Ok(Responses::new(
                load_detail(&state, grant, bound.scope().resource()).await?,
            ))
        }
    })
}

fn device_not_found<L: ruse::ResponseSet>() -> ruse::Errors<L> {
    problem(
        StatusCode::NOT_FOUND,
        "device-not-found",
        "no device with this ID in this tenant",
    )
}

fn action_not_found<L: ruse::ResponseSet>() -> ruse::Errors<L> {
    problem(
        StatusCode::NOT_FOUND,
        "action-not-found",
        "no action with this ID on this device",
    )
}

fn action_pending<L: ruse::ResponseSet>(record: &DeviceActionRecord) -> ruse::Errors<L> {
    problem(
        StatusCode::CONFLICT,
        "action-pending",
        format!(
            "an '{}' action is already pending for the device (action {})",
            record.action_type.as_str(),
            record.id
        ),
    )
}

fn create_action(state: Arc<ApiState>, authority: Authority) -> Handled<Devices> {
    let layer = TenantLayer::<DevicesManage>::new(&state, &authority);
    CREATE_DEVICE_ACTION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DevicesManage> = req.provided.get();
            let tenant = grant.tenant().clone();
            let device_id = req.path.device.clone();
            let action_type = req.payload;
            let kind = action_type.kind();
            let now = state.now();
            let parameters = action_parameters(&action_type).or_internal()?;

            let Some(bound) = state
                .store
                .depot
                .device_bind(grant, &device_id)
                .await
                .or_internal()?
            else {
                return Err(device_not_found());
            };
            let entry = bound.scope().resource().clone();

            match &entry.platform {
                Platform::Android(_) => {
                    let device = entry;
                    let caps = capabilities(&device);
                    check_action(&caps, &action_type).map_err(|why| {
                        problem(StatusCode::CONFLICT, "action-unsupported", why.to_string())
                    })?;
                    let outcome = state
                        .store
                        .depot
                        .device_action_request(
                            &bound,
                            DeviceActionRequest {
                                id: state.new_id::<CommandId>(),
                                action: action_type,
                                parameters,
                                encrypted_secret: None,
                                requested_at: now,
                            },
                        )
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
                Platform::Apple(_) => {
                    let apple = entry;
                    let mut refresh_queued = false;
                    if apple.state == DeviceState::Enrolled
                        && apple
                            .apple()
                            .is_some_and(|apple| apple.facts.supervised.is_none())
                    {
                        refresh_queued = ensure_device_information_queued(&state, &bound, now)
                            .await
                            .or_internal()?;
                    }
                    let caps = capabilities(&apple);
                    if let Err(why) = check_action(&caps, &action_type) {
                        if refresh_queued {
                            let push_state = Arc::clone(&state);
                            let push_tenant = tenant.clone();
                            let refresh_device = apple.clone();
                            state.spawn(async move {
                                let _ = crate::jobs::apple_push::push_device(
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
                            why.to_string(),
                        ));
                    }
                    let needs_pin = matches!(kind, DeviceActionKind::Lock | DeviceActionKind::Wipe)
                        && caps.os == Some(apple_dm_policy::Os::Macos);
                    let pin = needs_pin.then(|| {
                        crate::identity::tokens::generate_login_code(&*state.time.entropy)
                    });
                    let action_id = state.new_id::<CommandId>();
                    let encrypted_secret = match &pin {
                        Some(pin) => Some(
                            state
                                .secrets
                                .crypto
                                .encrypt_string(&pin_purpose(&action_id), pin)
                                .or_internal()?,
                        ),
                        None => None,
                    };
                    let outcome = state
                        .store
                        .depot
                        .device_action_request(
                            &bound,
                            DeviceActionRequest {
                                id: action_id.clone(),
                                action: action_type,
                                parameters,
                                encrypted_secret,
                                requested_at: now,
                            },
                        )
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
                    if kind == DeviceActionKind::Sync {
                        ensure_device_information_queued(&state, &bound, now)
                            .await
                            .or_internal()?;
                    }
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    let sync_action = (kind == DeviceActionKind::Sync).then(|| record.id.clone());
                    state.spawn(async move {
                        match sync_action {
                            Some(action_id) => {
                                crate::jobs::apple_push::push_sync(
                                    &push_state,
                                    &push_tenant,
                                    &apple,
                                    &action_id,
                                )
                                .await;
                            }
                            None => {
                                let _ = crate::jobs::apple_push::push_device(
                                    &push_state,
                                    &push_tenant,
                                    &apple,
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

fn get_action(state: Arc<ApiState>, authority: Authority) -> Handled<Devices> {
    let layer = TenantLayer::<DevicesManage>::new(&state, &authority);
    GET_DEVICE_ACTION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DevicesManage> = req.provided.get();
            let device_id = req.path.device.clone();
            let Some(bound) = state
                .store
                .depot
                .device_bind(grant, &device_id)
                .await
                .or_internal()?
            else {
                return Err(device_not_found());
            };
            let Some(record) = state
                .store
                .depot
                .device_action_get(&bound, &req.path.action)
                .await
                .or_internal()?
            else {
                return Err(action_not_found());
            };
            let pin = match &record.encrypted_secret {
                Some(secret) => Some(
                    state
                        .secrets
                        .crypto
                        .decrypt_string(&pin_purpose(&record.id), secret)
                        .or_internal()?,
                ),
                None => None,
            };
            if pin.is_some() {
                state
                    .store
                    .depot
                    .device_action_pin_read(&bound, &record.id)
                    .await
                    .or_internal()?;
            }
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

fn cancel_action(state: Arc<ApiState>, authority: Authority) -> Handled<Devices> {
    let layer = TenantLayer::<DevicesManage>::new(&state, &authority);
    CANCEL_DEVICE_ACTION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DevicesManage> = req.provided.get();
            let device_id = req.path.device.clone();
            let action_id = req.path.action.clone();
            let now = state.now();
            let Some(bound) = state
                .store
                .depot
                .device_bind(grant, &device_id)
                .await
                .or_internal()?
            else {
                return Err(device_not_found());
            };
            match state
                .store
                .depot
                .device_action_cancel(&bound, &action_id, now)
                .await
                .or_internal()?
            {
                DeviceActionCancelOutcome::Cancelled(record) => {
                    Ok(Responses::new(record_to_api(&record, None).or_internal()?))
                }
                DeviceActionCancelOutcome::NotFound => Err(action_not_found()),
                DeviceActionCancelOutcome::InvalidState(record) => Err(match record.state {
                    CommandState::Acknowledged => problem(
                        StatusCode::CONFLICT,
                        "action-already-delivered",
                        "the device is already carrying out the action",
                    ),
                    CommandState::Completed => action_already_delivered(),
                    CommandState::Failed => problem(
                        StatusCode::CONFLICT,
                        "action-not-cancellable",
                        "the action has already failed",
                    ),
                    CommandState::Cancelled => problem(
                        StatusCode::CONFLICT,
                        "action-not-cancellable",
                        "the action has already been cancelled",
                    ),
                    CommandState::Queued | CommandState::Delivered | CommandState::Deferred => {
                        problem(
                            StatusCode::CONFLICT,
                            "action-not-cancellable",
                            "the action cannot be cancelled",
                        )
                    }
                }),
            }
        }
    })
}

fn delete_device(state: Arc<ApiState>, authority: Authority) -> Handled<Devices> {
    let layer = TenantLayer::<DevicesManage>::new(&state, &authority);
    DELETE_DEVICE.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DevicesManage> = req.provided.get();
            let device_id = req.path.device.clone();
            let Some(bound) = state
                .store
                .depot
                .device_bind(grant, &device_id)
                .await
                .or_internal()?
            else {
                return Err(device_not_found());
            };
            match state
                .store
                .depot
                .device_delete(&bound)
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
    value
        .parse()
        .map_err(|error: mttx_domain::ParseError| error.to_string())
}
