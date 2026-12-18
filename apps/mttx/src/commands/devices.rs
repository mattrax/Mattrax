use super::*;
use mttx_api::{
    DeclarationState, DeviceAction, DeviceActionKind, DeviceActionType, DeviceDetail, DeviceMode,
    DevicePlatform, DeviceStatus,
};
pub const COMMAND: Command = command(
    "devices",
    "Search, inspect and act on devices",
    &[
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
);
actions! {
    LIST = ("list", "List devices", "mttx devices list [--platform android|apple] [--mode <mode>] [--state <state>] [--search <text>] [--limit <n>] [--cursor <id>]", list),
    GET = ("get", "Show one device", "mttx devices get <id>", get),
    SYNC = ("sync", "Ask devices to check in now", "mttx devices sync [--yes] <device>...", simple_action),
    RESTART = ("restart", "Restart devices", "mttx devices restart [--yes] <device>...", simple_action),
    SHUTDOWN = ("shutdown", "Shut devices down", "mttx devices shutdown [--yes] <device>...", simple_action),
    LOCK = ("lock", "Lock devices", "mttx devices lock [--message <text>] [--phone <number>] [--yes] <device>...", lock),
    WIPE = ("wipe", "Factory reset devices", "mttx devices wipe [--yes] <device>...", simple_action),
    UNENROLL = ("unenroll", "Unenroll devices from management", "mttx devices unenroll [--yes] <device>...", simple_action),
    CLEAR_PASSCODE = ("clear-passcode", "Clear device passcodes", "mttx devices clear-passcode [--yes] <device>...", simple_action),
    LOST_MODE = ("lost-mode", "Enable, disable or play the sound for lost mode on supervised iOS/iPadOS devices", "mttx devices lost-mode enable [--message <text>] [--phone <number>] [--footnote <text>] [--yes] <device>...\n       mttx devices lost-mode disable [--yes] <device>...\n       mttx devices lost-mode sound [--yes] <device>...", lost_mode),
    REMOVE = ("remove", "Remove device records that are no longer managed", "mttx devices remove [--yes] <device>...", remove),
    ACTION = ("action", "Show one device action, including a macOS lock or wipe PIN", "mttx devices action <device> <action-id>", action_cmd),
    CANCEL_ACTION = ("cancel-action", "Cancel a queued device action before delivery", "mttx devices cancel-action <device> <action-id>", cancel_action),
}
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
impl ConfirmTarget<'_> {
    fn label(&self) -> &str {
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
                (!device.available_actions.contains(&kind)).then(|| {
                    format!(
                        "{} is not available on this device (state: {})",
                        action_type_text(action_type),
                        state_text(device.summary.state)
                    )
                })
            }
            Self::Remove => (!is_removable(device))
                .then(|| "device is still managed; unenroll it before removing it".to_owned()),
        }
    }
}
fn is_removable(device: &DeviceDetail) -> bool {
    use DeviceStatus::*;
    matches!(
        (device.summary.platform, device.summary.state),
        (
            DevicePlatform::Android,
            Unenrolled | UnenrollUnconfirmed | Revoked
        ) | (DevicePlatform::Apple, Enrolling | Unenrolled | Revoked)
    )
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
fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}
fn print_field(label: &str, value: Option<&str>) {
    if let Some(value) = value {
        println!("{label}: {value}");
    }
}
fn opt_text<T: std::fmt::Display>(value: Option<T>, default: &str) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| default.to_owned())
}
fn parse_mode(value: &str) -> Result<DeviceMode> {
    match value {
        "device_owner" | "device-owner" | "owner" => Ok(DeviceMode::DeviceOwner),
        "work_profile" | "work-profile" | "profile" => Ok(DeviceMode::WorkProfile),
        other => Err(Usage::new(format!(
            "unknown mode '{other}'; expected device_owner or work_profile"
        ))
        .into()),
    }
}
fn parse_platform(value: &str) -> Result<DevicePlatform> {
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
        DeviceActionType::Wipe => "wipe (factory reset; all data will be lost)",
        DeviceActionType::Unenroll => "unenroll (remove management from the device)",
        other => action_type_text(other),
    };
    let (message, phone, footnote) = match action_type {
        DeviceActionType::Lock {
            message,
            phone_number,
        } => (message.as_deref(), phone_number.as_deref(), None),
        DeviceActionType::EnableLostMode {
            message,
            phone_number,
            footnote,
        } => (
            message.as_deref(),
            phone_number.as_deref(),
            footnote.as_deref(),
        ),
        _ => (None, None, None),
    };
    let parameters: Vec<String> = [
        ("message", message),
        ("phone", phone),
        ("footnote", footnote),
    ]
    .into_iter()
    .filter_map(|(name, value)| value.map(|value| format!("{name}: {value}")))
    .collect();
    if parameters.is_empty() {
        label.to_owned()
    } else {
        format!("{label} ({})", parameters.join(", "))
    }
}
fn parse_state(value: &str) -> Result<DeviceStatus> {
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
fn list(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct Args {
        platform: Option<DevicePlatform>,
        mode: Option<DeviceMode>,
        state: Option<DeviceStatus>,
        search: Option<String>,
        limit: Option<u32>,
        cursor: Option<String>,
    }
    let options: &[OptionSpec<Args>] = &[
        option(None, "platform", |o, v| {
            Ok(o.platform = Some(parse_platform(&v)?))
        }),
        option(None, "mode", |o, v| Ok(o.mode = Some(parse_mode(&v)?))),
        option(None, "state", |o, v| Ok(o.state = Some(parse_state(&v)?))),
        option(None, "search", |o, v| Ok(o.search = Some(v))),
        option(None, "limit", |o, v| {
            Ok(o.limit = Some(parse_u32(&v, "--limit")?))
        }),
        option(None, "cursor", |o, v| Ok(o.cursor = Some(v))),
    ];
    let Some(args) = cli.args(options, None)? else {
        return Ok(());
    };
    with_tenant(async |client, tenant| {
        let page = client
            .list_devices(
                tenant,
                args.platform,
                args.mode,
                args.state,
                args.search,
                args.limit,
                args.cursor,
            )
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
            let check_in = opt_text(device.last_check_in_at, "never");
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
                device.name.clone().unwrap_or_default()
            );
        }
        if let Some(cursor) = page.next_cursor {
            println!("next cursor: {cursor}");
        }
        Ok::<(), Error>(())
    })
}
fn print_detail(device: &DeviceDetail) {
    let id = &device.summary.id;
    let platform = platform_text(device.summary.platform);
    let mode = mode_text(device.summary.mode);
    let state = state_text(device.summary.state);
    let enrolled = device.summary.enrolled_at;
    let check_in = opt_text(device.summary.last_check_in_at, "never");
    let converged = yes_no(device.summary.converged);
    let reported = opt_text(device.summary.manifest_token.clone(), "none");
    let desired = opt_text(device.summary.desired_manifest_token.clone(), "none");
    println!(
        "Device: {id}\nPlatform: {platform}\nMode: {mode}\nState: {state}\nEnrolled: {enrolled}\nLast check-in: {check_in}\nConverged: {converged}\nReported manifest: {reported}\nDesired manifest: {desired}"
    );
    if !device.summary.actions.is_empty() {
        println!("Actions:");
        for action in &device.summary.actions {
            let (id, kind) = (&action.id, action_type_text(&action.action_type));
            let requested = opt_text(action.requested_at, "-");
            let delivered = opt_text(action.delivered_at, "-");
            let acknowledged = opt_text(action.acknowledged_at, "-");
            let completed = opt_text(action.completed_at, "-");
            let cancelled = opt_text(action.cancelled_at, "-");
            println!(
                "  {id} {kind} requested {requested}, delivered {delivered}, acknowledged {acknowledged}, completed {completed}, cancelled {cancelled}"
            );
        }
    }
    print_field("Last error", device.summary.last_error.as_deref());
    print_field("Name", device.facts.name.as_deref());
    print_field("UDID", device.facts.udid.as_deref());
    print_field("Serial", device.facts.serial_number.as_deref());
    print_field("Model", device.facts.model.as_deref());
    if let Some(os) = &device.facts.os {
        let version = device
            .facts
            .os_version
            .as_deref()
            .map(|version| format!(" {version}"))
            .unwrap_or_default();
        println!("OS: {os}{version}");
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
    let os = opt_text(device.facts.os_version.clone(), "?");
    let sdk = opt_text(device.facts.sdk_int, "?");
    let management_mode = opt_text(device.facts.management_mode.clone(), "?");
    let capabilities = if device.facts.capabilities.is_empty() {
        "none".to_owned()
    } else {
        device.facts.capabilities.join(", ")
    };
    println!("Facts: android {os}, sdk {sdk}, mode {management_mode}, capabilities {capabilities}");
    if let Some(cert) = &device.certificate {
        let (id, serial, expires) = (&cert.certificate_id, &cert.serial, &cert.expires_at);
        let pending = opt_text(cert.pending_certificate_id.clone(), "none");
        println!("Certificate: {id} serial {serial} expires {expires} (pending: {pending})");
    }
    if !device.declarations.is_empty() {
        println!("Declarations:");
        for declaration in &device.declarations {
            let error = declaration
                .error
                .as_ref()
                .map(|error| format!(" ({error})"))
                .unwrap_or_default();
            let (id, state) = (&declaration.id, declaration_state_text(declaration.state));
            let token: String = declaration.token.chars().take(12).collect();
            println!("  {id} {state} {token}{error}");
        }
    }
}
fn get(mut cli: Cli<'_>) -> Result<()> {
    let Some(id) = cli.one_positional("a device id is required")? else {
        return Ok(());
    };
    with_tenant(async |client, tenant| {
        print_detail(&client.get_device(tenant, &id).await?);
        Ok(())
    })
}
fn parse_bulk(cli: &mut Cli<'_>, flags: u8) -> Result<Option<ParsedArgs>> {
    let mut options: Vec<OptionSpec<ParsedArgs>> = vec![flag(Some('y'), "yes", |o| o.yes = true)];
    if flags & FLAG_MESSAGE != 0 {
        options.push(option(None, "message", |o, v| Ok(o.message = Some(v))));
    }
    if flags & FLAG_PHONE != 0 {
        options.push(option(None, "phone", |o, v| Ok(o.phone = Some(v))));
    }
    if flags & FLAG_FOOTNOTE != 0 {
        options.push(option(None, "footnote", |o, v| Ok(o.footnote = Some(v))));
    }
    let positional = |o: &mut ParsedArgs, v: String| Ok(o.devices.push(v));
    cli.args(&options, Some(positional))
}
fn require_devices(devices: Vec<String>) -> Result<Vec<String>> {
    if devices.is_empty() {
        return Err(Usage::new("at least one device id is required").into());
    }
    Ok(devices)
}
fn run_bulk(operation: BulkOperation, device_ids: Vec<String>, yes: bool) -> Result<()> {
    if !yes && !prompt::stdin_is_terminal() {
        return Err(crate::error::msg(
            "stdin is not a terminal; pass --yes to skip confirmation",
        ));
    }
    with_tenant(async |client, tenant| {
        execute_bulk(client, tenant, operation, device_ids, yes).await
    })
}
fn run_simple(mut cli: Cli<'_>, action_type: DeviceActionType) -> Result<()> {
    let Some(args) = parse_bulk(&mut cli, 0)? else {
        return Ok(());
    };
    run_bulk(
        BulkOperation::Action(action_type),
        require_devices(args.devices)?,
        args.yes,
    )
}
fn simple_action(cli: Cli<'_>) -> Result<()> {
    let action_type = match cli.action.name {
        "sync" => DeviceActionType::Sync,
        "restart" => DeviceActionType::Restart,
        "shutdown" => DeviceActionType::Shutdown,
        "wipe" => DeviceActionType::Wipe,
        "unenroll" => DeviceActionType::Unenroll,
        "clear-passcode" => DeviceActionType::ClearPasscode,
        _ => unreachable!("simple_action requires a simple action"),
    };
    run_simple(cli, action_type)
}
fn lock(mut cli: Cli<'_>) -> Result<()> {
    let Some(args) = parse_bulk(&mut cli, FLAG_MESSAGE | FLAG_PHONE)? else {
        return Ok(());
    };
    run_bulk(
        BulkOperation::Action(DeviceActionType::Lock {
            message: args.message,
            phone_number: args.phone,
        }),
        require_devices(args.devices)?,
        args.yes,
    )
}
fn lost_mode(mut cli: Cli<'_>) -> Result<()> {
    let Some(mut args) = parse_bulk(&mut cli, FLAG_MESSAGE | FLAG_PHONE | FLAG_FOOTNOTE)? else {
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
    run_bulk(
        BulkOperation::Action(action_type),
        require_devices(args.devices)?,
        args.yes,
    )
}
fn remove(mut cli: Cli<'_>) -> Result<()> {
    let Some(args) = parse_bulk(&mut cli, 0)? else {
        return Ok(());
    };
    run_bulk(
        BulkOperation::Remove,
        require_devices(args.devices)?,
        args.yes,
    )
}
fn confirm_bulk(operation: &BulkOperation, devices: &[DeviceDetail]) -> Result<bool> {
    if operation.is_destructive() {
        let warning = match operation {
            BulkOperation::Action(DeviceActionType::Wipe) => Some(
                "Wipe will factory reset the selected devices and all data on them will be lost.",
            ),
            BulkOperation::Action(DeviceActionType::Unenroll) => {
                Some("Unenroll will remove Mattrax management from the selected devices.")
            }
            BulkOperation::Action(DeviceActionType::ClearPasscode) => {
                Some("Clear passcode will remove the passcode from the selected devices.")
            }
            BulkOperation::Remove => {
                Some("This will permanently remove the selected device records.")
            }
            BulkOperation::Action(_) => None,
        };
        if let Some(warning) = warning {
            println!("{warning}");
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
) -> Result<()> {
    let mut eligible = Vec::new();
    let mut failed = 0usize;
    for id in &device_ids {
        match client.get_device(tenant, id).await {
            Ok(device) => match operation.unsupported_reason(&device) {
                Some(reason) => {
                    println!("✗ {}: {reason}", device_display(&device));
                    failed += 1;
                }
                None => eligible.push(device),
            },
            Err(error) => {
                println!("✗ {id}: {error}");
                failed += 1;
            }
        }
    }
    if eligible.is_empty() {
        println!("0 succeeded, {failed} failed");
        return if failed > 0 {
            Err(crate::error::msg("one or more devices failed"))
        } else {
            Ok(())
        };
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
                            println!(
                                "\n  PIN for {display}: {pin}\n  Retrieve it again with `mttx devices action {} {}`.\n",
                                device.summary.id, device_action.id
                            );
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
    let id = &device_action.id;
    let kind = describe_action(&device_action.action_type);
    let requested = opt_text(device_action.requested_at, "-");
    let by = &device_action.requested_by;
    let delivered = opt_text(device_action.delivered_at, "-");
    let acknowledged = opt_text(device_action.acknowledged_at, "-");
    let completed = opt_text(device_action.completed_at, "-");
    let cancelled = opt_text(device_action.cancelled_at, "-");
    let failed = opt_text(device_action.failed_at, "-");
    println!(
        "Device: {device_id}\nAction: {id}\nType: {kind}\nRequested: {requested} by {by}\nDelivered: {delivered}\nAcknowledged: {acknowledged}\nCompleted: {completed}\nCancelled: {cancelled}\nFailed: {failed}"
    );
    print_field("Error", device_action.error.as_deref());
    print_field("PIN", device_action.pin.as_deref());
}
fn parse_device_and_action(mut cli: Cli<'_>) -> Result<Option<(String, String)>> {
    let Some(mut values) = cli.positionals(2, None)? else {
        return Ok(None);
    };
    if values.is_empty() {
        return Err(Usage::new("a device id is required").into());
    }
    if values.len() == 1 {
        return Err(Usage::new("an action id is required").into());
    }
    let action_id = values.pop().unwrap();
    Ok(Some((values.pop().unwrap(), action_id)))
}
fn action_cmd(cli: Cli<'_>) -> Result<()> {
    let Some((id, action_id)) = parse_device_and_action(cli)? else {
        return Ok(());
    };
    with_tenant(async |client, tenant| {
        print_action(
            &id,
            &client.get_device_action(tenant, &id, &action_id).await?,
        );
        Ok(())
    })
}
fn cancel_action(cli: Cli<'_>) -> Result<()> {
    let Some((id, action_id)) = parse_device_and_action(cli)? else {
        return Ok(());
    };
    with_tenant(async |client, tenant| {
        let device_action = client.cancel_device_action(tenant, &id, &action_id).await?;
        println!(
            "Cancelled {} action {} for {id}.",
            action_type_text(&device_action.action_type),
            device_action.id
        );
        Ok(())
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
                ("dev_3", None)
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
                ("dev_4", Some("D"))
            ]),
            "4"
        );
    }
}
