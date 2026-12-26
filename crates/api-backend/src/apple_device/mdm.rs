//! Apple MDM check-in, declarative management and command results.

use super::*;

enum MdmMessage {
    Checkin(CheckinRequest),
    Results(CommandResults),
}

pub(super) async fn mdm_response(
    state: Arc<ApiState>,
    headers: &HeaderMap,
    body: &[u8],
) -> Response<Body> {
    let verified = match verify_mdm(&state, headers, body).await {
        Ok(verified) => verified,
        Err(response) => return response,
    };
    let is_checkin = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/x-apple-aspen-mdm-checkin"));
    let message = if is_checkin {
        match plist::from_bytes::<CheckinRequest>(body) {
            Ok(request) => MdmMessage::Checkin(request),
            Err(error) => {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "invalid-checkin",
                    format!("could not decode check-in request: {error}"),
                );
            }
        }
    } else {
        match plist::from_bytes::<CommandResults>(body) {
            Ok(report) => MdmMessage::Results(report),
            Err(error) => {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "invalid-command-result",
                    format!("could not decode command result: {error}"),
                );
            }
        }
    };
    if let Some(device) = &verified.device {
        let claimed = match &message {
            MdmMessage::Checkin(request) => request.udid(),
            MdmMessage::Results(report) => report.udid.as_deref(),
        };
        if claimed != Some(device.udid.as_str()) {
            return problem(
                StatusCode::FORBIDDEN,
                "certificate-mismatch",
                "the certificate belongs to a different device",
            );
        }
        let now = state.now();
        let _ = state
            .depot
            .device_action_complete_pending(
                &verified.tenant,
                &device.id,
                mttx_depot::DevicePlatform::Apple,
                "sync",
                now,
            )
            .await;
        if device.state == AppleDeviceState::Enrolled && device.supervised.is_none() {
            let _ =
                ensure_device_information_queued(&state, &verified.tenant, &device.id, now).await;
        }
    }
    match message {
        MdmMessage::Checkin(request) => handle_checkin(state, verified, request).await,
        MdmMessage::Results(report) => handle_command_results(state, verified, report).await,
    }
}

