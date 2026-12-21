//! mttx devices: search, inspect and act on devices.

use lexopt::prelude::*;
use mttx_api::{
    DeclarationState, DeviceAction, DeviceActionKind, DeviceActionType, DeviceDetail, DeviceMode,
    DevicePlatform, DeviceStatus,
};
use mttx_client::Client;
use mttx_client::config as config_file;
use mttx_domain::TenantId;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};
use crate::prompt;

pub const COMMAND: Command = Command {
    name: "devices",
    about: "Search, inspect and act on devices",
    actions: &[
        LIST,
        GET,
        SYNC,
        RESTART,
        SHUTDOWN,
        LOCK,
        WIPE,
        UNENROLL,
        CLEAR_PASSCODE,
        LOST_MODE,
        REMOVE,
        ACTION,
        CANCEL_ACTION,
    ],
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

const SYNC: Action = Action {
    name: "sync",
    about: "Ask devices to check in now",
    usage: "mttx devices sync [--yes] <device>...",
    run: sync,
};

const RESTART: Action = Action {
    name: "restart",
    about: "Restart devices",
    usage: "mttx devices restart [--yes] <device>...",
    run: restart,
};

const SHUTDOWN: Action = Action {
    name: "shutdown",
    about: "Shut devices down",
    usage: "mttx devices shutdown [--yes] <device>...",
    run: shutdown,
};

const LOCK: Action = Action {
    name: "lock",
    about: "Lock devices",
    usage: "mttx devices lock [--message <text>] [--phone <number>] [--yes] <device>...",
    run: lock,
};

const WIPE: Action = Action {
    name: "wipe",
    about: "Factory reset devices",
    usage: "mttx devices wipe [--yes] <device>...",
    run: wipe,
};

const UNENROLL: Action = Action {
    name: "unenroll",
    about: "Unenroll devices from management",
    usage: "mttx devices unenroll [--yes] <device>...",
    run: unenroll,
};

const CLEAR_PASSCODE: Action = Action {
    name: "clear-passcode",
    about: "Clear device passcodes",
    usage: "mttx devices clear-passcode [--yes] <device>...",
    run: clear_passcode,
};

const LOST_MODE: Action = Action {
    name: "lost-mode",
    about: "Enable, disable or play the sound for lost mode on supervised iOS/iPadOS devices",
    usage: "mttx devices lost-mode enable [--message <text>] [--phone <number>] [--footnote <text>] [--yes] <device>...\n       mttx devices lost-mode disable [--yes] <device>...\n       mttx devices lost-mode sound [--yes] <device>...",
    run: lost_mode,
};

const REMOVE: Action = Action {
    name: "remove",
    about: "Remove device records that are no longer managed",
    usage: "mttx devices remove [--yes] <device>...",
    run: remove,
};

const ACTION: Action = Action {
    name: "action",
    about: "Show one device action, including a macOS lock or wipe PIN",
    usage: "mttx devices action <device> <action-id>",
    run: action,
};

const CANCEL_ACTION: Action = Action {
    name: "cancel-action",
    about: "Cancel a queued device action before delivery",
    usage: "mttx devices cancel-action <device> <action-id>",
    run: cancel_action,
};

const FLAG_MESSAGE: u8 = 1 << 0;
const FLAG_PHONE: u8 = 1 << 1;
const FLAG_FOOTNOTE: u8 = 1 << 2;

#[derive(Default)]
struct ParsedArgs {
    devices: Vec<String>,
    yes: bool,
    message: Option<String>,
    phone: Option<String>,
    footnote: Option<String>,
}

struct ConfirmTarget<'a> {
    id: &'a str,
    name: Option<&'a str>,
}

impl<'a> ConfirmTarget<'a> {
    fn label(&self) -> &'a str {
        self.name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(self.id)
    }
}

enum BulkOperation {
    Action(DeviceActionType),
    Remove,
}

