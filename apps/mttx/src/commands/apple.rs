//! `mttx apple ...`: Apple MDM APNs certificate linking and status.

use std::path::PathBuf;
use std::time::Duration;

use lexopt::prelude::*;
use mttx_api::AppleApnsRequestState;
use mttx_client::Client;
use mttx_client::config as config_file;
use mttx_domain::SecretName;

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
    about: "Set up, import and inspect Apple APNs certificates",
    usage: "mttx apple apns <setup|import|status>",
    run: apns,
};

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
    let mut cert_name_arg = None;
    let mut key_name_arg = None;
    let mut no_open = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                println!(
                    "Usage: mttx apple apns setup [--apple-id <id>] [--certificate-secret <name>] [--private-key-secret <name>] [--no-open]"
                );
                return Ok(());
            }
            Long("apple-id") => apple_id_arg = Some(parser.value()?.string()?),
            Long("certificate-secret") => cert_name_arg = Some(parser.value()?.string()?),
            Long("private-key-secret") => key_name_arg = Some(parser.value()?.string()?),
            Long("no-open") => no_open = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let path = metadata.path.clone();
    let resolved = mttx_config::resolve(&path).ok();
    let existing_apns = resolved
        .as_ref()
        .and_then(|resolved| resolved.config.tenant.apple.as_ref())
        .and_then(|apple| apple.apns.as_ref());
    let apple_id = match apple_id_arg.or_else(|| existing_apns.map(|apns| apns.apple_id.clone())) {
        Some(value) if !value.trim().is_empty() => value.trim().to_owned(),
        _ => prompt::ask("Apple ID used for the Push Certificates Portal: ")?,
    };
    if apple_id.trim().is_empty() {
        return Err(Usage::new("an Apple ID is required").into());
    }
    let certificate_secret = match cert_name_arg {
        Some(value) => Some(SecretName::parse(value).map_err(|error| error.to_string())?),
        None => existing_apns.map(|apns| apns.certificate.name.clone()),
    };
    let private_key_secret = match key_name_arg {
        Some(value) => Some(SecretName::parse(value).map_err(|error| error.to_string())?),
        None => existing_apns.map(|apns| apns.private_key.name.clone()),
    };
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    let output_path = PathBuf::from("apple-apns-csr.plist");
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let created = client
            .start_apple_apns_request(
                &tenant,
                &apple_id,
                certificate_secret,
                private_key_secret,
            )
            .await?;
        println!("Request: {}", created.id);
        println!("CSR fingerprint: {}", created.csr_fingerprint);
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
                        let bytes = base64::Engine::decode(
                            &base64::engine::general_purpose::STANDARD,
                            plist,
                        )
                        .map_err(|error| format!("invalid plist encoding: {error}"))?;
                        std::fs::write(&output_path, bytes).map_err(|error| {
                            format!("could not write '{}': {error}", output_path.display())
                        })?;
                        println!("Wrote {}", output_path.display());
                        println!("Upload it at https://identity.apple.com/pushcert using Apple ID {apple_id}.");
                        println!("Then download the certificate and run:");
                        println!("  mttx apple apns import cert.pem");
                        return Ok::<(), Error>(());
                    }
                }
                AppleApnsRequestState::Expired => {
                    return Err(pending
                        .error
                        .unwrap_or_else(|| "the signing request expired".to_owned())
                        .into());
                }
                AppleApnsRequestState::Denied => {
                    return Err(pending
                        .error
                        .unwrap_or_else(|| "the signing request was denied".to_owned())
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

fn import(parser: &mut lexopt::Parser) -> Result<(), Error> {
    let mut file_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                println!("Usage: mttx apple apns import <cert.pem>");
                return Ok(());
            }
            Value(value) => {
                if file_arg.is_some() {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                file_arg = Some(PathBuf::from(value.string()?));
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let file = file_arg.ok_or_else(|| Usage::new("a certificate file is required"))?;
    let certificate = std::fs::read_to_string(&file)
        .map_err(|error| format!("could not read '{}': {error}", file.display()))?;
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let imported = client.import_apple_apns(&tenant, &certificate).await?;
        println!("Topic: {}", imported.topic);
        println!("Fingerprint: {}", imported.fingerprint);
        println!("Valid from: {}", imported.not_before);
        println!("Valid until: {}", imported.not_after);
        println!(
            "Certificate reference: !Secret {}@{}",
            imported.certificate.name, imported.certificate.version
        );
        println!(
            "Private key reference: !Secret {}@{}",
            imported.private_key.name, imported.private_key.version
        );
        Ok::<(), Error>(())
    })?;
    let path = metadata.path.clone();
    let resolved = mttx_config::resolve(&path).ok();
    let existing_apns = resolved
        .as_ref()
        .and_then(|resolved| resolved.config.tenant.apple.as_ref())
        .and_then(|apple| apple.apns.as_ref());
    let apple_id = match existing_apns.map(|apns| apns.apple_id.clone()) {
        Some(value) => value,
        None => prompt::ask("Apple ID for the apns block: ")?,
    };
    // Re-read the imported references from the client result is not available here,
    // so ask the server status for the newest imported request's versions.
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    let (certificate, private_key) = runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let status = client.get_apple_apns(&tenant).await?;
        let latest = status
            .history
            .into_iter()
            .next()
            .ok_or_else(|| "server did not return the imported certificate".to_owned())?;
        let certificate = latest
            .certificate
            .ok_or_else(|| "imported certificate reference is missing".to_owned())?;
        let private_key = latest
            .private_key
            .ok_or_else(|| "imported private key reference is missing".to_owned())?;
        Ok::<(mttx_domain::SecretRef, mttx_domain::SecretRef), Error>((certificate, private_key))
    })?;
    if prompt::confirm(
        &format!("Update the apns block in '{}'?", path.display()),
        true,
    )? {
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("could not read '{}': {error}", path.display()))?;
        let updated =
            update_apns_block(&text, &apple_id, &certificate, &private_key).map_err(|error| {
                crate::error::msg(format!("could not update configuration: {error}"))
            })?;
        std::fs::write(&path, updated)
            .map_err(|error| format!("could not write '{}': {error}", path.display()))?;
        println!("Updated {}", path.display());
    } else {
        println!("Add this to your tenant block:");
        print_apns_block("  ", &apple_id, &certificate, &private_key);
    }
    Ok(())
}

