//! mttx devices: search, inspect and act on devices.

use lexopt::prelude::*;
use mttx_api::{
    DeclarationState, DeviceActionType, DeviceDetail, DeviceMode, DevicePlatform, DeviceStatus,
};
use mttx_client::Client;
use mttx_client::config as config_file;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};

pub const COMMAND: Command = Command {
    name: "devices",
    about: "Search, inspect and act on devices",
    actions: &[LIST, GET, ACTION, CANCEL_ACTION],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List devices",
    usage: "mttx devices list [--platform android|apple] [--mode <mode>] [--state <state>] [--search <text>] [--limit <n>] [--cursor <id>]",
    run: list,
};

const GET: Action = Action {
    name: "get",
    about: "Show one device",
    usage: "mttx devices get <id>",
    run: get,
};

const ACTION: Action = Action {
    name: "action",
    about: "Queue an action for a device",
    usage: "mttx devices action <id> unenroll|wipe",
    run: action,
};

const CANCEL_ACTION: Action = Action {
    name: "cancel-action",
    about: "Cancel a queued device action before delivery",
    usage: "mttx devices cancel-action <id> <action-id>",
    run: cancel_action,
};

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}

fn parse_mode(value: &str) -> Result<DeviceMode, Error> {
    match value {
        "device_owner" | "device-owner" | "owner" => Ok(DeviceMode::DeviceOwner),
        "work_profile" | "work-profile" | "profile" => Ok(DeviceMode::WorkProfile),
        other => Err(Usage::new(format!(
            "unknown mode '{other}'; expected device_owner or work_profile"
        ))
        .into()),
    }
}

fn parse_platform(value: &str) -> Result<DevicePlatform, Error> {
    match value {
        "android" => Ok(DevicePlatform::Android),
        "apple" | "ios" | "macos" => Ok(DevicePlatform::Apple),
        other => Err(Usage::new(format!(
            "unknown platform '{other}'; expected android or apple"
        ))
        .into()),
    }
}

fn parse_action_type(value: &str) -> Result<DeviceActionType, Error> {
    match value {
        "unenroll" => Ok(DeviceActionType::Unenroll),
        "wipe" => Ok(DeviceActionType::Wipe),
        other => Err(Usage::new(format!(
            "unknown action '{other}'; expected unenroll or wipe"
        ))
        .into()),
    }
}

fn action_type_text(action_type: &DeviceActionType) -> &'static str {
    match action_type {
        DeviceActionType::Sync => "sync",
        DeviceActionType::Restart => "restart",
        DeviceActionType::Shutdown => "shutdown",
        DeviceActionType::Lock { .. } => "lock",
        DeviceActionType::Wipe => "wipe",
        DeviceActionType::Unenroll => "unenroll",
        DeviceActionType::ClearPasscode => "clear_passcode",
        DeviceActionType::EnableLostMode { .. } => "enable_lost_mode",
        DeviceActionType::DisableLostMode => "disable_lost_mode",
        DeviceActionType::PlayLostModeSound => "play_lost_mode_sound",
    }
}

fn parse_state(value: &str) -> Result<DeviceStatus, Error> {
    match value {
        "enrolling" => Ok(DeviceStatus::Enrolling),
        "enrolled" => Ok(DeviceStatus::Enrolled),
        "unenrolling" => Ok(DeviceStatus::Unenrolling),
        "unenrolled" => Ok(DeviceStatus::Unenrolled),
        "unenroll_unconfirmed" => Ok(DeviceStatus::UnenrollUnconfirmed),
        "revoked" => Ok(DeviceStatus::Revoked),
        other => Err(Usage::new(format!("unknown state '{other}'")).into()),
    }
}

fn mode_text(mode: Option<DeviceMode>) -> &'static str {
    match mode {
        Some(DeviceMode::DeviceOwner) => "device_owner",
        Some(DeviceMode::WorkProfile) => "work_profile",
        None => "-",
    }
}

fn platform_text(platform: DevicePlatform) -> &'static str {
    match platform {
        DevicePlatform::Android => "android",
        DevicePlatform::Apple => "apple",
    }
}

fn declaration_state_text(state: DeclarationState) -> &'static str {
    match state {
        DeclarationState::Inactive => "inactive",
        DeclarationState::Active => "active",
        DeclarationState::Applied => "applied",
        DeclarationState::Failed => "failed",
        DeclarationState::Unsupported => "unsupported",
        DeclarationState::Released => "released",
    }
}