impl BulkOperation {
    fn prompt_name(&self) -> &'static str {
        match self {
            Self::Action(action_type) => action_type_text(action_type),
            Self::Remove => "remove",
        }
    }

    fn description(&self) -> String {
        match self {
            Self::Action(action_type) => describe_action(action_type),
            Self::Remove => "remove device record".to_owned(),
        }
    }

    fn is_destructive(&self) -> bool {
        match self {
            Self::Remove => true,
            Self::Action(action_type) => matches!(
                action_type.kind(),
                DeviceActionKind::Wipe
                    | DeviceActionKind::Unenroll
                    | DeviceActionKind::ClearPasscode
            ),
        }
    }

    fn unsupported_reason(&self, device: &DeviceDetail) -> Option<String> {
        match self {
            Self::Action(action_type) => {
                let kind = action_type.kind();
                if device.available_actions.contains(&kind) {
                    None
                } else {
                    Some(format!(
                        "{} is not available on this device (state: {})",
                        action_type_text(action_type),
                        state_text(device.summary.state)
                    ))
                }
            }
            Self::Remove => {
                if is_removable(device) {
                    None
                } else {
                    Some("device is still managed; unenroll it before removing it".to_owned())
                }
            }
        }
    }
}

fn is_removable(device: &DeviceDetail) -> bool {
    match device.summary.platform {
        DevicePlatform::Android => matches!(
            device.summary.state,
            DeviceStatus::Unenrolled | DeviceStatus::UnenrollUnconfirmed | DeviceStatus::Revoked
        ),
        DevicePlatform::Apple => matches!(
            device.summary.state,
            DeviceStatus::Enrolling | DeviceStatus::Unenrolled | DeviceStatus::Revoked
        ),
    }
}