pub(super) async fn handle_checkin(
    state: Arc<ApiState>,
    verified: VerifiedMdm,
    request: CheckinRequest,
) -> Response<Body> {
    let tenant = verified.tenant.clone();
    let now = state.now();
    match request {
        CheckinRequest::Authenticate(message) => {
            let Some(udid) = message.udid.clone() else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "missing-udid",
                    "Authenticate is missing UDID",
                );
            };
            let binding = &verified.certificate.binding;
            if udid != binding.udid
                || message.serial_number.as_deref() != Some(binding.serial_number.as_str())
            {
                return problem(
                    StatusCode::FORBIDDEN,
                    "certificate-mismatch",
                    "the certificate was issued to a different device",
                );
            }
            let config = match enrollment_config(&state, &tenant).await {
                Ok(config) => config,
                Err(response) => return response,
            };
            let device_limit = match crate::services::device_limit(
                &state,
                &tenant,
                tenant_max_devices(&config.config),
            )
            .await
            {
                Ok(limit) => limit,
                Err(error) => return internal_error(error),
            };
            let new_device_id = format!(
                "apd_{}",
                mttx_domain::new_ulid(&*state.clock, &*state.entropy)
            );
            let device = match state
                .depot
                .apple_device_authenticate(AppleAuthenticateInput {
                    tenant_id: tenant.clone(),
                    new_device_id,
                    udid: udid.clone(),
                    certificate_id: verified.certificate.id.clone(),
                    tenant_max_devices: device_limit,
                    device_name: message.device_name.clone(),
                    model: message.model.clone().or(message.model_name.clone()),
                    model_identifier: message.model.clone(),
                    product_name: message.product_name.clone(),
                    os_version: message.os_version.clone(),
                    build_version: message.build_version.clone(),
                    serial_number: message.serial_number.clone(),
                    now,
                })
                .await
            {
                Ok(AppleAuthenticateOutcome::Authenticated(device)) => {
                    crate::services::enrolled(&state, &tenant).await;
                    *device
                }
                Ok(AppleAuthenticateOutcome::CertificateBoundToAnotherDevice) => {
                    return problem(
                        StatusCode::FORBIDDEN,
                        "certificate-mismatch",
                        "the certificate belongs to a different device",
                    );
                }
                Ok(AppleAuthenticateOutcome::SerialNumberMismatch) => {
                    return problem(
                        StatusCode::FORBIDDEN,
                        "serial-number-mismatch",
                        "the device is enrolled with a different serial number",
                    );
                }
                Ok(AppleAuthenticateOutcome::DeviceLimitReached) => {
                    return problem(
                        StatusCode::FORBIDDEN,
                        "device-limit-reached",
                        "the tenant has reached its device limit",
                    );
                }
                Err(error) => return internal_error(error),
            };

            let facts = device_facts_from_auth(
                message.product_name.as_deref(),
                message.os_version.as_deref(),
                message.model.as_deref().or(message.model_name.as_deref()),
                message.serial_number.as_deref(),
                &udid,
            );
            let facts_json = match serde_json::to_string(&facts) {
                Ok(facts) => facts,
                Err(error) => return internal_error(error),
            };
            if let Err(error) = state
                .depot
                .apple_device_set_facts(
                    &tenant,
                    &device.id,
                    &facts_json,
                    device.manifest_token.as_ref(),
                    now,
                )
                .await
            {
                return internal_error(error);
            }
            ok()
        }
        CheckinRequest::UserAuthenticate(message) => {
            if verified.device.is_none() {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            }
            if message.digest_response.is_empty() {
                response(
                    StatusCode::OK,
                    "application/xml",
                    EMPTY_DIGEST_CHALLENGE.as_bytes().to_vec(),
                )
            } else {
                ok()
            }
        }
        CheckinRequest::CheckOut(_) => {
            if let Some(device) = verified.device {
                match state
                    .depot
                    .apple_device_checkout(&tenant, &device.id, now)
                    .await
                {
                    Ok(_) => {
                        if let Err(error) = state
                            .depot
                            .apple_certificate_revoke_for_device(&tenant, &device.id, now)
                            .await
                        {
                            return internal_error(error);
                        }
                        ok()
                    }
                    Err(error) => problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    ),
                }
            } else {
                problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                )
            }
        }
        CheckinRequest::GetToken(_) => problem(
            StatusCode::BAD_REQUEST,
            "get-token-unsupported",
            "GetToken is not supported by this MDM server",
        ),
        CheckinRequest::TokenUpdate(message) => {
            let Some(device) = verified.device else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            };
            let token = message.token.as_ref().to_vec();
            if let Some(user_id) = message.user_id.clone() {
                match state
                    .depot
                    .apple_user_channel_upsert(NewAppleUserChannel {
                        tenant_id: tenant.clone(),
                        device_id: device.id.clone(),
                        user_id: user_id.clone(),
                        user_short_name: message.user_short_name.clone(),
                        user_long_name: message.user_long_name.clone(),
                        topic: Some(message.topic.clone()),
                        push_token: Some(token.clone()),
                        push_magic: Some(message.push_magic.clone()),
                        configured: message
                            .awaiting_configuration
                            .map(|value| !value)
                            .unwrap_or(true),
                        now,
                    })
                    .await
                {
                    Ok(channel) => {
                        let task_state = Arc::clone(&state);
                        let tenant = tenant.clone();
                        state.spawn(async move {
                            apple_push::push_user_channel(
                                &task_state,
                                &tenant,
                                &channel.device_id,
                                &channel.user_id,
                                channel.push_token.as_deref(),
                                channel.push_magic.as_deref(),
                            )
                            .await;
                        });
                        ok()
                    }
                    Err(error) => problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    ),
                }
            } else {
                match state
                    .depot
                    .apple_device_token_update(
                        &tenant,
                        &device.id,
                        AppleTokenUpdateInput {
                            topic: message.topic.clone(),
                            token: token.clone(),
                            push_magic: message.push_magic.clone(),
                            unlock_token: message
                                .unlock_token
                                .as_ref()
                                .map(|data| data.as_ref().to_vec()),
                            awaiting_configuration: message.awaiting_configuration,
                            now,
                        },
                    )
                    .await
                {
                    Ok(Some(updated)) => {
                        if let Err(error) =
                            ensure_device_information_queued(&state, &tenant, &updated.id, now)
                                .await
                        {
                            tracing::error!(%error, "apple device information queue failed");
                        }
                        let task_state = Arc::clone(&state);
                        let tenant = tenant.clone();
                        state.spawn(async move {
                            let _ = apple_push::push_device(&task_state, &tenant, &updated).await;
                        });
                        ok()
                    }
                    Ok(None) => problem(
                        StatusCode::BAD_REQUEST,
                        "unknown-device",
                        "device is not enrolled",
                    ),
                    Err(error) => problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    ),
                }
            }
        }
        CheckinRequest::DeclarativeManagement(message) => {
            let Some(device) = verified.device else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            };
            declarative_management(&state, &tenant, &device, message, now).await
        }
        CheckinRequest::GetBootstrapToken(_) => {
            let Some(device) = verified.device else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            };
            match device.bootstrap_token {
                Some(bytes) => {
                    let token = BootstrapToken {
                        bootstrap_token: plist::Data::new(bytes),
                    };
                    let mut out = Vec::new();
                    match plist::to_writer_xml(&mut out, &token) {
                        Ok(()) => response(StatusCode::OK, "application/xml", out),
                        Err(error) => problem(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "internal-error",
                            error.to_string(),
                        ),
                    }
                }
                None => ok(),
            }
        }
        CheckinRequest::SetBootstrapToken(message) => {
            let Some(device) = verified.device else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                );
            };
            let token = message
                .bootstrap_token
                .as_ref()
                .map(|data| data.as_ref().to_vec());
            match state
                .depot
                .apple_device_set_bootstrap_token(&tenant, &device.id, token, now)
                .await
            {
                Ok(_) => ok(),
                Err(error) => problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal-error",
                    error.to_string(),
                ),
            }
        }
        CheckinRequest::Unknown(_) => problem(
            StatusCode::BAD_REQUEST,
            "unknown-checkin",
            "unknown check-in message type",
        ),
    }
}

