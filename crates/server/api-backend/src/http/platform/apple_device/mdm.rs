//! Apple MDM check-in, declarative management and command results.
//!
//! Every check-in records exactly one `device.checkin` event. A check-in that changes state
//! records it in the depot's transaction with the change; one that changes nothing appends it.
//! A check-in that can't be recorded fails.

use mttx_authz::Authority;
use std::collections::BTreeMap;
use std::net::IpAddr;

use android_dm_protocol::CommandId;
use apple_dm_policy::DeclarationKind;
use apple_dm_protocol::{CheckinRequestAuthenticate, CommandResults, ErrorChain, StatusReport};
use mttx_depot::{
    Apple, AppleCommandReport, AppleStatus, DeviceActionRecord, DeviceChange, DeviceState,
};
use mttx_domain::audit::{CheckinMessage, DeclarationChange, DeviceError, Outcome};
use mttx_domain::{CommandKind, DeviceActionKind};

use super::*;
use crate::deploy::apple_deploy::BuiltManifest;
use crate::http::device_actions::{action_from_record, pin_purpose};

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

    fn checkin(&self) -> CheckinMessage {
        match self {
            Self::Checkin(request) => checkin_message(request),
            Self::Results(report) => results_message(report),
        }
    }
}

fn apple_other(message_type: &str) -> CheckinMessage {
    CheckinMessage::AppleOther {
        message_type: message_type.to_owned(),
    }
}

fn checkin_message(request: &CheckinRequest) -> CheckinMessage {
    match request {
        CheckinRequest::Authenticate(_) => CheckinMessage::AppleAuthenticate,
        CheckinRequest::TokenUpdate(_) => CheckinMessage::AppleTokenUpdate,
        CheckinRequest::CheckOut(_) => CheckinMessage::AppleCheckOut,
        CheckinRequest::UserAuthenticate(_) => CheckinMessage::AppleUserAuthenticate,
        CheckinRequest::DeclarativeManagement(message) => {
            CheckinMessage::AppleDeclarativeManagement {
                endpoint: message.endpoint.clone(),
            }
        }
        CheckinRequest::GetToken(_) => apple_other("GetToken"),
        CheckinRequest::GetBootstrapToken(_) => apple_other("GetBootstrapToken"),
        CheckinRequest::SetBootstrapToken(_) => apple_other("SetBootstrapToken"),
        CheckinRequest::Unknown(_) => apple_other("unknown"),
    }
}

fn results_message(report: &CommandResults) -> CheckinMessage {
    if AppleStatus::parse(&report.status) == AppleStatus::Idle {
        CheckinMessage::AppleIdle
    } else {
        apple_other("CommandResults")
    }
}

fn device_error(chain: &ErrorChain) -> DeviceError {
    DeviceError {
        domain: (!chain.error_domain.is_empty()).then(|| chain.error_domain.clone()),
        code: Some(chain.error_code.to_string()),
        message: chain
            .us_english_description
            .clone()
            .unwrap_or_else(|| chain.localized_description.clone()),
    }
}

/// The declarations a status report says the device processed, with the reasons the report
/// gives for any of them. A reason names its declaration in its details.
fn declaration_changes(report: &StatusReport) -> Vec<DeclarationChange> {
    let mut changes: BTreeMap<String, DeclarationChange> = BTreeMap::new();
    let items = report
        .status_items
        .get("management")
        .and_then(plist::Value::as_dictionary)
        .and_then(|management| management.get("declarations"))
        .and_then(plist::Value::as_array)
        .into_iter()
        .flatten();
    for item in items {
        let Some(item) = item.as_dictionary() else {
            continue;
        };
        let Some(identifier) = item.get("identifier").and_then(plist::Value::as_string) else {
            continue;
        };
        changes.insert(
            identifier.to_owned(),
            DeclarationChange {
                identifier: identifier.to_owned(),
                server_token: item
                    .get("server-token")
                    .and_then(plist::Value::as_string)
                    .map(str::to_owned),
                active: item.get("active").and_then(plist::Value::as_boolean),
                valid: item
                    .get("valid")
                    .and_then(plist::Value::as_string)
                    .map(str::to_owned),
                reasons: Vec::new(),
            },
        );
    }
    for error in &report.errors {
        for reason in &error.reasons {
            let identifier = reason
                .details
                .as_ref()
                .and_then(plist::Value::as_dictionary)
                .and_then(|details| details.get("identifier"))
                .and_then(plist::Value::as_string);
            let Some(change) = identifier.and_then(|identifier| changes.get_mut(identifier)) else {
                continue;
            };
            change.reasons.push(DeviceError {
                domain: None,
                code: Some(reason.code.clone()),
                message: reason
                    .description
                    .clone()
                    .unwrap_or_else(|| reason.code.clone()),
            });
        }
    }
    changes.into_values().collect()
}