fn confirmation_target(devices: &[ConfirmTarget<'_>]) -> String {
    if devices.len() < 4 {
        devices
            .iter()
            .map(ConfirmTarget::label)
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        devices.len().to_string()
    }
}

fn device_display_name(device: &DeviceDetail) -> Option<&str> {
    [device.summary.name.as_deref(), device.facts.name.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|name| !name.is_empty())
}

fn device_display(device: &DeviceDetail) -> String {
    match device_display_name(device) {
        Some(name) if name != device.summary.id => format!("{name} ({})", device.summary.id),
        _ => device.summary.id.clone(),
    }
}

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

fn describe_action(action_type: &DeviceActionType) -> String {
    let label = match action_type {
        DeviceActionType::Sync => "sync (ask the device to check in now)",
        DeviceActionType::Restart => "restart",
        DeviceActionType::Shutdown => "shutdown",
        DeviceActionType::Lock { .. } => "lock",
        DeviceActionType::Wipe => "wipe (factory reset; all data will be lost)",
        DeviceActionType::Unenroll => "unenroll (remove management from the device)",
        DeviceActionType::ClearPasscode => "clear_passcode",
        DeviceActionType::EnableLostMode { .. } => "enable_lost_mode",
        DeviceActionType::DisableLostMode => "disable_lost_mode",
        DeviceActionType::PlayLostModeSound => "play_lost_mode_sound",
    };
    let mut parameters = Vec::new();
    match action_type {
        DeviceActionType::Lock {
            message,
            phone_number,
        } => {
            if let Some(message) = message {
                parameters.push(format!("message: {message}"));
            }
            if let Some(phone_number) = phone_number {
                parameters.push(format!("phone: {phone_number}"));
            }
        }
        DeviceActionType::EnableLostMode {
            message,
            phone_number,
            footnote,
        } => {
            if let Some(message) = message {
                parameters.push(format!("message: {message}"));
            }
            if let Some(phone_number) = phone_number {
                parameters.push(format!("phone: {phone_number}"));
            }
            if let Some(footnote) = footnote {
                parameters.push(format!("footnote: {footnote}"));
            }
        }
        _ => {}
    }
    if parameters.is_empty() {
        label.to_owned()
    } else {
        format!("{label} ({})", parameters.join(", "))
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
    if device.summary.platform == DevicePlatform::Apple {
        println!(
            "Supervised: {}",
            match device.facts.supervised {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unknown",
            }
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

fn parse_args(
    parser: &mut lexopt::Parser,
    action: &'static Action,
    flags: u8,
) -> Result<Option<ParsedArgs>, Error> {
    let mut args = ParsedArgs::default();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(None);
            }
            Short('y') | Long("yes") => args.yes = true,
            Long("message") if flags & FLAG_MESSAGE != 0 => {
                args.message = Some(parser.value()?.string()?);
            }
            Long("phone") if flags & FLAG_PHONE != 0 => {
                args.phone = Some(parser.value()?.string()?);
            }
            Long("footnote") if flags & FLAG_FOOTNOTE != 0 => {
                args.footnote = Some(parser.value()?.string()?);
            }
            Value(value) => args.devices.push(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    Ok(Some(args))
}

fn require_devices(devices: Vec<String>) -> Result<Vec<String>, Error> {
    if devices.is_empty() {
        return Err(Usage::new("at least one device id is required").into());
    }
    Ok(devices)
}

fn run_bulk(operation: BulkOperation, device_ids: Vec<String>, yes: bool) -> Result<(), Error> {
    if !yes && !prompt::stdin_is_terminal() {
        return Err(crate::error::msg(
            "stdin is not a terminal; pass --yes to skip confirmation",
        ));
    }
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        execute_bulk(&mut client, &tenant, operation, device_ids, yes).await
    })
}

fn run_simple(
    parser: &mut lexopt::Parser,
    action: &'static Action,
    action_type: DeviceActionType,
) -> Result<(), Error> {
    let Some(args) = parse_args(parser, action, 0)? else {
        return Ok(());
    };
    let device_ids = require_devices(args.devices)?;
    run_bulk(BulkOperation::Action(action_type), device_ids, args.yes)
}

fn sync(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Sync)
}

fn restart(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Restart)
}

fn shutdown(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Shutdown)
}

fn lock(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(args) = parse_args(parser, action, FLAG_MESSAGE | FLAG_PHONE)? else {
        return Ok(());
    };
    let device_ids = require_devices(args.devices)?;
    let action_type = DeviceActionType::Lock {
        message: args.message,
        phone_number: args.phone,
    };
    run_bulk(BulkOperation::Action(action_type), device_ids, args.yes)
}

fn wipe(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Wipe)
}

fn unenroll(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Unenroll)
}

fn clear_passcode(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::ClearPasscode)
}

fn lost_mode(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(mut args) = parse_args(parser, action, FLAG_MESSAGE | FLAG_PHONE | FLAG_FOOTNOTE)?
    else {
        return Ok(());
    };
    if args.devices.is_empty() {
        return Err(Usage::new("lost-mode requires a subcommand: enable, disable or sound").into());
    }
    let subcommand = args.devices.remove(0);
    let action_type = match subcommand.as_str() {
        "enable" => DeviceActionType::EnableLostMode {
            message: args.message.clone(),
            phone_number: args.phone.clone(),
            footnote: args.footnote.clone(),
        },
        "disable" | "sound" => {
            if args.message.is_some() || args.phone.is_some() || args.footnote.is_some() {
                return Err(Usage::new(
                    "--message, --phone and --footnote are only valid with 'lost-mode enable'",
                )
                .into());
            }
            if subcommand == "disable" {
                DeviceActionType::DisableLostMode
            } else {
                DeviceActionType::PlayLostModeSound
            }
        }
        other => {
            return Err(Usage::new(format!(
                "unknown lost-mode subcommand '{other}'; expected enable, disable or sound"
            ))
            .into());
        }
    };
    let device_ids = require_devices(args.devices)?;
    run_bulk(BulkOperation::Action(action_type), device_ids, args.yes)
}

