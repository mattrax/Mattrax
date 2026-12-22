//! `mttx validate`: resolve and check a configuration offline.

use std::env;
use std::path::PathBuf;

use lexopt::prelude::*;

use super::{Action, Command, block_on, print_config_warnings, resolve_config, server_url};
use crate::error::{Error, Reported, Usage};
use mttx_client::config as config_file;
use mttx_client::deployment;
use mttx_client::{Client, Credentials};

pub const COMMAND: Command = Command {
    name: "validate",
    about: "Resolve and validate the configuration",
    actions: &[],
    run: Some(run),
};

pub const ACTION: Action = Action {
    name: "validate",
    about: "Resolve and validate the configuration",
    usage: "mttx validate [--offline] [file]",
    run: run_action,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    run_action(parser, &ACTION)
}

fn run_action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut offline = false;
    let mut file: Option<PathBuf> = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                super::print_action_help(action);
                return Ok(());
            }
            Long("offline") => offline = true,
            Value(value) => {
                if file.is_some() {
                    return Err(Usage::new(format!(
                        "unexpected argument '{}'",
                        value.to_string_lossy()
                    ))
                    .into());
                }
                file = Some(PathBuf::from(value));
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let path = match file {
        Some(path) => path,
        None => config_file::load_path().map_err(crate::error::msg)?,
    };
    let resolved = resolve_config(&path)?;
    print_config_warnings(&resolved);

    if offline {
        println!("warning: --offline: skipping secret checks");
    } else {
        let server = server_url(&resolved);
        let credentials = Credentials::load().map_err(crate::error::msg)?;
        let has_env = env::var("MTTX_TOKEN")
            .map(|token| !token.trim().is_empty())
            .unwrap_or(false);
        let normalised = mttx_client::normalise_server(&server);
        let has_credentials = has_env || credentials.get(&normalised).is_some();

        if !has_credentials {
            println!("warning: not signed in to {normalised}: skipping secret checks");
        } else if let Some(tenant_id) = resolved.config.tenant.id.clone() {
            let (diagnostics, status_warnings) = block_on(async {
                let mut client = Client::new(&server)?;
                let diagnostics =
                    deployment::check_secrets(&mut client, &tenant_id, &resolved).await?;
                let warnings = if super::apple::uses_apple(&resolved.config) {
                    match client.get_apple_apns(&tenant_id).await {
                            Ok(status) if status.active.is_none() => vec![
                                "Apple policies and enrollment need an APNs certificate; run `mttx apple apns setup`".to_owned(),
                            ],
                            Ok(status) => status.warnings,
                            Err(error) => vec![format!("could not check APNs status: {error}")],
                        }
                } else {
                    Vec::new()
                };
                Ok((diagnostics, warnings))
            })?;
            if !diagnostics.is_empty() {
                return Err(Reported(diagnostics.render()).into());
            }
            for warning in status_warnings {
                eprintln!("warning: {warning}");
            }
        } else {
            println!("warning: tenant.id is not set: skipping secret checks");
        }
    }

    println!(
        "Configuration {} is valid ({} asset(s), {} secret reference(s))",
        path.display(),
        resolved.assets.len(),
        resolved.secret_refs.len()
    );
    Ok(())
}
