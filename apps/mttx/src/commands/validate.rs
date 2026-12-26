//! `mttx validate`: resolve and check a configuration.
//!
//! The rules (access, roles, providers) are checked offline by `mttx-config`
//! against the same permission catalogue the server uses. Secret checks and
//! APNs status need the server, and are skipped when there is no sign-in.

use lexopt::prelude::*;
use mttx_client::deployment;
use mttx_config::{Resolved, ResolvedConfig};

use super::{Action, Command, block_on, print_config_warnings, selected_config, server_url};
use crate::error::{Error, Reported, Usage};

pub const COMMAND: Command = Command {
    name: "validate",
    about: "Resolve and validate the configuration",
    actions: &[],
    run: Some(run),
};

pub const ACTION: Action = Action {
    name: "validate",
    about: "Resolve and validate the configuration",
    usage: "mttx validate [--offline] [--config <path>]",
    run: run_action,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    run_action(parser, &ACTION)
}

fn run_action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut offline = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                super::print_action_help(action);
                return Ok(());
            }
            Long("offline") => offline = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let (path, resolved) = selected_config()?;
    print_config_warnings(&resolved);
    print_hints(&resolved);

    if offline {
        println!("warning: --offline: skipping secret checks");
    } else {
        check_with_server(&resolved)?;
    }

    println!(
        "Configuration {} is valid ({} asset(s), {} secret reference(s))",
        path.display(),
        resolved.assets.len(),
        resolved.secret_refs.len()
    );
    Ok(())
}

/// Checks that need the server: secret references and APNs state. Skipped with
/// a warning when there is no sign-in for the server.
fn check_with_server(resolved: &Resolved) -> Result<(), Error> {
    let Some(tenant_id) = resolved.config.tenant.id.clone() else {
        println!("warning: tenant.id is not set: skipping secret checks");
        return Ok(());
    };
    let server = server_url(resolved);
    let outcome = block_on(super::signed_in(
        &server,
        &tenant_id,
        false,
        async |client| {
            let diagnostics = deployment::check_secrets(client, &tenant_id, resolved)
                .await
                .map_err(crate::error::client)?;
            let warnings = if super::apple::uses_apple(&resolved.config) {
                match client.get_apple_apns(&tenant_id).await {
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
    let server = server_url(resolved);
    let host = server
        .split("://")
        .nth(1)
        .unwrap_or(&server)
        .split('/')
        .next()
        .unwrap_or(&server)
        .split(':')
        .next()
        .unwrap_or(&server)
        .to_owned();
    if let Some(domain) = config
        .tenant
        .domain
        .as_ref()
        .and_then(|text| text.as_plain())
    {
        let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
        println!(
            "hint: DNS: androidenrollment.{domain} CNAME {host} (Android work-email enrollment)"
        );
        if let Some(id) = &config.tenant.id {
            println!(
                "hint: DNS: _mattrax.{domain} TXT \"{id}\" (proves the domain belongs to this tenant)"
            );
        }
    }
    for provider in &config.tenant.providers {
        let Some(oidc) = &provider.oidc else { continue };
        if provider.is_token_provider() {
            let issuer = oidc.issuer.as_plain().unwrap_or_default();
            match ci_issuer(issuer) {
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