pub(super) async fn mdm_response(
    state: Arc<ApiState>,
    headers: &HeaderMap,
    body: &[u8],
    peer: Option<IpAddr>,
    authority: Authority,
) -> Response<Body> {
    let origin = client_origin(peer, headers, &state.server.origin);
    let caller = match verify_mdm(&state, headers, body, origin, authority.clone()).await {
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
                let grant = caller.unbound(&authority);
                return refuse(
                    &state,
                    &grant,
                    apple_other("undecodable"),
                    StatusCode::BAD_REQUEST,
                    "invalid-checkin",
                    &format!("could not decode check-in request: {error}"),
                )
                .await;
            }
        }
    } else {
        match plist::from_bytes::<CommandResults>(body) {
            Ok(report) => MdmMessage::Results(report),
            Err(error) => {
                let grant = caller.unbound(&authority);
                return refuse(
                    &state,
                    &grant,
                    apple_other("undecodable"),
                    StatusCode::BAD_REQUEST,
                    "invalid-command-result",
                    &format!("could not decode command result: {error}"),
                )
                .await;
            }
        }
    };
    if !caller.claims(message.claimed_udid()) {
        let grant = caller.unbound(&authority);
        return refuse(
            &state,
            &grant,
            message.checkin(),
            StatusCode::FORBIDDEN,
            "certificate-mismatch",
            "the certificate belongs to a different device",
        )
        .await;
    }
    if let MdmCaller::Enrolled {
        device,
        apple,
        bound,
        ..
    } = &caller
    {
        let now = state.now();
        let _ = state
            .store
            .depot
            .device_action_complete_pending(bound, CommandKind::Action(DeviceActionKind::Sync), now)
            .await;
        if device.state == DeviceState::Enrolled && apple.facts.supervised.is_none() {
            let _ = ensure_device_information_queued(&state, bound, now).await;
        }
    }
    match message {
        MdmMessage::Checkin(request) => {
            handle_checkin(state, caller, request, authority.clone()).await
        }
        MdmMessage::Results(report) => {
            handle_command_results(state, caller, report, authority.clone()).await
        }
    }
}