fn remove(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(args) = parse_args(parser, action, 0)? else {
        return Ok(());
    };
    let device_ids = require_devices(args.devices)?;
    run_bulk(BulkOperation::Remove, device_ids, args.yes)
}

fn confirm_bulk(operation: &BulkOperation, devices: &[DeviceDetail]) -> Result<bool, Error> {
    if operation.is_destructive() {
        match operation {
            BulkOperation::Action(action_type) => match action_type {
                DeviceActionType::Wipe => println!(
                    "Wipe will factory reset the selected devices and all data on them will be lost."
                ),
                DeviceActionType::Unenroll => {
                    println!("Unenroll will remove Mattrax management from the selected devices.")
                }
                DeviceActionType::ClearPasscode => {
                    println!("Clear passcode will remove the passcode from the selected devices.")
                }
                _ => {}
            },
            BulkOperation::Remove => {
                println!("This will permanently remove the selected device records.")
            }
        }
        let entries = devices
            .iter()
            .map(|device| ConfirmTarget {
                id: &device.summary.id,
                name: device_display_name(device),
            })
            .collect::<Vec<_>>();
        let target = confirmation_target(&entries);
        println!("To confirm, type: {target}");
        let typed = prompt::ask("> ")?;
        if typed.trim() != target {
            return Err(crate::error::msg("confirmation did not match; cancelled"));
        }
        Ok(true)
    } else {
        let question = format!(
            "Proceed with {} on {} device(s)?",
            operation.prompt_name(),
            devices.len()
        );
        if prompt::confirm(&question, false)? {
            Ok(true)
        } else {
            println!("Cancelled.");
            Ok(false)
        }
    }
}

async fn execute_bulk(
    client: &mut Client,
    tenant: &TenantId,
    operation: BulkOperation,
    device_ids: Vec<String>,
    yes: bool,
) -> Result<(), Error> {
    let mut eligible = Vec::new();
    let mut failed = 0usize;

    for id in &device_ids {
        match client.get_device(tenant, id).await {
            Ok(device) => {
                if let Some(reason) = operation.unsupported_reason(&device) {
                    println!("✗ {}: {reason}", device_display(&device));
                    failed += 1;
                } else {
                    eligible.push(device);
                }
            }
            Err(error) => {
                println!("✗ {id}: {error}");
                failed += 1;
            }
        }
    }

    if eligible.is_empty() {
        println!("0 succeeded, {failed} failed");
        if failed > 0 {
            return Err(crate::error::msg("one or more devices failed"));
        }
        return Ok(());
    }

    println!(
        "Prepared {} for {} device(s):",
        operation.prompt_name(),
        eligible.len()
    );
    for device in &eligible {
        println!(
            "  {} [{}] - {}",
            device_display(device),
            platform_text(device.summary.platform),
            operation.description()
        );
    }

    if !yes && !confirm_bulk(&operation, &eligible)? {
        return Ok(());
    }

    let mut succeeded = 0usize;
    match operation {
        BulkOperation::Action(action_type) => {
            for device in &eligible {
                let display = device_display(device);
                match client
                    .create_device_action(tenant, &device.summary.id, action_type.clone())
                    .await
                {
                    Ok(device_action) => {
                        if device_action.failed_at.is_some() {
                            let error = device_action
                                .error
                                .as_ref()
                                .map(|error| format!(": {error}"))
                                .unwrap_or_default();
                            println!(
                                "✗ {display}: {} failed{error}",
                                action_type_text(&device_action.action_type)
                            );
                            failed += 1;
                            continue;
                        }
                        succeeded += 1;
                        println!(
                            "✓ {display}: {} queued as {}",
                            action_type_text(&device_action.action_type),
                            device_action.id
                        );
                        if let Some(pin) = &device_action.pin {
                            println!();
                            println!("  PIN for {display}: {pin}");
                            println!(
                                "  Retrieve it again with `mttx devices action {} {}`.",
                                device.summary.id, device_action.id
                            );
                            println!();
                        }
                    }
                    Err(error) => {
                        println!("✗ {display}: {error}");
                        failed += 1;
                    }
                }
            }
        }
        BulkOperation::Remove => {
            for device in &eligible {
                let display = device_display(device);
                match client.delete_device(tenant, &device.summary.id).await {
                    Ok(()) => {
                        succeeded += 1;
                        println!("✓ {display}: removed");
                    }
                    Err(error) => {
                        println!("✗ {display}: {error}");
                        failed += 1;
                    }
                }
            }
        }
    }

    println!("{succeeded} succeeded, {failed} failed");
    if failed > 0 {
        return Err(crate::error::msg("one or more devices failed"));
    }
    Ok(())
}