pub(super) async fn declarative_management(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    message: apple_dm_protocol::CheckinRequestDeclarativeManagement,
    now: Timestamp,
) -> Response<Body> {
    let endpoint = message.endpoint.as_str();
    if message.user_id.is_some() {
        return match endpoint {
            "status" => ok(),
            "tokens" => json_response(
                StatusCode::OK,
                &TokensResponse {
                    sync_tokens: SynchronizationTokens {
                        declarations_token: "unmanageduser".to_owned(),
                        timestamp: now.to_string(),
                    },
                },
            ),
            "declaration-items" => json_response(
                StatusCode::OK,
                &DeclarationItemsResponse {
                    declarations_token: "unmanageduser".to_owned(),
                    declarations: apple_dm_protocol::ManifestDeclarationItems {
                        activations: Vec::new(),
                        assets: Vec::new(),
                        configurations: Vec::new(),
                        management: Vec::new(),
                    },
                },
            ),
            _ => problem(
                StatusCode::NOT_FOUND,
                "not-found",
                "unknown declarative management endpoint",
            ),
        };
    }
    let manifest = match active_manifest_for_device(state, tenant, device).await {
        Ok(Some(manifest)) => manifest,
        Ok(None) => {
            let tenant_record = match state.depot.tenant_get(tenant).await {
                Ok(Some(record)) => record,
                Ok(None) => {
                    return problem(
                        StatusCode::NOT_FOUND,
                        "tenant-not-found",
                        "tenant not found",
                    );
                }
                Err(error) => return internal_error(error),
            };
            let facts = facts_from_record(device);
            let origin = state.management_url(&tenant_record);
            build_manifest(&Default::default(), &facts, &tenant_record.name, &origin)
        }
        Err(error) => {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error);
        }
    };
    match endpoint {
        "tokens" => {
            let token = match mttx_domain::Sha256::from_hex(&manifest.token) {
                Ok(token) => token,
                Err(error) => return internal_error(error),
            };
            if let Err(error) = state
                .depot
                .apple_device_set_manifest(tenant, &device.id, &token, now)
                .await
            {
                return internal_error(error);
            }
            json_response(
                StatusCode::OK,
                &TokensResponse {
                    sync_tokens: SynchronizationTokens {
                        declarations_token: manifest.token.clone(),
                        timestamp: now.to_string(),
                    },
                },
            )
        }
        "declaration-items" => {
            let token = match mttx_domain::Sha256::from_hex(&manifest.token) {
                Ok(token) => token,
                Err(error) => return internal_error(error),
            };
            if let Err(error) = state
                .depot
                .apple_device_set_manifest(tenant, &device.id, &token, now)
                .await
            {
                return internal_error(error);
            }
            json_response(StatusCode::OK, &manifest.declaration_items())
        }
        "status" => {
            let Some(data) = message.data else {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "missing-data",
                    "status report has no data",
                );
            };
            let report: StatusReport = match serde_json::from_slice(data.as_ref()) {
                Ok(report) => report,
                Err(error) => {
                    return problem(
                        StatusCode::BAD_REQUEST,
                        "invalid-status",
                        format!("could not parse status report: {error}"),
                    );
                }
            };
            let existing = facts_from_record(device);
            let facts = facts_from_status_items(&existing, &report.status_items);
            let supervised = supervised_from_status_items(&report.status_items);
            let facts_json = match serde_json::to_string(&facts) {
                Ok(facts) => facts,
                Err(error) => return internal_error(error),
            };
            match state
                .depot
                .apple_device_set_facts(
                    tenant,
                    &device.id,
                    &facts_json,
                    device.manifest_token.as_ref(),
                    now,
                )
                .await
            {
                Ok(_) => {
                    if let Some(supervised) = supervised
                        && let Err(error) = state
                            .depot
                            .apple_device_set_supervised(tenant, &device.id, supervised, now)
                            .await
                    {
                        return internal_error(error);
                    }
                    ok()
                }
                Err(error) => internal_error(error),
            }
        }
        endpoint if endpoint.starts_with("declaration/") => {
            let rest = endpoint.strip_prefix("declaration/").unwrap_or_default();
            let Some((kind, identifier)) = rest.split_once('/') else {
                return problem(
                    StatusCode::NOT_FOUND,
                    "not-found",
                    "invalid declaration path",
                );
            };
            match manifest.declaration(kind, identifier) {
                Some(declaration) => json_response(StatusCode::OK, &declaration),
                None => problem(StatusCode::NOT_FOUND, "not-found", "declaration not found"),
            }
        }
        _ => problem(
            StatusCode::NOT_FOUND,
            "not-found",
            "unknown declarative management endpoint",
        ),
    }
}