async fn handle_authenticate(
    state: Arc<ApiState>,
    caller: &MdmCaller,
    message: CheckinRequestAuthenticate,
    authority: Authority,
) -> Response<Body> {
    let tenant = caller.tenant().clone();
    let certificate = caller.certificate();
    let now = state.now();
    let checkin = CheckinMessage::AppleAuthenticate;
    let Some(udid) = message.udid.clone() else {
        let grant = caller.unbound(&authority);
        return refuse(
            &state,
            &grant,
            checkin,
            StatusCode::BAD_REQUEST,
            "missing-udid",
            "Authenticate is missing UDID",
        )
        .await;
    };
    let device_id = match caller {
        MdmCaller::Enrolling { .. } => {
            match state
                .store
                .depot
                .apple_device_id_for_udid(&tenant, &udid)
                .await
            {
                Ok(Some(id)) => id,
                Ok(None) => caller.unbound(&authority).principal().device.clone(),
                Err(error) => {
                    let grant = caller.unbound(&authority);
                    return checkin_failed(&state, &grant, checkin, error).await;
                }
            }
        }
        MdmCaller::Enrolled { .. } => caller.unbound(&authority).principal().device.clone(),
    };
    let grant = device_grant(
        &authority,
        device_id,
        DevicePlatform::Apple,
        tenant.clone(),
        caller.unbound(&authority).principal().origin.clone(),
    );
    let binding = &certificate.binding;
    if udid != binding.udid
        || message.serial_number.as_deref() != Some(binding.serial_number.as_str())
    {
        return refuse(
            &state,
            &grant,
            checkin,
            StatusCode::FORBIDDEN,
            "certificate-mismatch",
            "the certificate was issued to a different device",
        )
        .await;
    }
    let config = match enrollment_config(&state, &tenant).await {
        Ok(config) => config,
        Err(response) => {
            return answered(
                &state,
                &grant,
                checkin,
                Outcome::Failure {
                    code: "enrollment-config".to_owned(),
                    message: "Apple enrollment configuration is unavailable".to_owned(),
                },
                response,
            )
            .await;
        }
    };
    let device_limit = match crate::jobs::services::device_limit(
        &state,
        &authority.background(),
        &tenant,
        tenant_max_devices(&config.config),
    )
    .await
    {
        Ok(limit) => limit,
        Err(error) => return checkin_failed(&state, &grant, checkin, error).await,
    };
    let outcome = state
        .store
        .depot
        .apple_device_authenticate(
            &grant,
            AppleAuthenticateInput {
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
            },
        )
        .await;
    match outcome {
        Ok(AppleAuthenticateOutcome::Authenticated(_)) => {
            crate::jobs::services::enrolled(&state, &authority.background(), &tenant).await;
            ok()
        }
        Ok(AppleAuthenticateOutcome::CertificateBoundToAnotherDevice) => {
            deny(
                &state,
                &grant,
                checkin,
                StatusCode::FORBIDDEN,
                "certificate-mismatch",
                "the certificate belongs to a different device",
            )
            .await
        }
        Ok(AppleAuthenticateOutcome::SerialNumberMismatch) => {
            deny(
                &state,
                &grant,
                checkin,
                StatusCode::FORBIDDEN,
                "serial-number-mismatch",
                "the device is enrolled with a different serial number",
            )
            .await
        }
        Ok(AppleAuthenticateOutcome::DeviceLimitReached) => {
            deny(
                &state,
                &grant,
                checkin,
                StatusCode::FORBIDDEN,
                "device-limit-reached",
                "the tenant has reached its device limit",
            )
            .await
        }
        Err(error) => checkin_failed(&state, &grant, checkin, error).await,
    }
}

async fn change_checkin(
    state: &ApiState,
    grant: &DeviceGrant,
    checkin: CheckinMessage,
    change: DeviceChange,
    declarations: Vec<DeclarationChange>,
    now: Timestamp,
) -> Result<(), Response<Body>> {
    match state
        .store
        .depot
        .apple_device_change(grant, checkin.clone(), change, declarations, now)
        .await
    {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(refuse(
            state,
            grant,
            checkin,
            StatusCode::BAD_REQUEST,
            "unknown-device",
            "device is not enrolled",
        )
        .await),
        Err(error) => Err(checkin_failed(state, grant, checkin, error).await),
    }
}

