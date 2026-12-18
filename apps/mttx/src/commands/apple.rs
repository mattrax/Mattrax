use super::{Action, Command, action, command, print_action_help, with_tenant};
use crate::error::{Error, Usage};
use crate::prompt;
use lexopt::prelude::*;
use mttx_api::{AppleApnsCertificateSummary, AppleApnsRequestState, ImportAppleApnsRequest};
use mttx_config::{PolicyEntry, ResolvedConfig};
use std::path::PathBuf;
use std::time::Duration;
pub const COMMAND: Command = command("apple", "Apple device management", &[APNS]);
const APNS: Action = action(
    "apns",
    "Set up, renew, import and inspect the Apple APNs certificate",
    "mttx apple apns <setup|import|status>",
    apns,
);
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
fn setup(parser: &mut lexopt::Parser) -> Result<(), Error> {
    let mut apple_id_arg = None;
    let mut no_open = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                println!(
                    "Usage: mttx apple apns setup [--apple-id <id>] [--no-open]\n\nCreates or renews the tenant's APNs certificate. Run it again to renew."
                );
                return Ok(());
            }
            Long("apple-id") => apple_id_arg = Some(parser.value()?.string()?),
            Long("no-open") => no_open = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let output_path = PathBuf::from("apple-apns-csr.plist");
    with_tenant(async |client, tenant| {
        let active = client.get_apple_apns(tenant).await?.active;
        if let Some(active) = &active {
            println!(
                "Renewing the APNs certificate for topic {} (expires {}).",
                active.topic, active.not_after
            );
        }
        let apple_id =
            match apple_id_arg.or_else(|| active.as_ref().map(|active| active.apple_id.clone())) {
                Some(value) if !value.trim().is_empty() => value.trim().to_owned(),
                _ => prompt::ask("Apple ID used for the Push Certificates Portal: ")
                    .map_err(crate::error::msg)?,
            };
        if apple_id.trim().is_empty() {
            return Err(Usage::new("an Apple ID is required").into());
        }
        let created = client.start_apple_apns_request(tenant, &apple_id).await?;
        println!(
            "Request: {}\nCSR fingerprint: {}\nOpen this URL to verify your email and approve the CSR:\n  {}",
            created.id, created.csr_fingerprint, created.verification_url
        );
        if !no_open {
            let _ = open_browser(&created.verification_url);
        }
        println!("Waiting for approval...");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15 * 60);
        loop {
            if tokio::time::Instant::now() > deadline {
                return Err("timed out waiting for the signing request".into());
            }
            let status = client.get_apple_apns(tenant).await?;
            let Some(pending) = status.pending else {
                return Err("the signing request is no longer pending".into());
            };
            if pending.id != created.id {
                return Err("the pending signing request was replaced".into());
            }
            match pending.state {
                AppleApnsRequestState::Signed => {
                    if let Some(plist) = pending.plist {
                        let bytes = base64::Engine::decode(
                            &base64::engine::general_purpose::STANDARD,
                            plist,
                        )
                        .map_err(|error| format!("invalid plist encoding: {error}"))?;
                        std::fs::write(&output_path, bytes).map_err(|error| {
                            format!("could not write '{}': {error}", output_path.display())
                        })?;
                        println!("Wrote {}", output_path.display());
                        println!(
                            "Sign in to https://identity.apple.com/pushcert as {apple_id} and upload it."
                        );
                        if let Some(active) = &active {
                            println!(
                                "Choose Renew on the existing certificate for {}. Creating a new certificate changes the topic and every enrolled device would have to re-enroll.",
                                active.topic
                            );
                        }
                        println!(
                            "Then download the certificate and run:\n  mttx apple apns import <certificate.pem>"
                        );
                        return Ok(());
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
                println!(
                    "{USAGE}\n\nImports the certificate from Apple and makes it active immediately.\nWithout --key the certificate must match the request from `mttx apple apns setup`.\nPass --key to import a certificate and key created elsewhere."
                );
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
    with_tenant(async |client, tenant| {
        let imported = match client.import_apple_apns(tenant, &request).await {
            Err(mttx_client::Error::Api(api)) if api.problem.code == "apns-topic-change" => {
                eprintln!("warning: {}", api.problem.detail);
                if !prompt::confirm("Replace the active certificate anyway?", false)? {
                    return Err("import cancelled".into());
                }
                request.force = true;
                client.import_apple_apns(tenant, &request).await?
            }
            result => result?,
        };
        println!("Imported and activated the APNs certificate.");
        print_certificate("", &imported);
        Ok(())
    })
}
fn print_certificate(indent: &str, certificate: &AppleApnsCertificateSummary) {
    println!(
        "{indent}Topic: {}\n{indent}Fingerprint: {}\n{indent}Apple ID: {}\n{indent}Valid from: {}\n{indent}Valid until: {}\n{indent}Imported: {} by {}",
        certificate.topic,
        certificate.fingerprint,
        certificate.apple_id,
        certificate.not_before,
        certificate.not_after,
        certificate.imported_at,
        certificate.imported_by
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
    with_tenant(async |client, tenant| {
        let status = client.get_apple_apns(tenant).await?;
        match &status.active {
            Some(active) => {
                println!("Active certificate:");
                print_certificate("  ", active);
            }
            None => println!("No APNs certificate. Run `mttx apple apns setup` to create one."),
        }
        if let Some(pending) = status.pending {
            println!(
                "Pending request:\n  Id: {}\n  State: {}\n  Apple ID: {}\n  Verification URL: {}",
                pending.id,
                pending.state.as_str(),
                pending.apple_id,
                pending.verification_url
            );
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
        Ok(())
    })
}