pub(super) async fn handle_command_results(
    state: Arc<ApiState>,
    verified: VerifiedMdm,
    report: CommandResults,
) -> Response<Body> {
    let tenant = verified.tenant.clone();
    let Some(device) = verified.device else {
        return problem(
            StatusCode::BAD_REQUEST,
            "unknown-device",
            "device is not enrolled",
        );
    };
    let now = state.now();
    if let Some(supervised) = report
        .query_responses
        .as_ref()
        .and_then(|responses| responses.get("IsSupervised"))
        .and_then(|value| value.as_boolean())
        && let Err(error) = state
            .depot
            .apple_device_set_supervised(&tenant, &device.id, supervised, now)
            .await
    {
        return internal_error(error);
    }
    let status = report.status.as_str();
    let not_now = status.eq_ignore_ascii_case("NotNow");
    if let Some(command_uuid) = report.command_uuid.as_deref() {
        // Only accept a result for a command this device was actually sent.
        // Command UUIDs are not secret, so without this check one device could
        // complete or fail another device's command, such as a pending wipe.
        let command = match state.depot.apple_command_list(&tenant, &device.id).await {
            Ok(commands) => commands
                .into_iter()
                .find(|command| command.id == command_uuid && command.delivered_at.is_some()),
            Err(error) => return internal_error(error),
        };
        if let Some(command) = command {
            let result = if report.error_chain.is_empty() {
                None
            } else {
                match serde_json::to_string(&report.error_chain) {
                    Ok(result) => Some(result),
                    Err(error) => return internal_error(error),
                }
            };
            if let Err(error) = state
                .depot
                .apple_command_complete(&tenant, &command.id, status, result.as_deref(), now)
                .await
            {
                return internal_error(error);
            }
            let terminating = matches!(
                AppleCommandKind::parse(&command.command_type),
                Some(AppleCommandKind::Unenroll | AppleCommandKind::Wipe)
            );
            if status.eq_ignore_ascii_case("Acknowledged") {
                if terminating
                    && let Err(error) = state
                        .depot
                        .apple_device_set_state(
                            &tenant,
                            &device.id,
                            AppleDeviceState::Unenrolled,
                            now,
                        )
                        .await
                {
                    return internal_error(error);
                }
            } else if !not_now && terminating && device.state == AppleDeviceState::Unenrolling {
                let next_state = if device.enrolled_at.is_some() {
                    AppleDeviceState::Enrolled
                } else {
                    AppleDeviceState::Enrolling
                };
                if let Err(error) = state
                    .depot
                    .apple_device_set_state(&tenant, &device.id, next_state, now)
                    .await
                {
                    return internal_error(error);
                }
            }
        }
    }
    // The device is busy, so answer NotNow with an empty response; the
    // command is requeued for a later check-in.
    if not_now {
        return ok();
    }
    let idle = status.eq_ignore_ascii_case("Idle");
    if let Ok(Some(command)) = state
        .depot
        .apple_command_next(&tenant, &device.id, now)
        .await
    {
        let (request_type, data, extra) =
            build_apple_command(&state, &tenant, &device, &command, now).await;
        let output = Command {
            command_uuid: command.id,
            command: CommandCommand {
                request_type,
                data,
                extra,
            },
        };
        return plist_response(&output);
    }
    // A result with nothing left to send ends the session. Answering it with
    // another declaration sync would loop forever.
    if !idle {
        return ok();
    }
    // No queued command: prompt the device to sync declarations.
    let manifest = match active_manifest_for_device(&state, &tenant, &device).await {
        Ok(Some(manifest)) => manifest,
        _ => {
            let tenant_record = match state.depot.tenant_get(&tenant).await {
                Ok(Some(record)) => record,
                Ok(None) => {
                    return problem(
                        StatusCode::NOT_FOUND,
                        "tenant-not-found",
                        "tenant not found",
                    );
                }
                Err(error) => return internal_error(error),
            };
            let facts = facts_from_record(&device);
            let origin = state.management_url(&tenant_record);
            build_manifest(&Default::default(), &facts, &tenant_record.name, &origin)
        }
    };
    let payload = serde_json::json!({
        "SyncTokens": {
            "DeclarationsToken": manifest.token,
            "Timestamp": now.to_string(),
        }
    });
    let output = Command {
        command_uuid: format!(
            "cmd_{}",
            mttx_domain::new_ulid(&*state.clock, &*state.entropy)
        ),
        command: CommandCommand {
            request_type: "DeclarativeManagement".to_owned(),
            data: Some(plist::Data::new(
                serde_json::to_vec(&payload).unwrap_or_default(),
            )),
            extra: std::collections::BTreeMap::new(),
        },
    };
    plist_response(&output)
}

