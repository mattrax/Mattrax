//! `mttx apple ...`: Apple MDM APNs certificate setup, import and status.
//!
//! The APNs certificate is server state, not configuration. Importing a
//! certificate makes it active immediately, so renewals need no deployment.

use std::path::{Path, PathBuf};

use lexopt::prelude::*;
use mttx_api::{
    AppleApnsCertificateSummary, EndpointError, ImportAppleApnsCertificateError,
    ImportAppleApnsRequest, StartAppleApnsRequest, TenantPath,
};
use mttx_client::CallError;
use mttx_config::{PolicyEntry, ResolvedConfig};

use super::{Kind, Node, no_args, print_help, with_tenant};
use crate::error::{Error, Usage};
use crate::prompt;

pub const COMMAND: Node = Node {
    name: "apple",
    about: "Apple device management",
    usage: "mttx apple <action>",
    kind: Kind::Group {
        children: &[APNS],
        default: None,
    },
};

const APNS: Node = Node {
    name: "apns",
    about: "Set up, renew, import and inspect the Apple APNs certificate",
    usage: "mttx apple apns <action>",
    kind: Kind::Group {
        children: &[SETUP, IMPORT, STATUS],
        default: None,
    },
};

const SETUP: Node = Node {
    name: "setup",
    about: "Create or renew the tenant's APNs certificate. Run it again to renew.",
    usage: "mttx apple apns setup [--apple-id <id>]",
    kind: Kind::Leaf(setup),
};

const IMPORT: Node = Node {
    name: "import",
    about: "Import the certificate from Apple and make it active immediately. Without --key the certificate must match the request from `mttx apple apns setup`. Pass --key to import a certificate and key created elsewhere.",
    usage: "mttx apple apns import <certificate.pem> [--key <key.pem> --apple-id <id>] [--force]",
    kind: Kind::Leaf(import),
};

const STATUS: Node = Node {
    name: "status",
    about: "Show the active APNs certificate, any pending request and the certificate history",
    usage: "mttx apple apns status",
    kind: Kind::Leaf(status),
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

fn setup(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut apple_id_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Long("apple-id") => apple_id_arg = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let output_path = PathBuf::from("apple-apns-csr.plist");
    with_tenant(async |client, tenant| {
        let active = client
            .get_apple_apns(TenantPath {
                tenant: tenant.clone(),
            })
            .await?
            .certificates
            .into_iter()
            .next();
        if let Some(active) = &active {
            println!(
                "Renewing the APNs certificate for topic {} (expires {}).",
                active.topic, active.not_after
            );
        }
        let apple_id = match apple_id_arg
            .clone()
            .or_else(|| active.as_ref().map(|active| active.apple_id.clone()))
        {
            Some(value) if !value.trim().is_empty() => value.trim().to_owned(),
            _ => prompt::ask("Apple ID used for the Push Certificates Portal: ")?,
        };
        if apple_id.trim().is_empty() {
            return Err(Usage::new("an Apple ID is required").into());
        }
        let created = client
            .start_apple_apns_request(
                TenantPath {
                    tenant: tenant.clone(),
                },
                StartAppleApnsRequest {
                    apple_id: apple_id.to_owned(),
                },
            )
            .await?;
        println!("Request: {}", created.id);
        println!("CSR fingerprint: {}", created.csr_fingerprint);
        finish_plist(&output_path, &created.plist, &apple_id, active.as_ref())?;
        Ok::<(), Error>(())
    })
}

fn finish_plist(
    output_path: &Path,
    plist: &str,
    apple_id: &str,
    active: Option<&AppleApnsCertificateSummary>,
) -> Result<(), Error> {
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, plist)
        .map_err(|error| format!("invalid plist encoding: {error}"))?;
    crate::host::write_file(output_path, &bytes)?;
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

fn read(path: &Path) -> Result<String, Error> {
    String::from_utf8(crate::host::read_file(path)?)
        .map_err(|error| format!("could not read '{}': {error}", path.display()).into())
}

fn import(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut file_arg = None;
    let mut key_arg = None;
    let mut apple_id_arg = None;
    let mut force = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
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
    let file = file_arg.ok_or_else(|| Usage::new(format!("Usage: {}", action.usage)))?;
    let private_key = key_arg.as_deref().map(read).transpose()?;
    let apple_id = match (&private_key, apple_id_arg) {
        (Some(_), None) => Some(prompt::ask("Apple ID the certificate was created with: ")?),
        (_, apple_id) => apple_id,
    };
    let request = ImportAppleApnsRequest {
        certificate: read(&file)?,
        private_key,
        apple_id,
        force,
    };
    with_tenant(async |client, tenant| {
        let mut request = request.clone();
        let imported = match client
            .import_apple_apns(
                TenantPath {
                    tenant: tenant.clone(),
                },
                &request,
            )
            .await
        {
            Err(CallError::Api(failure))
                if matches!(
                    failure.error,
                    ImportAppleApnsCertificateError::ApnsTopicChange { .. }
                ) =>
            {
                eprintln!("warning: {}", failure.error.detail());
                if !prompt::confirm("Replace the active certificate anyway?", false, "--force")? {
                    return Err("import cancelled".into());
                }
                request.force = true;
                client
                    .import_apple_apns(
                        TenantPath {
                            tenant: tenant.clone(),
                        },
                        &request,
                    )
                    .await
                    .map_err(mttx_client::Error::from)?
            }
            result => result.map_err(mttx_client::Error::from)?,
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

fn status(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let status = client
            .get_apple_apns(TenantPath {
                tenant: tenant.clone(),
            })
            .await?;
        match status.certificates.first() {
            Some(active) => {
                println!("Active certificate:");
                print_certificate("  ", active);
            }
            None => println!("No APNs certificate. Run `mttx apple apns setup` to create one."),
        }
        if let Some(request) = &status.request {
            println!("Pending request:");
            println!("  Id: {}", request.id);
            println!("  Apple ID: {}", request.apple_id);
            println!("  Created: {}", request.created_at);
        }
        if status.certificates.len() > 1 {
            println!("Certificate history:");
            for item in &status.certificates {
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
            eprintln!("warning: [{}] {}", warning.code, warning.message);
        }
        Ok::<(), Error>(())
    })
}