fn print_apns_block(
    indent: &str,
    apple_id: &str,
    certificate: &mttx_domain::SecretRef,
    private_key: &mttx_domain::SecretRef,
) {
    println!("{indent}apns:");
    println!("{indent}  apple_id: '{}'", apple_id.replace('\'', "''"));
    println!(
        "{indent}  certificate: !Secret \"{}@{}\"",
        certificate.name, certificate.version
    );
    println!(
        "{indent}  private_key: !Secret \"{}@{}\"",
        private_key.name, private_key.version
    );
}

fn update_apns_block(
    text: &str,
    apple_id: &str,
    certificate: &mttx_domain::SecretRef,
    private_key: &mttx_domain::SecretRef,
) -> Result<String, String> {
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let Some(tenant_line) = lines.iter().position(|line| line.trim_end() == "tenant:") else {
        return Err("configuration has no top-level tenant block".to_owned());
    };
    let tenant_end = lines[tenant_line + 1..]
        .iter()
        .position(|line| {
            !line.trim().is_empty() && !line.starts_with(' ') && !line.starts_with('\t')
        })
        .map(|offset| tenant_line + 1 + offset)
        .unwrap_or(lines.len());
    let mut block = vec![
        "  apple:".to_owned(),
        "    apns:".to_owned(),
        format!("      apple_id: '{}'", apple_id.replace('\'', "''")),
        format!(
            "      certificate: !Secret \"{}@{}\"",
            certificate.name, certificate.version
        ),
        format!(
            "      private_key: !Secret \"{}@{}\"",
            private_key.name, private_key.version
        ),
    ];
    let apple_line = lines[tenant_line + 1..tenant_end]
        .iter()
        .position(|line| line == "  apple:")
        .map(|offset| tenant_line + 1 + offset);
    if let Some(apple_line) = apple_line {
        let apple_end = lines[apple_line + 1..tenant_end]
            .iter()
            .position(|line| {
                !line.trim().is_empty() && !line.starts_with("    ") && !line.starts_with('\t')
            })
            .map(|offset| apple_line + 1 + offset)
            .unwrap_or(tenant_end);
        let apns_line = lines[apple_line + 1..apple_end]
            .iter()
            .position(|line| line == "    apns:")
            .map(|offset| apple_line + 1 + offset);
        if let Some(apns_line) = apns_line {
            let apns_end = lines[apns_line + 1..apple_end]
                .iter()
                .position(|line| !line.trim().is_empty() && !line.starts_with("      "))
                .map(|offset| apns_line + 1 + offset)
                .unwrap_or(apple_end);
            let mut out = Vec::new();
            out.extend_from_slice(&lines[..apns_line]);
            out.extend_from_slice(&block[1..]);
            out.extend_from_slice(&lines[apns_end..]);
            return Ok(out.join("\n") + "\n");
        }
        let mut out = Vec::new();
        out.extend_from_slice(&lines[..apple_end]);
        out.extend_from_slice(&block[1..]);
        out.extend_from_slice(&lines[apple_end..]);
        return Ok(out.join("\n") + "\n");
    }
    let mut out = Vec::new();
    out.extend_from_slice(&lines[..tenant_end]);
    out.extend_from_slice(&block);
    out.extend_from_slice(&lines[tenant_end..]);
    block.clear();
    Ok(out.join("\n") + "\n")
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
        match status.active {
            Some(active) => {
                println!("Active certificate:");
                println!("  Topic: {}", active.topic);
                println!("  Fingerprint: {}", active.fingerprint);
                println!("  Valid from: {}", active.not_before);
                println!("  Valid until: {}", active.not_after);
                if let Some(cert) = active.certificate {
                    println!("  Certificate: !Secret {}@{}", cert.name, cert.version);
                }
                if let Some(key) = active.private_key {
                    println!("  Private key: !Secret {}@{}", key.name, key.version);
                }
            }
            None => println!("No active APNs certificate in the active deployment."),
        }
        if let Some(pending) = status.pending {
            println!("Pending request:");
            println!("  Id: {}", pending.id);
            println!("  State: {}", pending.state.as_str());
            println!("  Apple ID: {}", pending.apple_id);
            println!("  Verification URL: {}", pending.verification_url);
            if let Some(error) = pending.error {
                println!("  Error: {error}");
            }
        }
        if !status.history.is_empty() {
            println!("Certificate history:");
            for item in status.history {
                println!(
                    "  {} {} (valid {} to {})",
                    item.topic, item.fingerprint, item.not_before, item.not_after
                );
            }
        }
        for warning in status.warnings {
            eprintln!("warning: {warning}");
        }
        Ok::<(), Error>(())
    })
}