fn state_text(state: DeviceStatus) -> &'static str {
    match state {
        DeviceStatus::Enrolling => "enrolling",
        DeviceStatus::Enrolled => "enrolled",
        DeviceStatus::Unenrolling => "unenrolling",
        DeviceStatus::Unenrolled => "unenrolled",
        DeviceStatus::UnenrollUnconfirmed => "unenroll_unconfirmed",
        DeviceStatus::Revoked => "revoked",
    }
}

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut platform = None;
    let mut mode = None;
    let mut state = None;
    let mut search = None;
    let mut limit = None;
    let mut cursor = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("platform") => platform = Some(parse_platform(&parser.value()?.string()?)?),
            Long("mode") => mode = Some(parse_mode(&parser.value()?.string()?)?),
            Long("state") => state = Some(parse_state(&parser.value()?.string()?)?),
            Long("search") => search = Some(parser.value()?.string()?),
            Long("limit") => {
                limit = Some(
                    parser
                        .value()?
                        .parse::<u32>()
                        .map_err(|error| Usage::new(format!("invalid --limit: {error}")))?,
                );
            }
            Long("cursor") => cursor = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let page = client
            .list_devices(&tenant, platform, mode, state, search, limit, cursor)
            .await?;
        if page.items.is_empty() {
            println!("No devices.");
            return Ok(());
        }
        println!(
            "{:<32} {:<8} {:<14} {:<14} {:<20} {:<14} {:<12} NAME",
            "ID", "PLATFORM", "MODE", "STATE", "LAST CHECK-IN", "CONVERGED", "LAST ERROR"
        );
        for device in &page.items {
            let check_in = device
                .last_check_in_at
                .map(|at| at.to_string())
                .unwrap_or_else(|| "never".to_owned());
            let state_label = if device.actions.iter().any(|action| {
                action.delivered_at.is_none()
                    && action.completed_at.is_none()
                    && action.cancelled_at.is_none()
            }) {
                "action pending"
            } else {
                state_text(device.state)
            };
            println!(
                "{:<32} {:<8} {:<14} {:<14} {:<20} {:<14} {:<12} {}",
                device.id,
                platform_text(device.platform),
                mode_text(device.mode),
                state_label,
                check_in,
                if device.converged { "yes" } else { "no" },
                device.last_error.clone().unwrap_or_default(),
                device.name.clone().unwrap_or_default(),
            );
        }
        if let Some(cursor) = page.next_cursor {
            println!("next cursor: {cursor}");
        }
        Ok::<(), Error>(())
    })
}

