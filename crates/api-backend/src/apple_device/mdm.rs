//! Apple MDM check-in, declarative management and command results.

use apple_dm_protocol::CheckinRequestAuthenticate;
use mttx_depot::{Apple, AppleStatus, Device, DeviceActionRecord, DeviceChange, DeviceState};

use super::*;
use crate::apple_deploy::BuiltManifest;
use crate::device_actions::{CommandKind, action_from_record, pin_purpose};

enum MdmMessage {
    Checkin(CheckinRequest),
    Results(CommandResults),
}

impl MdmMessage {
    fn claimed_udid(&self) -> Option<&str> {
        match self {
            Self::Checkin(request) => request.udid(),
            Self::Results(report) => report.udid.as_deref(),
        }
    }
}

pub(super) async fn mdm_response(
    state: Arc<ApiState>,
    headers: &HeaderMap,
    body: &[u8],
) -> Response<Body> {
    let caller = match verify_mdm(&state, headers, body).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let is_checkin = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/x-apple-aspen-mdm-checkin"));
    let message = if is_checkin {
        match CheckinRequest::from_plist(body) {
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
    let caller = match caller.claiming(message.claimed_udid()) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    if let MdmCaller::Enrolled {
        tenant,
        device,
        apple,
        ..
    } = &caller
    {
        let now = state.now();
        let _ = state
            .depot
            .device_action_complete_pending(tenant, device.id.as_str(), "sync", now)
            .await;
        if device.state == DeviceState::Enrolled && apple.facts.supervised.is_none() {
            let _ = ensure_device_information_queued(&state, tenant, device.id.as_str(), now).await;
        }
    }
    match message {
        MdmMessage::Checkin(request) => handle_checkin(state, caller, request).await,
        MdmMessage::Results(report) => handle_command_results(state, caller, report).await,
    }
}

async fn handle_authenticate(
    state: Arc<ApiState>,
    caller: &MdmCaller,
    message: CheckinRequestAuthenticate,
) -> Response<Body> {
    let tenant = caller.tenant().clone();
    let certificate = caller.certificate();
    let now = state.now();
    let Some(udid) = message.udid.clone() else {
        return problem(
            StatusCode::BAD_REQUEST,
            "missing-udid",
            "Authenticate is missing UDID",
        );
    };
    let binding = &certificate.binding;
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
    let device_limit =
        match crate::services::device_limit(&state, &tenant, tenant_max_devices(&config.config))
            .await
        {
            Ok(limit) => limit,
            Err(error) => return internal_error(error),
        };
    let new_device_id = format!(
        "apd_{}",
        mttx_domain::new_ulid(&*state.clock, &*state.entropy)
    );
    match state
        .depot
        .apple_device_authenticate(AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id,
            udid: udid.clone(),
            certificate_id: certificate.id.clone(),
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
        Ok(AppleAuthenticateOutcome::Authenticated(_)) => {
            crate::services::enrolled(&state, &tenant).await;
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

    ok()
}

async fn handle_checkin(
    state: Arc<ApiState>,
    caller: MdmCaller,
    request: CheckinRequest,
) -> Response<Body> {
    let (tenant, device, apple) = match &caller {
        MdmCaller::Enrolled {
            tenant,
            device,
            apple,
            ..
        } => (tenant, device, apple),
        MdmCaller::Enrolling { .. } => {
            return match request {
                CheckinRequest::Authenticate(message) => {
                    handle_authenticate(state, &caller, message).await
                }
                _ => unknown_device(),
            };
        }
    };
    let now = state.now();
    match request {
        CheckinRequest::Authenticate(message) => handle_authenticate(state, &caller, message).await,
        CheckinRequest::UserAuthenticate(message) => {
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
            match state
                .depot
                .apple_device_checkout(tenant, &device.id, now)
                .await
            {
                Ok(_) => ok(),
                Err(error) => internal_error(error),
            }
        }
        CheckinRequest::GetToken(_) => problem(
            StatusCode::BAD_REQUEST,
            "get-token-unsupported",
            "GetToken is not supported by this MDM server",
        ),
        CheckinRequest::TokenUpdate(message) => {
            let token = message.token.as_ref().to_vec();
            if let Some(user_id) = message.user_id.clone() {
                match state
                    .depot
                    .apple_user_channel_upsert(NewAppleUserChannel {
                        tenant_id: tenant.clone(),
                        device_id: device.id.to_string(),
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
                    Err(error) => internal_error(error),
                }
            } else {
                match state
                    .depot
                    .apple_device_token_update(
                        tenant,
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
                        if let Err(error) = ensure_device_information_queued(
                            &state,
                            tenant,
                            updated.id.as_str(),
                            now,
                        )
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
                    Ok(None) => unknown_device(),
                    Err(error) => internal_error(error),
                }
            }
        }
        CheckinRequest::DeclarativeManagement(message) => {
            declarative_management(&state, tenant, device, apple, message, now).await
        }
        CheckinRequest::GetBootstrapToken(_) => match apple.bootstrap_token.clone() {
            Some(bytes) => {
                let token = BootstrapToken {
                    bootstrap_token: plist::Data::new(bytes),
                };
                let mut out = Vec::new();
                match plist::to_writer_xml(&mut out, &token) {
                    Ok(()) => response(StatusCode::OK, "application/xml", out),
                    Err(error) => internal_error(error),
                }
            }
            None => ok(),
        },
        CheckinRequest::SetBootstrapToken(message) => {
            let token = message
                .bootstrap_token
                .as_ref()
                .map(|data| data.as_ref().to_vec());
            match state
                .depot
                .device_change(tenant, &device.id, DeviceChange::BootstrapToken(token), now)
                .await
            {
                Ok(_) => ok(),
                Err(error) => internal_error(error),
            }
        }
        CheckinRequest::Unknown(_) => problem(
            StatusCode::BAD_REQUEST,
            "unknown-checkin",
            "unknown check-in message type",
        ),
    }
}

async fn manifest_or_empty(
    state: &ApiState,
    tenant: &TenantId,
    apple: &Apple,
) -> Result<BuiltManifest, String> {
    if let Some(manifest) = active_manifest_for_device(state, tenant, apple).await? {
        return Ok(manifest);
    }
    let tenant_name = state
        .depot
        .tenant_get(tenant)
        .await
        .ok()
        .flatten()
        .map(|tenant| tenant.name)
        .unwrap_or_default();
    let facts = crate::apple_deploy::policy_facts(apple);
    let origin = state.base_url();
    Ok(build_manifest(
        &Default::default(),
        &facts,
        &tenant_name,
        origin,
    ))
}

async fn record_manifest_token(
    state: &ApiState,
    tenant: &TenantId,
    device: &Device,
    manifest: &BuiltManifest,
    now: Timestamp,
) -> Result<(), String> {
    let token =
        mttx_domain::Sha256::from_hex(&manifest.token).map_err(|error| error.to_string())?;
    state
        .depot
        .device_change(tenant, &device.id, DeviceChange::Manifest(token), now)
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

async fn declarative_management(
    state: &ApiState,
    tenant: &TenantId,
    device: &Device,
    apple: &Apple,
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
    let manifest = match manifest_or_empty(state, tenant, apple).await {
        Ok(manifest) => manifest,
        Err(error) => return internal_error(error),
    };
    match endpoint {
        endpoint @ ("tokens" | "declaration-items") => {
            if let Err(error) = record_manifest_token(state, tenant, device, &manifest, now).await {
                return internal_error(error);
            }
            match endpoint {
                "tokens" => json_response(
                    StatusCode::OK,
                    &TokensResponse {
                        sync_tokens: SynchronizationTokens {
                            declarations_token: manifest.token.clone(),
                            timestamp: now.to_string(),
                        },
                    },
                ),
                _ => json_response(StatusCode::OK, &manifest.declaration_items()),
            }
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
            let facts = facts_from_status_items(&apple.facts, &report.status_items);
            match state
                .depot
                .device_change(tenant, &device.id, DeviceChange::AppleFacts(facts), now)
                .await
            {
                Ok(_) => ok(),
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

async fn handle_command_results(
    state: Arc<ApiState>,
    caller: MdmCaller,
    report: CommandResults,
) -> Response<Body> {
    let MdmCaller::Enrolled {
        tenant,
        device,
        apple,
        ..
    } = caller
    else {
        return unknown_device();
    };
    let now = state.now();
    if let Some(supervised) = report
        .query_responses
        .as_ref()
        .and_then(|responses| responses.get("IsSupervised"))
        .and_then(|value| value.as_boolean())
    {
        let mut facts = apple.facts.clone();
        facts.supervised = Some(supervised);
        if let Err(error) = state
            .depot
            .device_change(&tenant, &device.id, DeviceChange::AppleFacts(facts), now)
            .await
        {
            return internal_error(error);
        }
    }
    let status = AppleStatus::parse(&report.status);
    if let Some(command_uuid) = report.command_uuid.as_deref() {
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
            .command_result(
                &tenant,
                device.id.as_str(),
                command_uuid,
                status,
                result,
                now,
            )
            .await
        {
            return internal_error(error);
        }
    }
    // The device is busy, so answer NotNow with an empty response; the
    // command is requeued for a later check-in.
    if status == AppleStatus::NotNow {
        return ok();
    }
    match state
        .depot
        .command_next(&tenant, device.id.as_str(), now)
        .await
    {
        Ok(Some(command)) => {
            let (request_type, data, extra) = match build_apple_command(&state, &apple, &command) {
                Ok(parts) => parts,
                Err(error) => return internal_error(error),
            };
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
        Ok(None) => {}
        Err(error) => return internal_error(error),
    }
    // A result with nothing left to send ends the session. Answering it with
    // another declaration sync would loop forever.
    if status != AppleStatus::Idle {
        return ok();
    }
    // No queued command: prompt the device to sync declarations.
    let manifest = match manifest_or_empty(&state, &tenant, &apple).await {
        Ok(manifest) => manifest,
        Err(error) => return internal_error(error),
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

type AppleCommandParts = (
    String,
    Option<plist::Data>,
    std::collections::BTreeMap<String, plist::Value>,
);

fn command_pin(state: &ApiState, command: &DeviceActionRecord) -> Result<Option<String>, String> {
    let Some(secret) = command.encrypted_secret.as_deref() else {
        return Ok(None);
    };
    state
        .crypto
        .decrypt_string(&pin_purpose(&command.id), secret)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn build_apple_command(
    state: &ApiState,
    apple: &Apple,
    command: &DeviceActionRecord,
) -> Result<AppleCommandParts, String> {
    let mut extra = std::collections::BTreeMap::new();
    let kind = CommandKind::parse(&command.action_type)
        .ok_or_else(|| format!("device command {} has unknown type", command.id))?;
    let action = match kind {
        CommandKind::DeviceInformation => {
            extra.insert(
                "Queries".to_owned(),
                plist::Value::Array(
                    DEVICE_INFORMATION_QUERIES
                        .iter()
                        .map(|query| plist::Value::String((*query).to_owned()))
                        .collect(),
                ),
            );
            return Ok(("DeviceInformation".to_owned(), None, extra));
        }
        CommandKind::Action(_) => action_from_record(command)?,
    };
    Ok(match action {
        DeviceActionType::Sync => {
            return Err("sync is not sent to Apple devices as a command".to_owned());
        }
        DeviceActionType::Unenroll => {
            extra.insert(
                "Identifier".to_owned(),
                plist::Value::String("app.mattrax.profile".to_owned()),
            );
            ("RemoveProfile".to_owned(), None, extra)
        }
        DeviceActionType::Wipe => {
            if let Some(pin) = command_pin(state, command)? {
                extra.insert("PIN".to_owned(), plist::Value::String(pin));
            }
            ("EraseDevice".to_owned(), None, extra)
        }
        DeviceActionType::Restart => ("RestartDevice".to_owned(), None, extra),
        DeviceActionType::Shutdown => ("ShutDownDevice".to_owned(), None, extra),
        DeviceActionType::Lock {
            message,
            phone_number,
        } => {
            if let Some(message) = message {
                extra.insert("Message".to_owned(), plist::Value::String(message));
            }
            if let Some(phone_number) = phone_number {
                extra.insert("PhoneNumber".to_owned(), plist::Value::String(phone_number));
            }
            if let Some(pin) = command_pin(state, command)? {
                extra.insert("PIN".to_owned(), plist::Value::String(pin));
            }
            ("DeviceLock".to_owned(), None, extra)
        }
        DeviceActionType::ClearPasscode => {
            extra.insert(
                "UnlockToken".to_owned(),
                plist::Value::Data(apple.unlock_token.clone().unwrap_or_default()),
            );
            ("ClearPasscode".to_owned(), None, extra)
        }
        DeviceActionType::EnableLostMode {
            message,
            phone_number,
            footnote,
        } => {
            if let Some(message) = message {
                extra.insert("Message".to_owned(), plist::Value::String(message));
            }
            if let Some(phone_number) = phone_number {
                extra.insert("PhoneNumber".to_owned(), plist::Value::String(phone_number));
            }
            if let Some(footnote) = footnote {
                extra.insert("Footnote".to_owned(), plist::Value::String(footnote));
            }
            ("EnableLostMode".to_owned(), None, extra)
        }
        DeviceActionType::DisableLostMode => ("DisableLostMode".to_owned(), None, extra),
        DeviceActionType::PlayLostModeSound => ("PlayLostModeSound".to_owned(), None, extra),
    })
}

pub(super) async fn asset_response(
    state: &ApiState,
    headers: &HeaderMap,
    policy: &str,
) -> Response<Body> {
    let caller = match verify_mdm(state, headers, &[]).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let MdmCaller::Enrolled { tenant, apple, .. } = caller else {
        return unknown_device();
    };
    let manifest = match active_manifest_for_device(state, &tenant, &apple).await {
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
    let bytes = match state.storage.get(&asset_key(&tenant, &asset.sha256)).await {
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