async fn handle_checkin(
    state: Arc<ApiState>,
    caller: MdmCaller,
    request: CheckinRequest,
    authority: Authority,
) -> Response<Body> {
    let checkin = checkin_message(&request);
    let MdmCaller::Enrolled {
        tenant,
        apple,
        bound,
        ..
    } = &caller
    else {
        return match request {
            CheckinRequest::Authenticate(message) => {
                handle_authenticate(state, &caller, message, authority.clone()).await
            }
            _ => {
                let grant = caller.unbound(&authority);
                refuse(
                    &state,
                    &grant,
                    checkin,
                    StatusCode::BAD_REQUEST,
                    "unknown-device",
                    "device is not enrolled",
                )
                .await
            }
        };
    };
    let now = state.now();
    match request {
        CheckinRequest::Authenticate(message) => {
            handle_authenticate(state, &caller, message, authority.clone()).await
        }
        CheckinRequest::UserAuthenticate(message) => {
            let reply = if message.digest_response.is_empty() {
                response(
                    StatusCode::OK,
                    "application/xml",
                    EMPTY_DIGEST_CHALLENGE.as_bytes().to_vec(),
                )
            } else {
                ok()
            };
            checked_in(&state, bound, checkin, reply).await
        }
        CheckinRequest::CheckOut(_) => {
            match state.store.depot.apple_device_checkout(bound, now).await {
                Ok(Some(_)) => ok(),
                Ok(None) => {
                    answered(
                        &state,
                        bound,
                        checkin,
                        Outcome::Denied {
                            reason: "the device can't check out from its state".to_owned(),
                        },
                        ok(),
                    )
                    .await
                }
                Err(error) => checkin_failed(&state, bound, checkin, error).await,
            }
        }
        CheckinRequest::GetToken(_) => {
            refuse(
                &state,
                bound,
                checkin,
                StatusCode::BAD_REQUEST,
                "get-token-unsupported",
                "GetToken is not supported by this MDM server",
            )
            .await
        }
        CheckinRequest::TokenUpdate(message) => {
            let token = message.token.as_ref().to_vec();
            if let Some(user_id) = message.user_id.clone() {
                match state
                    .store
                    .depot
                    .apple_user_channel_upsert(
                        bound,
                        NewAppleUserChannel {
                            user_id,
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
                        },
                    )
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
                    Err(error) => checkin_failed(&state, bound, checkin, error).await,
                }
            } else {
                match state
                    .store
                    .depot
                    .apple_device_token_update(
                        bound,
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
                            ensure_device_information_queued(&state, bound, now).await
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
                    Ok(None) => {
                        refuse(
                            &state,
                            bound,
                            checkin,
                            StatusCode::BAD_REQUEST,
                            "unknown-device",
                            "device is not enrolled",
                        )
                        .await
                    }
                    Err(error) => checkin_failed(&state, bound, checkin, error).await,
                }
            }
        }
        CheckinRequest::DeclarativeManagement(message) => {
            declarative_management(&state, tenant, bound, apple, checkin, message, now).await
        }
        CheckinRequest::GetBootstrapToken(_) => match apple.bootstrap_token.clone() {
            Some(bytes) => {
                let token = BootstrapToken {
                    bootstrap_token: plist::Data::new(bytes),
                };
                let mut out = Vec::new();
                match plist::to_writer_xml(&mut out, &token) {
                    Ok(()) => {
                        checked_in(
                            &state,
                            bound,
                            checkin,
                            response(StatusCode::OK, "application/xml", out),
                        )
                        .await
                    }
                    Err(error) => checkin_failed(&state, bound, checkin, error).await,
                }
            }
            None => checked_in(&state, bound, checkin, ok()).await,
        },
        CheckinRequest::SetBootstrapToken(message) => {
            let token = message
                .bootstrap_token
                .as_ref()
                .map(|data| data.as_ref().to_vec());
            match change_checkin(
                &state,
                bound,
                checkin,
                DeviceChange::BootstrapToken(token),
                Vec::new(),
                now,
            )
            .await
            {
                Ok(()) => ok(),
                Err(response) => response,
            }
        }
        CheckinRequest::Unknown(_) => {
            refuse(
                &state,
                bound,
                checkin,
                StatusCode::BAD_REQUEST,
                "unknown-checkin",
                "unknown check-in message type",
            )
            .await
        }
    }
}