fn default_action_type(kind: AppleCommandKind) -> Option<DeviceActionType> {
    Some(match kind {
        AppleCommandKind::Unenroll => DeviceActionType::Unenroll,
        AppleCommandKind::Wipe => DeviceActionType::Wipe,
        AppleCommandKind::Restart => DeviceActionType::Restart,
        AppleCommandKind::Shutdown => DeviceActionType::Shutdown,
        AppleCommandKind::Lock => DeviceActionType::Lock {
            message: None,
            phone_number: None,
        },
        AppleCommandKind::ClearPasscode => DeviceActionType::ClearPasscode,
        AppleCommandKind::EnableLostMode => DeviceActionType::EnableLostMode {
            message: None,
            phone_number: None,
            footnote: None,
        },
        AppleCommandKind::DisableLostMode => DeviceActionType::DisableLostMode,
        AppleCommandKind::PlayLostModeSound => DeviceActionType::PlayLostModeSound,
        AppleCommandKind::Refresh | AppleCommandKind::DeviceInformation => return None,
    })
}

async fn apple_command_action(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    command: &AppleCommandRecord,
    kind: AppleCommandKind,
) -> (DeviceActionType, Option<String>) {
    if let Ok(Some(action)) = state
        .depot
        .device_action_get(tenant, &device.id, &command.id)
        .await
    {
        let action_type = action_from_record(&action)
            .unwrap_or_else(|_| default_action_type(kind).unwrap_or(DeviceActionType::Unenroll));
        let pin = action.encrypted_secret.as_ref().and_then(|secret| {
            state
                .crypto
                .decrypt_bytes(&pin_purpose(&action.id), secret)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
        });
        return (action_type, pin);
    }
    (
        default_action_type(kind).unwrap_or(DeviceActionType::Unenroll),
        None,
    )
}

