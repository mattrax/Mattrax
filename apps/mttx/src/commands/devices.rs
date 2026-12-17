//! mttx devices: search, inspect and act on devices.

use lexopt::prelude::*;
use mttx_api::{DeviceDetail, DeviceMode, DevicePlatform, DeviceStatus};
use mttx_client::Client;
use mttx_client::config as config_file;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};

pub const COMMAND: Command = Command {
    name: "devices",
    about: "Search, inspect and act on devices",
    actions: &[LIST, GET, ACTION, UNENROLL, USER_UNENROLL],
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
    usage: "mttx devices action <id> <action>",
    run: action,
};

const UNENROLL: Action = Action {
    name: "unenroll",
    about: "Queue a server-initiated unenroll for a device",
    usage: "mttx devices unenroll [--factory-reset] <id>",
    run: unenroll,
};

const USER_UNENROLL: Action = Action {
    name: "user-unenroll",
    about: "Set whether the user may unenroll this device",
    usage: "mttx devices user-unenroll <id> allow|server-only",
    run: user_unenroll,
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
            "{:<32} {:<8} {:<14} {:<14} {:<20} {:<14} {:<8} {:<12} {}",
            "ID",
            "PLATFORM",
            "MODE",
            "STATE",
            "LAST CHECK-IN",
            "CONVERGED",
            "USER UNENROLL",
            "LAST ERROR",
            "NAME"
        );
        for device in &page.items {
            let check_in = device
                .last_check_in_at
                .map(|at| at.to_string())
                .unwrap_or_else(|| "never".to_owned());
            let state_label =
                if !device.pending_commands.is_empty() && device.unenroll_delivered_at.is_none() {
                    "unenroll pending"
                } else {
                    state_text(device.state)
                };
            println!(
                "{:<32} {:<8} {:<14} {:<14} {:<20} {:<14} {:<8} {:<12} {}",
                device.id,
                platform_text(device.platform),
                mode_text(device.mode),
                state_label,
                check_in,
                if device.converged { "yes" } else { "no" },
                if device.user_unenroll_allowed {
                    "allowed"
                } else {
                    "server-only"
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
    println!(
        "User unenroll: {}",
        if device.summary.user_unenroll_allowed {
            "allowed"
        } else {
            "disabled (server-only)"
        }
    );
    if device.summary.unenroll_requested_at.is_some()
        || device.summary.unenroll_delivered_at.is_some()
        || device.summary.unenroll_acknowledged_at.is_some()
        || device.summary.unenroll_completed_at.is_some()
    {
        println!(
            "Unenroll: requested {}, delivered {}, acknowledged {}, completed {}",
            device
                .summary
                .unenroll_requested_at
                .map(|at| at.to_string())
                .unwrap_or_else(|| "-".to_owned()),
            device
                .summary
                .unenroll_delivered_at
                .map(|at| at.to_string())
                .unwrap_or_else(|| "-".to_owned()),
            device
                .summary
                .unenroll_acknowledged_at
                .map(|at| at.to_string())
                .unwrap_or_else(|| "-".to_owned()),
            device
                .summary
                .unenroll_completed_at
                .map(|at| at.to_string())
                .unwrap_or_else(|| "-".to_owned()),
        );
        if device.summary.unenroll_factory_reset {
            println!("Unenroll will request factory reset.");
        }
        if !device.summary.pending_commands.is_empty() {
            println!("A queued unenroll command is pending; the device has not acted yet.");
        }
    }
    if let Some(error) = &device.summary.last_error {
        println!("Last error: {error}");
    }
    if let Some(name) = &device.summary.name {
        println!("Name: {name}");
    }
    if let Some(udid) = &device.summary.udid {
        println!("UDID: {udid}");
    }
    if let Some(serial) = &device.summary.serial_number {
        println!("Serial: {serial}");
    }
    if let Some(model) = &device.summary.model {
        println!("Model: {model}");
    }
    if let Some(topic) = &device.summary.push_topic {
        println!("Push topic: {topic}");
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
                declaration.id, declaration.state, short_token, error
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
    super::stub(parser, action, "devices action")
}

fn unenroll(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut id = None;
    let mut factory_reset = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("factory-reset") => factory_reset = true,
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
        let device = client
            .queue_device_unenroll(&tenant, &id, factory_reset)
            .await?;
        if device.summary.unenroll_completed_at.is_some() {
            println!("Device {id} has completed unenroll.");
        } else if device.summary.unenroll_acknowledged_at.is_some() {
            println!("Device {id} acknowledged unenroll and is being cleaned up.");
        } else if device.summary.unenroll_delivered_at.is_some() {
            println!("Unenroll command for {id} was delivered; the device has not acknowledged it yet.");
        } else {
            println!("Queued unenroll for {id} (pending; the device has not acted yet).");
        }
        if factory_reset {
            println!("A factory reset was requested; it runs only if the device supports it and receives the command.");
        }
        Ok::<(), Error>(())
    })
}

fn user_unenroll(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut id = None;
    let mut setting = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => {
                let text = value.string()?;
                if id.is_none() {
                    id = Some(text);
                } else if setting.is_none() {
                    setting = Some(text);
                } else {
                    return Err(Usage::new("unexpected extra argument").into());
                }
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let id = id.ok_or_else(|| Usage::new("a device id is required"))?;
    let setting = setting.ok_or_else(|| Usage::new("specify allow or server-only"))?;
    let allowed = match setting.as_str() {
        "allow" | "allowed" => true,
        "server-only" | "server_only" => false,
        other => {
            return Err(Usage::new(format!(
                "unknown setting '{other}'; expected allow or server-only"
            ))
            .into());
        }
    };
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let device = client
            .set_device_user_unenroll(&tenant, &id, allowed)
            .await?;
        if device.summary.user_unenroll_allowed {
            println!("User-initiated unenroll is allowed for {id}.");
        } else {
            println!(
                "User-initiated unenroll is disabled for {id}; only the server can unenroll it."
            );
        }
        Ok::<(), Error>(())
    })
}