async fn manifest_or_empty(
    state: &ApiState,
    tenant: &TenantId,
    apple: &Apple,
) -> Result<BuiltManifest, Response<Body>> {
    match active_manifest_for_device(&state.deploy(), tenant, apple).await {
        Ok(Some(manifest)) => return Ok(manifest),
        Ok(None) => {}
        Err(error) => return Err(internal_error(error)),
    }
    let tenant_record = match state.store.depot.tenant_get(tenant).await {
        Ok(Some(record)) => record,
        Ok(None) => {
            return Err(problem(
                StatusCode::NOT_FOUND,
                "tenant-not-found",
                "tenant not found",
            ));
        }
        Err(error) => return Err(internal_error(error)),
    };
    let facts = crate::deploy::apple_deploy::policy_facts(apple);
    let origin = state.management_url(&tenant_record);
    Ok(build_manifest(
        &Default::default(),
        &facts,
        &tenant_record.name,
        &origin,
    ))
}

async fn declarative_management(
    state: &ApiState,
    tenant: &TenantId,
    grant: &DeviceGrant,
    apple: &Apple,
    checkin: CheckinMessage,
    message: apple_dm_protocol::CheckinRequestDeclarativeManagement,
    now: Timestamp,
) -> Response<Body> {
    let endpoint = message.endpoint.as_str();
    if message.user_id.is_some() {
        let reply = match endpoint {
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
            _ => {
                return refuse(
                    state,
                    grant,
                    checkin,
                    StatusCode::NOT_FOUND,
                    "not-found",
                    "unknown declarative management endpoint",
                )
                .await;
            }
        };
        return checked_in(state, grant, checkin, reply).await;
    }
    let manifest = match manifest_or_empty(state, tenant, apple).await {
        Ok(manifest) => manifest,
        Err(response) => {
            return answered(
                state,
                grant,
                checkin,
                Outcome::Failure {
                    code: "manifest-unavailable".to_owned(),
                    message: "the device's manifest could not be built".to_owned(),
                },
                response,
            )
            .await;
        }
    };
    match endpoint {
        endpoint @ ("tokens" | "declaration-items") => {
            if let Err(response) = change_checkin(
                state,
                grant,
                checkin,
                DeviceChange::Manifest(manifest.token.clone()),
                Vec::new(),
                now,
            )
            .await
            {
                return response;
            }
            match endpoint {
                "tokens" => json_response(
                    StatusCode::OK,
                    &TokensResponse {
                        sync_tokens: SynchronizationTokens {
                            declarations_token: manifest.token.as_hex().to_owned(),
                            timestamp: now.to_string(),
                        },
                    },
                ),
                _ => json_response(StatusCode::OK, &manifest.declaration_items()),
            }
        }
        "status" => {
            let Some(data) = message.data else {
                return refuse(
                    state,
                    grant,
                    checkin,
                    StatusCode::BAD_REQUEST,
                    "missing-data",
                    "status report has no data",
                )
                .await;
            };
            let report: StatusReport = match serde_json::from_slice(data.as_ref()) {
                Ok(report) => report,
                Err(error) => {
                    return refuse(
                        state,
                        grant,
                        checkin,
                        StatusCode::BAD_REQUEST,
                        "invalid-status",
                        &format!("could not parse status report: {error}"),
                    )
                    .await;
                }
            };
            let facts = facts_from_status_items(&apple.facts, &report.status_items);
            let declarations = declaration_changes(&report);
            match change_checkin(
                state,
                grant,
                checkin,
                DeviceChange::AppleFacts(facts),
                declarations,
                now,
            )
            .await
            {
                Ok(()) => ok(),
                Err(response) => response,
            }
        }
        endpoint if endpoint.starts_with("declaration/") => {
            let rest = endpoint.strip_prefix("declaration/").unwrap_or_default();
            let Some((kind, identifier)) = rest.split_once('/') else {
                return refuse(
                    state,
                    grant,
                    checkin,
                    StatusCode::NOT_FOUND,
                    "not-found",
                    "invalid declaration path",
                )
                .await;
            };
            let found = kind
                .parse::<DeclarationKind>()
                .ok()
                .and_then(|kind| manifest.declaration(kind, identifier));
            match found {
                Some(declaration) => {
                    checked_in(
                        state,
                        grant,
                        checkin,
                        json_response(StatusCode::OK, &declaration),
                    )
                    .await
                }
                None => {
                    refuse(
                        state,
                        grant,
                        checkin,
                        StatusCode::NOT_FOUND,
                        "not-found",
                        "declaration not found",
                    )
                    .await
                }
            }
        }
        _ => {
            refuse(
                state,
                grant,
                checkin,
                StatusCode::NOT_FOUND,
                "not-found",
                "unknown declarative management endpoint",
            )
            .await
        }
    }
}

