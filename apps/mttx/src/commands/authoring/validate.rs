//! `mttx validate`: resolve and check a configuration.
//!
//! The rules (access, roles, providers) are checked offline by `mttx-config`
//! against the same permission catalogue the server uses. Secret checks and
//! APNs status need the server, and are skipped when there is no sign-in.

use std::path::Path;

use lexopt::prelude::*;
use mttx_api::TenantPath;
use mttx_client::deployment;
use mttx_config::{Resolved, ResolvedConfig};

use super::lint;
use crate::commands::{
    Configured, Kind, Node, block_on, print_config_warnings, selected_config_with_definitions,
};
use crate::error::{Error, Reported, Usage};

pub const COMMAND: Node = Node {
    name: "validate",
    about: "Resolve and validate the configuration",
    usage: "mttx validate [--offline] [--config <path>]",
    kind: Kind::Leaf(run),
};

fn run(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut offline = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                crate::commands::print_help(action);
                return Ok(());
            }
            Long("offline") => offline = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let (path, resolved, sources) = selected_config_with_definitions(offline)?;
    print_config_warnings(&resolved);
    print_hints(&resolved);
    for source in &sources {
        println!(
            "definitions: {} {} ({} definitions)",
            source.manifest.name,
            source.manifest.version,
            source.definitions.len()
        );
    }

    lint::config(&resolved, sources)?.print();

    if offline {
        println!("warning: --offline: skipping secret checks");
    } else {
        check_with_server(&path, &resolved)?;
    }

    println!(
        "Configuration {} is valid ({} asset(s), {} secret reference(s))",
        path.display(),
        resolved.assets().count(),
        resolved.secret_refs.len()
    );
    Ok(())
}

/// Checks that need the server: secret references and APNs state. Skipped with
/// a warning when there is no sign-in for the server.
fn check_with_server(path: &Path, resolved: &Resolved) -> Result<(), Error> {
    if resolved.config.tenant.id.is_none() {
        println!("warning: tenant.id is not set: skipping secret checks");
        return Ok(());
    }
    let Configured {
        tenant: tenant_id,
        server,
    } = Configured::new(path, resolved)?;
    let outcome = block_on(crate::commands::signed_in(
        &server,
        &tenant_id,
        false,
        async |client| {
            let diagnostics = deployment::check_secrets(client, &tenant_id, resolved)
                .await
                .map_err(crate::error::client)?;
            let warnings = if crate::commands::uses_apple(&resolved.config) {
                match client.get_apple_apns(TenantPath { tenant: tenant_id.clone() }).await {
                Ok(status) if status.certificates.is_empty() => vec![
                    "Apple policies and enrollment need an APNs certificate; run `mttx apple apns setup`".to_owned(),
                ],
                Ok(status) => status
                    .warnings
                    .into_iter()
                    .map(|warning| format!("[{}] {}", warning.code, warning.message))
                    .collect(),
                Err(error) => vec![format!("could not check APNs status: {error}")],
            }
            } else {
                Vec::new()
            };
            Ok::<_, Error>((diagnostics, warnings))
        },
    ));
    let (diagnostics, warnings) = match outcome {
        Ok(outcome) => outcome,
        Err(error) if is_not_signed_in(&error) => {
            println!("warning: not signed in to {server}: skipping secret checks");
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    if !diagnostics.is_empty() {
        return Err(Reported(diagnostics.render()).into());
    }
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

fn is_not_signed_in(error: &Error) -> bool {
    error
        .downcast_ref::<mttx_client::Error>()
        .is_some_and(|error| {
            matches!(
                error,
                mttx_client::Error::NotSignedIn { .. }
                    | mttx_client::Error::TenantSignInNeeded { .. }
            )
        })
}

/// Setup steps the configuration implies but can't check: DNS records and the
/// CI identities it trusts.
fn print_hints(resolved: &Resolved) {
    let config: &ResolvedConfig = &resolved.config;
    if let Some(domain) = &config.tenant.domain {
        println!(
            "hint: DNS: run `mttx domains` to see and check the records for {}",
            domain.as_str()
        );
    }
    for provider in &config.tenant.providers {
        let Some(oidc) = &provider.oidc else { continue };
        if provider.is_token_provider() {
            match ci_issuer(&oidc.issuer) {
                Some(CiIssuer::GithubActions) => println!(
                    "hint: provider `{}`: GitHub Actions tokens name the repository in `sub`; pin `repository_id` in its access claims so a renamed repository can't inherit access",
                    provider.id
                ),
                Some(CiIssuer::AwsOutboundFederation) => println!(
                    "hint: provider `{}`: AWS tokens name the role ARN in `sub`; set the access `subject` to the role that should deploy",
                    provider.id
                ),
                None => {}
            }
        }
    }
}

/// The CI issuers `mttx` knows how to advise on.
enum CiIssuer {
    GithubActions,
    AwsOutboundFederation,
}

fn ci_issuer(issuer: &str) -> Option<CiIssuer> {
    if issuer == "https://token.actions.githubusercontent.com" {
        Some(CiIssuer::GithubActions)
    } else if issuer.ends_with(".tokens.sts.global.api.aws") {
        Some(CiIssuer::AwsOutboundFederation)
    } else {
        None
    }
}
