//! `mttx apple ...`: Apple MDM APNs certificate setup, import and status.
//!
//! The APNs certificate is server state, not configuration. Importing a
//! certificate makes it active immediately, so renewals need no deployment.

use std::path::PathBuf;
use std::time::Duration;

use lexopt::prelude::*;
use mttx_api::{
    AppleApnsCertificateSummary, AppleApnsRequestState, ImportAppleApnsRequest, ServiceOutboxState,
};
use mttx_client::Client;
use mttx_client::config as config_file;
use mttx_config::{PolicyEntry, ResolvedConfig};

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};
use crate::prompt;

pub const COMMAND: Command = Command {
    name: "apple",
    about: "Apple device management",
    actions: &[APNS],
    run: None,
};

const APNS: Action = Action {
    name: "apns",
    about: "Set up, renew, import and inspect the Apple APNs certificate",
    usage: "mttx apple apns <setup|import|status>",
    run: apns,
};

/// Whether the configuration manages Apple devices and so needs an APNs certificate.
pub fn uses_apple(config: &ResolvedConfig) -> bool {
    config
        .policies
        .iter()
        .any(|entry| matches!(entry, PolicyEntry::Apple(_)))
        || config
            .tenant
            .apple
            .as_ref()
            .is_some_and(|apple| apple.enrollment.is_some())
}

fn apns(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_action_help(action);
            Ok(())
        }
        Some(Value(value)) if value == "setup" => setup(parser),
        Some(Value(value)) if value == "import" => import(parser),
        Some(Value(value)) if value == "status" => status(parser),
        Some(Value(value)) => Err(Usage::new(format!(
            "unknown apple apns subcommand '{}'; expected setup, import or status",
            value.to_string_lossy()
        ))
        .into()),
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => Err(Usage::new("apple apns requires a subcommand: setup, import or status").into()),
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}

fn setup(parser: &mut lexopt::Parser) -> Result<(), Error> {
    let mut apple_id_arg = None;
    let mut no_open = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                println!("Usage: mttx apple apns setup [--apple-id <id>] [--no-open]");
                println!();
                println!("Creates or renews the tenant's APNs certificate. Run it again to renew.");
                return Ok(());
            }
            Long("apple-id") => apple_id_arg = Some(parser.value()?.string()?),
            Long("no-open") => no_open = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    let output_path = PathBuf::from("apple-apns-csr.plist");
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let active = client.get_apple_apns(&tenant).await?.active;
        if let Some(active) = &active {
            println!(
                "Renewing the APNs certificate for topic {} (expires {}).",
                active.topic, active.not_after
            );
        }
        let apple_id =
            match apple_id_arg.or_else(|| active.as_ref().map(|active| active.apple_id.clone())) {
                Some(value) if !value.trim().is_empty() => value.trim().to_owned(),
                _ => prompt::ask("Apple ID used for the Push Certificates Portal: ")?,
            };
        if apple_id.trim().is_empty() {
            return Err(Usage::new("an Apple ID is required").into());
        }
        let created = client.start_apple_apns_request(&tenant, &apple_id).await?;
        println!("Request: {}", created.id);
        println!("CSR fingerprint: {}", created.csr_fingerprint);
        if let Some(outbox_id) = &created.outbox_id {
            println!("Waiting for Mattrax Services to sign the CSR...");
            let deadline = tokio::time::Instant::now() + Duration::from_secs(24 * 60 * 60);
            loop {
                if tokio::time::Instant::now() > deadline {
                    return Err("timed out waiting for the signing request".into());
                }
                let item = client.get_tenant_service_outbox(&tenant, outbox_id).await?;
                match item.state {
                    ServiceOutboxState::Done => {
                        let plist = item.result.ok_or_else(|| {
                            crate::error::msg(
                                "the signing request finished without a plist".to_owned(),
                            )
                        })?;
                        finish_plist(&output_path, &plist, &apple_id, active.as_ref())?;
                        return Ok::<(), Error>(());
                    }
                    ServiceOutboxState::Failed => {
                        return Err(format!(
                            "the signing request failed: {}",
                            item.last_error
                                .unwrap_or_else(|| "unknown error".to_owned())
                        )
                        .into());
                    }
                    ServiceOutboxState::Pending => {}
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
        println!("Open this URL to verify your email and approve the CSR:");
        println!("  {}", created.verification_url);
        if !no_open {
            let _ = open_browser(&created.verification_url);
        }
        println!("Waiting for approval...");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15 * 60);
        loop {
            if tokio::time::Instant::now() > deadline {
                return Err("timed out waiting for the signing request".into());
            }
            let status = client.get_apple_apns(&tenant).await?;
            let Some(pending) = status.pending else {
                return Err("the signing request is no longer pending".into());
            };
            if pending.id != created.id {
                return Err("the pending signing request was replaced".into());
            }
            match pending.state {
                AppleApnsRequestState::Signed => {
                    if let Some(plist) = pending.plist {
                        finish_plist(&output_path, &plist, &apple_id, active.as_ref())?;
                        return Ok::<(), Error>(());
                    }
                }
                AppleApnsRequestState::Expired | AppleApnsRequestState::Denied => {
                    return Err(pending
                        .error
                        .unwrap_or_else(|| "the signing request failed".to_owned())
                        .into());
                }
                AppleApnsRequestState::Pending => {}
                AppleApnsRequestState::Imported => {
                    return Err("the signing request was already imported".into());
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    })
}

fn finish_plist(
    output_path: &PathBuf,
    plist: &str,
    apple_id: &str,
    active: Option<&AppleApnsCertificateSummary>,
) -> Result<(), Error> {
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, plist)
        .map_err(|error| format!("invalid plist encoding: {error}"))?;
    std::fs::write(output_path, bytes)
        .map_err(|error| format!("could not write '{}': {error}", output_path.display()))?;
    println!("Wrote {}", output_path.display());
    println!("Sign in to https://identity.apple.com/pushcert as {apple_id} and upload it.");
    if let Some(active) = active {
        println!(
            "Choose Renew on the existing certificate for {}. Creating a new certificate changes the topic and every enrolled device would have to re-enroll.",
            active.topic
        );
    }
    println!("Then download the certificate and run:");
    println!("  mttx apple apns import <certificate.pem>");
    Ok(())
}

fn open_browser(url: &str) -> Result<(), std::io::Error> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
}

