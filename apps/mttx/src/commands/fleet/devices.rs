//! mttx devices: search, inspect and act on devices.

use lexopt::prelude::*;
use mttx_api::{
    DeviceAction, DeviceActionKind, DeviceActionPath, DeviceActionType, DeviceDetail, DeviceMode,
    DevicePath, DevicePlatform, DevicePlatformDetails, DeviceState, ListDeviceActionsQuery,
    ListDevicesQuery, TenantPath,
};
use mttx_client::Client;
use mttx_domain::{CommandId, DeviceId, TenantId};

use crate::commands::{Kind, Node, parse_u32, positionals, print_help, with_tenant};
use crate::error::{Error, Usage};
use crate::prompt;

pub const COMMAND: Node = Node {
    name: "devices",
    about: "Search, inspect and act on devices",
    usage: "mttx devices <action>",
    kind: Kind::Group {
        children: &[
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
        default: None,
    },
};

const LIST: Node = Node {
    name: "list",
    about: "List devices",
    usage: "mttx devices list [--platform android|apple] [--mode <mode>] [--state <state>] [--search <text>] [--limit <n>] [--cursor <id>]",
    kind: Kind::Leaf(list),
};

const GET: Node = Node {
    name: "get",
    about: "Show one device",
    usage: "mttx devices get <id>",
    kind: Kind::Leaf(get),
};

const SYNC: Node = Node {
    name: "sync",
    about: "Ask devices to check in now",
    usage: "mttx devices sync [--yes] <device>...",
    kind: Kind::Leaf(sync),
};

const RESTART: Node = Node {
    name: "restart",
    about: "Restart devices",
    usage: "mttx devices restart [--yes] <device>...",
    kind: Kind::Leaf(restart),
};

const SHUTDOWN: Node = Node {
    name: "shutdown",
    about: "Shut devices down",
    usage: "mttx devices shutdown [--yes] <device>...",
    kind: Kind::Leaf(shutdown),
};

const LOCK: Node = Node {
    name: "lock",
    about: "Lock devices",
    usage: "mttx devices lock [--message <text>] [--phone <number>] [--yes] <device>...",
    kind: Kind::Leaf(lock),
};

const WIPE: Node = Node {
    name: "wipe",
    about: "Factory reset devices",
    usage: "mttx devices wipe [--yes] <device>...",
    kind: Kind::Leaf(wipe),
};

const UNENROLL: Node = Node {
    name: "unenroll",
    about: "Unenroll devices from management",
    usage: "mttx devices unenroll [--yes] <device>...",
    kind: Kind::Leaf(unenroll),
};

const CLEAR_PASSCODE: Node = Node {
    name: "clear-passcode",
    about: "Clear device passcodes",
    usage: "mttx devices clear-passcode [--yes] <device>...",
    kind: Kind::Leaf(clear_passcode),
};

const LOST_MODE: Node = Node {
    name: "lost-mode",
    about: "Enable, disable or play the sound for lost mode on supervised iOS/iPadOS devices",
    usage: "mttx devices lost-mode <action>",
    kind: Kind::Group {
        children: &[LOST_MODE_ENABLE, LOST_MODE_DISABLE, LOST_MODE_SOUND],
        default: None,
    },
};

const LOST_MODE_ENABLE: Node = Node {
    name: "enable",
    about: "Enable lost mode on supervised iOS/iPadOS devices",
    usage: "mttx devices lost-mode enable [--message <text>] [--phone <number>] [--footnote <text>] [--yes] <device>...",
    kind: Kind::Leaf(lost_mode_enable),
};

const LOST_MODE_DISABLE: Node = Node {
    name: "disable",
    about: "Disable lost mode on supervised iOS/iPadOS devices",
    usage: "mttx devices lost-mode disable [--yes] <device>...",
    kind: Kind::Leaf(lost_mode_disable),
};

const LOST_MODE_SOUND: Node = Node {
    name: "sound",
    about: "Play the lost mode sound on supervised iOS/iPadOS devices",
    usage: "mttx devices lost-mode sound [--yes] <device>...",
    kind: Kind::Leaf(lost_mode_sound),
};

const REMOVE: Node = Node {
    name: "remove",
    about: "Remove device records that are no longer managed",
    usage: "mttx devices remove [--yes] <device>...",
    kind: Kind::Leaf(remove),
};

const ACTION: Node = Node {
    name: "action",
    about: "Show one device action, including a macOS lock or wipe PIN",
    usage: "mttx devices action <device> <action-id>",
    kind: Kind::Leaf(action),
};

const CANCEL_ACTION: Node = Node {
    name: "cancel-action",
    about: "Cancel a queued device action before delivery",
    usage: "mttx devices cancel-action <device> <action-id>",
    kind: Kind::Leaf(cancel_action),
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

#[derive(Clone)]
enum BulkOperation {
    Action(DeviceActionType),
    Remove,
}

impl BulkOperation {
    fn prompt_name(&self) -> &'static str {
        match self {
            Self::Action(action_type) => action_type.kind().as_str(),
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
                        action_type.kind().as_str(),
                        device.summary.state.as_str()
                    ))
                }
            }
            Self::Remove => {
                if device.removable {
                    None
                } else {
                    Some("device is still managed; unenroll it before removing it".to_owned())
                }
            }
        }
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
    device
        .summary
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn device_display(device: &DeviceDetail) -> String {
    match device_display_name(device) {
        Some(name) if name != device.summary.id.as_str() => {
            format!("{name} ({})", device.summary.id)
        }
        _ => device.summary.id.to_string(),
    }
}