async fn handle_command_results(
    state: Arc<ApiState>,
    caller: MdmCaller,
    report: CommandResults,
    authority: Authority,
) -> Response<Body> {
    let checkin = results_message(&report);
    let MdmCaller::Enrolled {
        tenant,
        apple,
        bound,
        ..
    } = &caller
    else {
        let grant = caller.unbound(&authority);
        return refuse(
            &state,
            &grant,
            checkin,
            StatusCode::BAD_REQUEST,
            "unknown-device",
            "device is not enrolled",
        )
        .await;
    };
    let now = state.now();
    let facts = report
        .query_responses
        .as_ref()
        .and_then(|responses| responses.get("IsSupervised"))
        .and_then(|value| value.as_boolean())
        .map(|supervised| {
            let mut facts = apple.facts.clone();
            facts.supervised = Some(supervised);
            facts
        });
    let status = AppleStatus::parse(&report.status);
    let command = report
        .command_uuid
        .as_deref()
        .and_then(|uuid| CommandId::parse(uuid).ok());
    let result = if report.error_chain.is_empty() {
        None
    } else {
        match serde_json::to_string(&report.error_chain) {
            Ok(result) => Some(result),
            Err(error) => return checkin_failed(&state, bound, checkin, error).await,
        }
    };
    let errors = report.error_chain.iter().map(device_error).collect();
    let next = state
        .store
        .depot
        .apple_command_report(
            bound,
            AppleCommandReport {
                checkin: checkin.clone(),
                facts,
                command,
                status,
                result,
                errors,
            },
            now,
        )
        .await;
    match next {
        Ok(Some(command)) => {
            let (request_type, data, extra) = match build_apple_command(&state, apple, &command) {
                Ok(parts) => parts,
                Err(error) => return internal_error(error),
            };
            let output = Command {
                command_uuid: command.id.to_string(),
                command: CommandCommand {
                    request_type,
                    data,
                    extra,
                },
            };
            plist_response(&output)
        }
        Ok(None) => {
            if status != AppleStatus::Idle {
                return ok();
            }
            let manifest = match manifest_or_empty(&state, tenant, apple).await {
                Ok(manifest) => manifest,
                Err(response) => return response,
            };
            let payload = serde_json::json!({
                "SyncTokens": {
                    "DeclarationsToken": manifest.token.as_hex(),
                    "Timestamp": now.to_string(),
                }
            });
            let output = Command {
                command_uuid: state.new_id::<CommandId>().to_string(),
                command: CommandCommand {
                    request_type: "DeclarativeManagement".to_owned(),
                    data: Some(plist::Data::new(
                        serde_json::to_vec(&payload).unwrap_or_default(),
                    )),
                    extra: BTreeMap::new(),
                },
            };
            plist_response(&output)
        }
        Err(error) => checkin_failed(&state, bound, checkin, error).await,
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

type AppleCommandParts = (String, Option<plist::Data>, BTreeMap<String, plist::Value>);

fn command_pin(state: &ApiState, command: &DeviceActionRecord) -> Result<Option<String>, String> {
    let Some(secret) = command.encrypted_secret.as_deref() else {
        return Ok(None);
    };
    state
        .secrets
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
    let mut extra = BTreeMap::new();
    let action = match command.action_type {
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
    authority: Authority,
) -> Response<Body> {
    let caller = match verify_mdm(state, headers, &[], None, authority.clone()).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let MdmCaller::Enrolled { tenant, apple, .. } = caller else {
        return unknown_device();
    };
    let manifest = match active_manifest_for_device(&state.deploy(), &tenant, &apple).await {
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
        .store
        .storage
        .get(&crate::deploy::keys::apple_asset_key(
            &tenant,
            &asset.sha256,
        ))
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