async fn build_apple_command(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    command: &AppleCommandRecord,
    now: Timestamp,
) -> (
    String,
    Option<plist::Data>,
    std::collections::BTreeMap<String, plist::Value>,
) {
    let mut extra = std::collections::BTreeMap::new();
    let Some(kind) = AppleCommandKind::parse(&command.command_type) else {
        return (
            command.command_type.clone(),
            Some(plist::Data::new(command.payload.as_bytes().to_vec())),
            extra,
        );
    };
    match kind {
        AppleCommandKind::Unenroll => {
            extra.insert(
                "Identifier".to_owned(),
                plist::Value::String("app.mattrax.profile".to_owned()),
            );
            ("RemoveProfile".to_owned(), None, extra)
        }
        AppleCommandKind::Wipe => {
            let (_, pin) = apple_command_action(state, tenant, device, command, kind).await;
            if let Some(pin) = pin {
                extra.insert("PIN".to_owned(), plist::Value::String(pin));
            }
            ("EraseDevice".to_owned(), None, extra)
        }
        AppleCommandKind::Restart => ("RestartDevice".to_owned(), None, extra),
        AppleCommandKind::Shutdown => ("ShutDownDevice".to_owned(), None, extra),
        AppleCommandKind::Lock => {
            let (action_type, pin) =
                apple_command_action(state, tenant, device, command, kind).await;
            if let DeviceActionType::Lock {
                message,
                phone_number,
            } = action_type
            {
                if let Some(message) = message {
                    extra.insert("Message".to_owned(), plist::Value::String(message));
                }
                if let Some(phone_number) = phone_number {
                    extra.insert("PhoneNumber".to_owned(), plist::Value::String(phone_number));
                }
            }
            if let Some(pin) = pin {
                extra.insert("PIN".to_owned(), plist::Value::String(pin));
            }
            ("DeviceLock".to_owned(), None, extra)
        }
        AppleCommandKind::ClearPasscode => {
            extra.insert(
                "UnlockToken".to_owned(),
                plist::Value::Data(device.unlock_token.clone().unwrap_or_default()),
            );
            ("ClearPasscode".to_owned(), None, extra)
        }
        AppleCommandKind::EnableLostMode => {
            let (action_type, _) = apple_command_action(state, tenant, device, command, kind).await;
            if let DeviceActionType::EnableLostMode {
                message,
                phone_number,
                footnote,
            } = action_type
            {
                if let Some(message) = message {
                    extra.insert("Message".to_owned(), plist::Value::String(message));
                }
                if let Some(phone_number) = phone_number {
                    extra.insert("PhoneNumber".to_owned(), plist::Value::String(phone_number));
                }
                if let Some(footnote) = footnote {
                    extra.insert("Footnote".to_owned(), plist::Value::String(footnote));
                }
            }
            ("EnableLostMode".to_owned(), None, extra)
        }
        AppleCommandKind::DisableLostMode => ("DisableLostMode".to_owned(), None, extra),
        AppleCommandKind::PlayLostModeSound => ("PlayLostModeSound".to_owned(), None, extra),
        AppleCommandKind::DeviceInformation => {
            extra.insert(
                "Queries".to_owned(),
                plist::Value::Array(
                    DEVICE_INFORMATION_QUERIES
                        .iter()
                        .map(|query| plist::Value::String((*query).to_owned()))
                        .collect(),
                ),
            );
            ("DeviceInformation".to_owned(), None, extra)
        }
        AppleCommandKind::Refresh => {
            let tokens = match active_manifest_for_device(state, tenant, device).await {
                Ok(Some(manifest)) => manifest.token,
                _ => String::new(),
            };
            let payload = serde_json::json!({
                "SyncTokens": {
                    "DeclarationsToken": tokens,
                    "Timestamp": now.to_string(),
                }
            });
            (
                "DeclarativeManagement".to_owned(),
                Some(plist::Data::new(
                    serde_json::to_vec(&payload).unwrap_or_default(),
                )),
                extra,
            )
        }
    }
}