fn read(path: &PathBuf) -> Result<String, Error> {
    std::fs::read_to_string(path)
        .map_err(|error| format!("could not read '{}': {error}", path.display()).into())
}

fn import(parser: &mut lexopt::Parser) -> Result<(), Error> {
    const USAGE: &str = "Usage: mttx apple apns import <certificate.pem> [--key <key.pem> --apple-id <id>] [--force]";
    let mut file_arg = None;
    let mut key_arg = None;
    let mut apple_id_arg = None;
    let mut force = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                println!("{USAGE}");
                println!();
                println!("Imports the certificate from Apple and makes it active immediately.");
                println!(
                    "Without --key the certificate must match the request from `mttx apple apns setup`."
                );
                println!("Pass --key to import a certificate and key created elsewhere.");
                return Ok(());
            }
            Long("key") => key_arg = Some(PathBuf::from(parser.value()?.string()?)),
            Long("apple-id") => apple_id_arg = Some(parser.value()?.string()?),
            Long("force") => force = true,
            Value(value) => {
                if file_arg.is_some() {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                file_arg = Some(PathBuf::from(value.string()?));
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let file = file_arg.ok_or_else(|| Usage::new(USAGE))?;
    let private_key = key_arg.as_ref().map(read).transpose()?;
    let apple_id = match (&private_key, apple_id_arg) {
        (Some(_), None) => Some(prompt::ask("Apple ID the certificate was created with: ")?),
        (_, apple_id) => apple_id,
    };
    let mut request = ImportAppleApnsRequest {
        certificate: read(&file)?,
        private_key,
        apple_id,
        force,
    };
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let imported = match client.import_apple_apns(&tenant, &request).await {
            Err(mttx_client::Error::Api(api)) if api.problem.code == "apns-topic-change" => {
                eprintln!("warning: {}", api.problem.detail);
                if !prompt::confirm("Replace the active certificate anyway?", false)? {
                    return Err("import cancelled".into());
                }
                request.force = true;
                client.import_apple_apns(&tenant, &request).await?
            }
            result => result?,
        };
        println!("Imported and activated the APNs certificate.");
        print_certificate("", &imported);
        Ok::<(), Error>(())
    })
}

fn print_certificate(indent: &str, certificate: &AppleApnsCertificateSummary) {
    println!("{indent}Topic: {}", certificate.topic);
    println!("{indent}Fingerprint: {}", certificate.fingerprint);
    println!("{indent}Apple ID: {}", certificate.apple_id);
    println!("{indent}Valid from: {}", certificate.not_before);
    println!("{indent}Valid until: {}", certificate.not_after);
    println!(
        "{indent}Imported: {} by {}",
        certificate.imported_at, certificate.imported_by
    );
}

fn status(parser: &mut lexopt::Parser) -> Result<(), Error> {
    if let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                println!("Usage: mttx apple apns status");
                return Ok(());
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let status = client.get_apple_apns(&tenant).await?;
        match &status.active {
            Some(active) => {
                println!("Active certificate:");
                print_certificate("  ", active);
            }
            None => println!("No APNs certificate. Run `mttx apple apns setup` to create one."),
        }
        if let Some(pending) = status.pending {
            println!("Pending request:");
            println!("  Id: {}", pending.id);
            println!("  State: {}", pending.state.as_str());
            println!("  Apple ID: {}", pending.apple_id);
            if !pending.verification_url.is_empty() {
                println!("  Verification URL: {}", pending.verification_url);
            }
            if let Some(error) = pending.error {
                println!("  Error: {error}");
            }
        }
        if status.history.len() > 1 {
            println!("Certificate history:");
            for item in &status.history {
                println!(
                    "  {} {} (valid {} to {}, imported {} by {})",
                    item.topic,
                    item.fingerprint,
                    item.not_before,
                    item.not_after,
                    item.imported_at,
                    item.imported_by
                );
            }
        }
        for warning in status.warnings {
            eprintln!("warning: {warning}");
        }
        Ok::<(), Error>(())
    })
}