fn device_id(value: &str) -> Result<DeviceId, Error> {
    DeviceId::parse(value).map_err(|error| Usage::new(error.to_string()).into())
}

/// Spellings the CLI accepts besides a stored name.
const PLATFORM_ALIASES: &[(&str, &str)] = &[("ios", "apple"), ("macos", "apple")];
const MODE_ALIASES: &[(&str, &str)] = &[
    ("device-owner", "device_owner"),
    ("owner", "device_owner"),
    ("work-profile", "work_profile"),
    ("profile", "work_profile"),
];

fn parse_stored<T>(
    what: &str,
    value: &str,
    aliases: &[(&str, &str)],
    parse: fn(&str) -> Option<T>,
    stored: &[&str],
) -> Result<T, Error> {
    let name = aliases
        .iter()
        .find(|(alias, _)| *alias == value)
        .map_or(value, |&(_, name)| name);
    parse(name).ok_or_else(|| {
        Usage::new(format!(
            "unknown {what} '{value}'; expected {}",
            stored.join(", ")
        ))
        .into()
    })
}

fn parse_mode(value: &str) -> Result<DeviceMode, Error> {
    parse_stored(
        "mode",
        value,
        MODE_ALIASES,
        DeviceMode::parse,
        DeviceMode::STORED,
    )
}

fn parse_platform(value: &str) -> Result<DevicePlatform, Error> {
    parse_stored(
        "platform",
        value,
        PLATFORM_ALIASES,
        DevicePlatform::parse,
        DevicePlatform::STORED,
    )
}