pub(super) fn plist_response<T: serde::Serialize>(value: &T) -> Response<Body> {
    let mut out = Vec::new();
    match plist::to_writer_xml(&mut out, value) {
        Ok(()) => response(StatusCode::OK, "application/xml", out),
        Err(error) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            error.to_string(),
        ),
    }
}

pub(super) async fn asset_response(
    state: &ApiState,
    headers: &HeaderMap,
    policy: &str,
) -> Response<Body> {
    let verified = match verify_mdm(state, headers, &[]).await {
        Ok(verified) => verified,
        Err(response) => return response,
    };
    let Some(device) = verified.device else {
        return problem(
            StatusCode::BAD_REQUEST,
            "unknown-device",
            "device is not enrolled",
        );
    };
    let manifest = match active_manifest_for_device(state, &verified.tenant, &device).await {
        Ok(Some(manifest)) => manifest,
        Ok(None) => {
            return problem(StatusCode::NOT_FOUND, "not-found", "asset not found");
        }
        Err(error) => {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error);
        }
    };
    let Some(asset) = manifest.asset_by_identifier(policy) else {
        return problem(StatusCode::NOT_FOUND, "not-found", "asset not found");
    };
    let bytes = match state
        .storage
        .get(&asset_key(&verified.tenant, &asset.sha256))
        .await
    {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return problem(
                StatusCode::NOT_FOUND,
                "not-found",
                "asset bytes are missing",
            );
        }
        Err(error) => return internal_error(error),
    };
    response(StatusCode::OK, &asset.content_type, bytes)
}