fn print_action(device_id: &str, device_action: &DeviceAction) {
    println!("Device: {device_id}");
    println!("Action: {}", device_action.id);
    println!("Type: {}", describe_action(&device_action.action_type));
    println!(
        "Requested: {} by {}",
        device_action
            .requested_at
            .map(|at| at.to_string())
            .unwrap_or_else(|| "-".to_owned()),
        device_action.requested_by
    );
    println!(
        "Delivered: {}",
        device_action
            .delivered_at
            .map(|at| at.to_string())
            .unwrap_or_else(|| "-".to_owned())
    );
    println!(
        "Acknowledged: {}",
        device_action
            .acknowledged_at
            .map(|at| at.to_string())
            .unwrap_or_else(|| "-".to_owned())
    );
    println!(
        "Completed: {}",
        device_action
            .completed_at
            .map(|at| at.to_string())
            .unwrap_or_else(|| "-".to_owned())
    );
    println!(
        "Cancelled: {}",
        device_action
            .cancelled_at
            .map(|at| at.to_string())
            .unwrap_or_else(|| "-".to_owned())
    );
    println!(
        "Failed: {}",
        device_action
            .failed_at
            .map(|at| at.to_string())
            .unwrap_or_else(|| "-".to_owned())
    );
    if let Some(error) = &device_action.error {
        println!("Error: {error}");
    }
    if let Some(pin) = &device_action.pin {
        println!("PIN: {pin}");
    }
}

fn action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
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
        let device_action = client.get_device_action(&tenant, &id, &action_id).await?;
        print_action(&id, &device_action);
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
        let device_action = client
            .cancel_device_action(&tenant, &id, &action_id)
            .await?;
        println!(
            "Cancelled {} action {} for {id}.",
            action_type_text(&device_action.action_type),
            device_action.id
        );
        Ok::<(), Error>(())
    })
}

#[cfg(test)]
mod tests {
    use super::{ConfirmTarget, confirmation_target};

    fn target(entries: &[(&str, Option<&str>)]) -> String {
        let devices = entries
            .iter()
            .map(|&(id, name)| ConfirmTarget { id, name })
            .collect::<Vec<_>>();
        confirmation_target(&devices)
    }

    #[test]
    fn confirmation_lists_names_or_ids_for_fewer_than_four_devices() {
        assert_eq!(
            target(&[
                ("dev_1", Some("Alice's iPad")),
                ("dev_2", Some("Bob's iPhone")),
                ("dev_3", None),
            ]),
            "Alice's iPad, Bob's iPhone, dev_3"
        );
        assert_eq!(target(&[("dev_1", Some("   "))]), "dev_1");
    }

    #[test]
    fn confirmation_uses_the_count_for_four_or_more_devices() {
        assert_eq!(
            target(&[
                ("dev_1", Some("A")),
                ("dev_2", Some("B")),
                ("dev_3", Some("C")),
                ("dev_4", Some("D")),
            ]),
            "4"
        );
    }
}