fn print_detail(device: &DeviceDetail) {
    println!("Device: {}", device.summary.id);
    println!("Platform: {}", platform_text(device.summary.platform));
    println!("Mode: {}", mode_text(device.summary.mode));
    println!("State: {}", state_text(device.summary.state));
    println!("Enrolled: {}", device.summary.enrolled_at);
    println!(
        "Last check-in: {}",
        device
            .summary
            .last_check_in_at
            .map(|at| at.to_string())
            .unwrap_or_else(|| "never".to_owned())
    );
    println!(
        "Converged: {}",
        if device.summary.converged {
            "yes"
        } else {
            "no"
        }
    );
    println!(
        "Reported manifest: {}",
        device
            .summary
            .manifest_token
            .clone()
            .map(|token| token.to_string())
            .unwrap_or_else(|| "none".to_owned())
    );
    println!(
        "Desired manifest: {}",
        device
            .summary
            .desired_manifest_token
            .clone()
            .map(|token| token.to_string())
            .unwrap_or_else(|| "none".to_owned())
    );
    if !device.summary.actions.is_empty() {
        println!("Actions:");
        for action in &device.summary.actions {
            println!(
                "  {} {} requested {}, delivered {}, acknowledged {}, completed {}, cancelled {}",
                action.id,
                action_type_text(&action.action_type),
                action
                    .requested_at
                    .map(|at| at.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
                action
                    .delivered_at
                    .map(|at| at.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
                action
                    .acknowledged_at
                    .map(|at| at.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
                action
                    .completed_at
                    .map(|at| at.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
                action
                    .cancelled_at
                    .map(|at| at.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
            );
        }
    }
    if let Some(error) = &device.summary.last_error {
        println!("Last error: {error}");
    }
    if let Some(name) = &device.facts.name {
        println!("Name: {name}");
    }
    if let Some(udid) = &device.facts.udid {
        println!("UDID: {udid}");
    }
    if let Some(serial) = &device.facts.serial_number {
        println!("Serial: {serial}");
    }
    if let Some(model) = &device.facts.model {
        println!("Model: {model}");
    }
    if let Some(os) = &device.facts.os {
        println!(
            "OS: {}{}",
            os,
            device
                .facts
                .os_version
                .as_ref()
                .map(|version| format!(" {version}"))
                .unwrap_or_default()
        );
    }
    println!(
        "Facts: android {}, sdk {}, mode {}, capabilities {}",
        device
            .facts
            .os_version
            .clone()
            .unwrap_or_else(|| "?".to_owned()),
        device
            .facts
            .sdk_int
            .map(|sdk| sdk.to_string())
            .unwrap_or_else(|| "?".to_owned()),
        device
            .facts
            .management_mode
            .clone()
            .unwrap_or_else(|| "?".to_owned()),
        if device.facts.capabilities.is_empty() {
            "none".to_owned()
        } else {
            device.facts.capabilities.join(", ")
        }
    );
    if let Some(cert) = &device.certificate {
        println!(
            "Certificate: {} serial {} expires {} (pending: {})",
            cert.certificate_id,
            cert.serial,
            cert.expires_at,
            cert.pending_certificate_id
                .clone()
                .unwrap_or_else(|| "none".to_owned())
        );
    }
    if !device.declarations.is_empty() {
        println!("Declarations:");
        for declaration in &device.declarations {
            let error = declaration
                .error
                .as_ref()
                .map(|error| format!(" ({error})"))
                .unwrap_or_default();
            let short_token: String = declaration.token.chars().take(12).collect();
            println!(
                "  {} {} {}{}",
                declaration.id,
                declaration_state_text(declaration.state),
                short_token,
                error
            );
        }
    }
}

fn get(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut id = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => {
                if id.is_some() {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                id = Some(value.string()?);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let id = id.ok_or_else(|| Usage::new("a device id is required"))?;
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let device = client.get_device(&tenant, &id).await?;
        print_detail(&device);
        Ok::<(), Error>(())
    })
}

fn action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut id = None;
    let mut action_type = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => {
                if id.is_none() {
                    id = Some(value.string()?);
                } else if action_type.is_none() {
                    action_type = Some(parse_action_type(&value.string()?)?);
                } else {
                    return Err(Usage::new("unexpected extra argument").into());
                }
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let id = id.ok_or_else(|| Usage::new("a device id is required"))?;
    let action_type = action_type.ok_or_else(|| Usage::new("an action is required"))?;
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let action = client
            .create_device_action(&tenant, &id, action_type.clone())
            .await?;
        let label = action_type_text(&action.action_type);
        if action.completed_at.is_some() {
            println!("Device {id} has completed {label}.");
        } else if action.acknowledged_at.is_some() {
            println!("Device {id} acknowledged {label} and is being cleaned up.");
        } else if action.delivered_at.is_some() {
            println!(
                "The {label} action for {id} was delivered; the device has not acknowledged it yet."
            );
        } else {
            println!(
                "Queued {label} for {id} as action {} (pending; the device has not acted yet).",
                action.id
            );
        }
        if matches!(action_type, DeviceActionType::Wipe) {
            println!("A factory reset was requested; it runs only if the device supports it and receives the action.");
        }
        Ok::<(), Error>(())
    })
}

fn cancel_action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut id = None;
    let mut action_id = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => {
                if id.is_none() {
                    id = Some(value.string()?);
                } else if action_id.is_none() {
                    action_id = Some(value.string()?);
                } else {
                    return Err(Usage::new("unexpected extra argument").into());
                }
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let id = id.ok_or_else(|| Usage::new("a device id is required"))?;
    let action_id = action_id.ok_or_else(|| Usage::new("an action id is required"))?;
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let action = client
            .cancel_device_action(&tenant, &id, &action_id)
            .await?;
        println!(
            "Cancelled {} action {} for {id}.",
            action_type_text(&action.action_type),
            action.id
        );
        Ok::<(), Error>(())
    })
}