fn parse_state(value: &str) -> Result<DeviceState, Error> {
    parse_stored("state", value, &[], DeviceState::parse, DeviceState::STORED)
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

fn list(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut platform = None;
    let mut mode = None;
    let mut state = None;
    let mut search = None;
    let mut limit = None;
    let mut cursor = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Long("platform") => platform = Some(parse_platform(&parser.value()?.string()?)?),
            Long("mode") => mode = Some(parse_mode(&parser.value()?.string()?)?),
            Long("state") => state = Some(parse_state(&parser.value()?.string()?)?),
            Long("search") => search = Some(parser.value()?.string()?),
            Long("limit") => limit = Some(parse_u32(parser, "--limit")?),
            Long("cursor") => cursor = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_tenant(async |client, tenant| {
        let page = client
            .list_devices(
                TenantPath {
                    tenant: tenant.clone(),
                },
                ListDevicesQuery {
                    platform,
                    mode,
                    state,
                    search: search.clone(),
                    limit,
                    cursor: cursor.clone(),
                },
            )
            .await?;
        if page.items.is_empty() {
            println!("No devices.");
            return Ok(());
        }
        println!(
            "{:<32} {:<8} {:<14} {:<20} {:<14} {:<12} NAME",
            "ID", "PLATFORM", "STATE", "LAST CHECK-IN", "CONVERGED", "LAST ERROR"
        );
        for device in &page.items {
            let check_in = device
                .last_check_in_at
                .map(|at| at.to_string())
                .unwrap_or_else(|| "never".to_owned());
            let state_label = if device.pending_actions > 0 {
                "action pending"
            } else {
                device.state.as_str()
            };
            println!(
                "{:<32} {:<8} {:<14} {:<20} {:<14} {:<12} {}",
                device.id,
                device.platform.as_str(),
                state_label,
                check_in,
                if device.compliance.converged {
                    "yes"
                } else {
                    "no"
                },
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

fn print_detail(device: &DeviceDetail, actions: &[DeviceAction]) {
    println!("Device: {}", device.summary.id);
    println!("Platform: {}", device.summary.platform.as_str());
    println!("State: {}", device.summary.state.as_str());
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
        if device.summary.compliance.converged {
            "yes"
        } else {
            "no"
        }
    );
    for issue in &device.summary.compliance.issues {
        let pointer = if issue.pointer.is_empty() {
            "device"
        } else {
            issue.pointer.as_str()
        };
        println!("  {} at {pointer}: {}", issue.code, issue.message);
    }
    if !actions.is_empty() {
        println!("Actions:");
        for action in actions {
            println!(
                "  {} {} requested {}, delivered {}, acknowledged {}, completed {}, cancelled {}",
                action.id,
                action.action_type.kind().as_str(),
                action.requested_at,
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
    if let Some(name) = &device.summary.name {
        println!("Name: {name}");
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
    match &device.platform_details {
        DevicePlatformDetails::Android {
            mode,
            sdk_int,
            management_mode,
            capabilities,
            manifest_token,
            desired_manifest_token,
        } => {
            println!("Mode: {}", mode.as_str());
            println!(
                "SDK: {}",
                sdk_int
                    .map(|sdk| sdk.to_string())
                    .unwrap_or_else(|| "?".to_owned())
            );
            println!(
                "Management mode: {}",
                management_mode.as_deref().unwrap_or("?")
            );
            println!(
                "Capabilities: {}",
                if capabilities.is_empty() {
                    "none".to_owned()
                } else {
                    capabilities.join(", ")
                }
            );
            println!(
                "Reported manifest: {}",
                manifest_token
                    .as_ref()
                    .map(|token| token.to_string())
                    .unwrap_or_else(|| "none".to_owned())
            );
            println!(
                "Desired manifest: {}",
                desired_manifest_token
                    .as_ref()
                    .map(|token| token.to_string())
                    .unwrap_or_else(|| "none".to_owned())
            );
        }
        DevicePlatformDetails::Apple { udid, supervised } => {
            println!("UDID: {udid}");
            println!(
                "Supervised: {}",
                match supervised {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "unknown",
                }
            );
        }
    }
    if let Some(cert) = &device.certificate {
        println!(
            "Certificate: {} serial {} expires {}",
            cert.certificate_id, cert.serial, cert.expires_at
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
                declaration.state.as_str(),
                short_token,
                error
            );
        }
    }
}

fn get(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some(mut values) = positionals(parser, action, 1)? else {
        return Ok(());
    };
    let id = device_id(
        &values
            .pop()
            .ok_or_else(|| Usage::new("a device id is required"))?,
    )?;
    with_tenant(async |client, tenant| {
        let device = client
            .get_device(DevicePath {
                tenant: tenant.clone(),
                device: id.clone(),
            })
            .await?;
        let actions = client
            .list_device_actions(
                DevicePath {
                    tenant: tenant.clone(),
                    device: id.clone(),
                },
                ListDeviceActionsQuery::default(),
            )
            .await?;
        print_detail(&device, &actions.items);
        Ok::<(), Error>(())
    })
}

fn parse_args(
    parser: &mut lexopt::Parser,
    action: &'static Node,
    flags: u8,
) -> Result<Option<ParsedArgs>, Error> {
    let mut args = ParsedArgs::default();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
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

fn require_devices(devices: Vec<String>) -> Result<Vec<DeviceId>, Error> {
    if devices.is_empty() {
        return Err(Usage::new("at least one device id is required").into());
    }
    devices.iter().map(|device| device_id(device)).collect()
}

fn run_bulk(operation: BulkOperation, device_ids: Vec<DeviceId>, yes: bool) -> Result<(), Error> {
    if !yes && !prompt::stdin_is_terminal() {
        return Err(crate::error::msg(
            "stdin is not a terminal; pass --yes to skip confirmation",
        ));
    }
    with_tenant(async |client, tenant| {
        execute_bulk(client, tenant, operation.clone(), device_ids.clone(), yes).await
    })
}

fn run_simple(
    parser: &mut lexopt::Parser,
    action: &'static Node,
    action_type: DeviceActionType,
) -> Result<(), Error> {
    let Some(args) = parse_args(parser, action, 0)? else {
        return Ok(());
    };
    let device_ids = require_devices(args.devices)?;
    run_bulk(BulkOperation::Action(action_type), device_ids, args.yes)
}

fn sync(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Sync)
}

fn restart(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Restart)
}

fn shutdown(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Shutdown)
}

fn lock(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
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

fn wipe(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Wipe)
}

fn unenroll(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::Unenroll)
}

fn clear_passcode(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::ClearPasscode)
}

fn lost_mode_enable(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some(args) = parse_args(parser, action, FLAG_MESSAGE | FLAG_PHONE | FLAG_FOOTNOTE)? else {
        return Ok(());
    };
    let device_ids = require_devices(args.devices)?;
    let action_type = DeviceActionType::EnableLostMode {
        message: args.message,
        phone_number: args.phone,
        footnote: args.footnote,
    };
    run_bulk(BulkOperation::Action(action_type), device_ids, args.yes)
}

fn lost_mode_disable(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::DisableLostMode)
}

fn lost_mode_sound(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    run_simple(parser, action, DeviceActionType::PlayLostModeSound)
}

fn remove(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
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
                id: device.summary.id.as_str(),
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
        if prompt::confirm(&question, false, "--yes")? {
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
    device_ids: Vec<DeviceId>,
    yes: bool,
) -> Result<(), Error> {
    let mut eligible = Vec::new();
    let mut failed = 0usize;

    for id in &device_ids {
        match client
            .get_device(DevicePath {
                tenant: tenant.clone(),
                device: id.clone(),
            })
            .await
        {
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
            device.summary.platform.as_str(),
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
                    .create_device_action(
                        DevicePath {
                            tenant: tenant.clone(),
                            device: device.summary.id.clone(),
                        },
                        action_type.clone(),
                    )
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
                                device_action.action_type.kind().as_str()
                            );
                            failed += 1;
                            continue;
                        }
                        succeeded += 1;
                        println!(
                            "✓ {display}: {} queued as {}",
                            device_action.action_type.kind().as_str(),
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
                match client
                    .delete_device(DevicePath {
                        tenant: tenant.clone(),
                        device: device.summary.id.clone(),
                    })
                    .await
                {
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

fn print_action(device_id: &DeviceId, device_action: &DeviceAction) {
    println!("Device: {device_id}");
    println!("Action: {}", device_action.id);
    println!("Type: {}", describe_action(&device_action.action_type));
    println!(
        "Requested: {} by {}",
        device_action.requested_at, device_action.requested_by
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

/// Parse the `<id> <action-id>` arguments of the action and cancel-action
/// actions. Returns None after printing `--help`.
fn device_and_action_ids(
    parser: &mut lexopt::Parser,
    action: &'static Node,
) -> Result<Option<(DeviceId, CommandId)>, Error> {
    let Some(values) = positionals(parser, action, 2)? else {
        return Ok(None);
    };
    let mut values = values.into_iter();
    let id = device_id(
        &values
            .next()
            .ok_or_else(|| Usage::new("a device id is required"))?,
    )?;
    let action_id = values
        .next()
        .ok_or_else(|| Usage::new("an action id is required"))?;
    let action_id = CommandId::parse(&action_id).map_err(|error| Usage::new(error.to_string()))?;
    Ok(Some((id, action_id)))
}

fn action(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some((id, action_id)) = device_and_action_ids(parser, action)? else {
        return Ok(());
    };
    with_tenant(async |client, tenant| {
        let device_action = client
            .get_device_action(DeviceActionPath {
                tenant: tenant.clone(),
                device: id.clone(),
                action: action_id.clone(),
            })
            .await?;
        print_action(&id, &device_action);
        Ok::<(), Error>(())
    })
}

fn cancel_action(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some((id, action_id)) = device_and_action_ids(parser, action)? else {
        return Ok(());
    };
    with_tenant(async |client, tenant| {
        let device_action = client
            .cancel_device_action(DeviceActionPath {
                tenant: tenant.clone(),
                device: id.clone(),
                action: action_id.clone(),
            })
            .await?;
        println!(
            "Cancelled {} action {} for {id}.",
            device_action.action_type.kind().as_str(),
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
