//! mttx enrollment: enrollment links and platform status.

use lexopt::prelude::*;
use mttx_api::DeviceMode;
use mttx_client::Client;
use mttx_client::config as config_file;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Reported, Usage};

pub const COMMAND: Command = Command {
    name: "enrollment",
    about: "Enrollment links and platform status",
    actions: &[SHOW, CREATE],
    run: None,
};

const SHOW: Action = Action {
    name: "show",
    about: "Show the enrollment link and platform status",
    usage: "mttx enrollment show",
    run: show,
};

const CREATE: Action = Action {
    name: "create",
    about: "Create a one-time enrollment token or link",
    usage: "mttx enrollment create [--platform android|apple] [--mode device_owner|work_profile] [--expires <seconds>]",
    run: create,
};

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}

fn show(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let path = metadata.path.clone();
    let resolved =
        mttx_config::resolve(&path).map_err(|diagnostics| Reported(diagnostics.render()))?;
    let server = resolved
        .config
        .tenant
        .server
        .clone()
        .unwrap_or_else(|| mttx_client::CLOUD_URL.to_owned());
    println!("Tenant: {}", resolved.config.tenant.name);
    if let Some(id) = &resolved.config.tenant.id {
        println!("Tenant id: {id}");
    }
    println!("Server: {server}");
    let domain = resolved
        .config
        .tenant
        .domain
        .as_ref()
        .and_then(|text| text.as_plain())
        .and_then(normalize_domain);
    match domain {
        Some(domain) => {
            let host = server
                .split("://")
                .nth(1)
                .unwrap_or(&server)
                .split('/')
                .next()
                .unwrap_or(&server)
                .split(':')
                .next()
                .unwrap_or(&server);
            println!("Email domain: {domain}");
            println!("DNS record: androidenrollment.{domain} CNAME {host}");
            println!(
                "Discovery URL: https://{host}/.well-known/mattrax-android-enrollment?domain={domain}"
            );
            println!(
                "Note: directory email discovery requires a publicly trusted TLS certificate on the enrollment host; a self-hosted server without one should use an administrator link or QR."
            );
        }
        None => {
            println!(
                "Warning: tenant.domain is not set, so email discovery (androidenrollment.<domain>) is unavailable."
            );
            println!(
                "Set tenant.domain or use 'mttx enrollment create' to generate an administrator link or QR provisioning data."
            );
        }
    }
    if resolved.config.policies.is_empty() {
        println!(
            "Warning: no policies are configured; enrolled devices will have an empty manifest."
        );
    } else {
        println!("Policies: {}", resolved.config.policies.len());
    }
    if let Some(apple) = &resolved.config.tenant.apple {
        println!(
            "Apple enrollment: {}",
            if apple.enrollment.is_some() {
                "enabled"
            } else {
                "disabled"
            }
        );
        if let Some(enrollment) = &apple.enrollment {
            if let Some(max) = enrollment.max_devices {
                println!("Apple device limit: {max}");
            }
            println!(
                "Apple enrollment code: {}",
                if enrollment.code.is_some() {
                    "required"
                } else {
                    "not required"
                }
            );
        }
        match &apple.apns {
            Some(apns) => println!(
                "Apple APNs: certificate {}@{}, private key {}@{} (Apple ID {})",
                apns.certificate.name,
                apns.certificate.version,
                apns.private_key.name,
                apns.private_key.version,
                apns.apple_id
            ),
            None => println!("Apple APNs: not configured"),
        }
    }
    Ok(())
}

fn normalize_domain(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let host = input
        .strip_prefix("https://")
        .or_else(|| input.strip_prefix("http://"))
        .unwrap_or(input);
    let host = host.split('/').next().unwrap_or(host);
    let host = host
        .split(':')
        .next()
        .unwrap_or(host)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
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

fn create(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut platform = "android".to_owned();
    let mut mode = None;
    let mut expires = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("platform") => platform = parser.value()?.string()?.to_ascii_lowercase(),
            Long("mode") => mode = Some(parse_mode(&parser.value()?.string()?)?),
            Long("expires") => {
                expires = Some(
                    parser
                        .value()?
                        .parse::<u32>()
                        .map_err(|error| Usage::new(format!("invalid --expires: {error}")))?,
                );
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    if platform == "apple" {
        return runtime()?.block_on(async {
            let mut client = Client::new(&server)?;
            let created = client.create_apple_enrollment(&tenant, expires).await?;
            println!("Token: {}", created.token);
            println!("Expires: {}", created.expires_at);
            println!("Enrollment link: {}", created.enroll_url);
            println!("Profile URL: {}", created.profile_url);
            println!(
                "Enrollment code: {}",
                if created.code_required {
                    "required"
                } else {
                    "not required"
                }
            );
            if let Some(max) = created.max_devices {
                println!("Device limit: {max}");
            }
            println!("The token is shown once and is stored hashed at rest.");
            Ok::<(), Error>(())
        });
    }
    if platform != "android" {
        return Err(Usage::new(format!(
            "unknown platform '{platform}'; expected android or apple"
        ))
        .into());
    }
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let created = client
            .create_android_enrollment(&tenant, mode, expires)
            .await?;
        println!("Token: {}", created.token);
        println!("Expires: {}", created.expires_at);
        if let Some(mode) = created.mode {
            let text = match mode {
                DeviceMode::DeviceOwner => "device_owner",
                DeviceMode::WorkProfile => "work_profile",
            };
            println!("Mode: {text}");
        }
        println!("Server: {}", created.server_url);
        println!("CA pin: {}", created.ca_pin);
        println!("Enrollment link: {}", created.enroll_uri);
        println!("QR payload: {}", created.qr_payload);
        println!("Provisioning extras:");
        for (key, value) in &created.provisioning_extras {
            println!("  {key}={value}");
        }
        println!("The token is shown once and is stored hashed at rest.");
        Ok::<(), Error>(())
    })
}
