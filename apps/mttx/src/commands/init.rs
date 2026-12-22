//! `mttx init`: create a tenant and its initial configuration.

use std::path::Path;

use lexopt::prelude::*;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};
use crate::prompt;
use crate::signin;
use mttx_client::{CLOUD_URL, Client, Credentials, auth, normalise_server};

/// Guidance for coding agents working in a tenant's configuration repository.
const AGENTS_MD: &str = include_str!("../../templates/AGENTS.md");

pub const COMMAND: Command = Command {
    name: "init",
    about: "Create a tenant and initial configuration",
    actions: &[],
    run: Some(run),
};

pub const ACTION: Action = Action {
    name: "init",
    about: "Create a tenant and initial configuration at --config (default ./mattrax.yaml)",
    usage: "mttx init [--config <path>] [--server <url>]",
    run: run_action,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    run_action(parser, &ACTION)
}

fn run_action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut server = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("server") => server = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let config_path = crate::host::init_config_path()?;
    if crate::host::is_file(&config_path)? {
        return Err(format!(
            "a configuration already exists at '{}'; run `mttx validate` to check it",
            config_path.display()
        )
        .into());
    }

    super::block_on(init(server, &config_path))
}

async fn init(server: Option<String>, config_path: &Path) -> Result<(), Error> {
    let server = server
        .map(|server| normalise_server(&server))
        .unwrap_or_else(|| CLOUD_URL.to_owned());
    let cloud = server == CLOUD_URL;

    let mut probe = Client::new(&server, crate::host::context()?)?;
    let health = probe
        .health()
        .await
        .map_err(|error| crate::error::msg(format!("server '{server}' is not usable: {error}")))?;
    if let Some(error) = &health.error {
        return Err(format!("server '{server}' reported unhealthy: {error}").into());
    }

    let context = crate::host::context()?;
    let stored = Credentials::load(&context)
        .map_err(crate::error::msg)?
        .get(&server)
        .is_some();
    if !stored {
        let credential = signin::sign_in(&server).await?;
        auth::save_credential(&context, &server, credential)?;
    }

    let mut client = Client::new(&server, context)?;
    let session = client.session().await?;
    println!(
        "Signed in as {}",
        session.email.as_deref().unwrap_or(&session.subject)
    );

    let name = ask_tenant_name()?;
    let response = client.create_tenant(name, None).await?;
    let tenant = response.tenant;

    let mut yaml = String::new();
    yaml.push_str("tenant:\n");
    yaml.push_str(&format!("  id: {}\n", tenant.id));
    if !cloud {
        yaml.push_str(&format!("  server: {}\n", yaml_string(&server)));
    }
    yaml.push_str(&format!("  name: {}\n", yaml_string(&tenant.name)));
    crate::host::write_file(config_path, yaml.as_bytes())?;

    println!("Created tenant {}", tenant.id);
    println!("Wrote {}", config_path.display());

    let directory = config_path.parent().unwrap_or_else(|| Path::new("."));
    let agents_path = directory.join("AGENTS.md");
    if crate::host::is_file(&agents_path)? {
        println!(
            "Skipped {} because it already exists",
            agents_path.display()
        );
    } else {
        crate::host::write_file(&agents_path, AGENTS_MD.as_bytes())?;
        println!("Wrote {}", agents_path.display());
    }

    if prompt::stdin_is_terminal()
        && prompt::confirm(
            "Link this tenant to Mattrax Services for APNs signing and email?",
            false,
        )?
        && let Err(error) =
            super::services::link_tenant(&mut client, &tenant.id, None, None, true).await
    {
        eprintln!("warning: could not link the tenant: {error}");
        eprintln!("Run `mttx services link` to try again later.");
    }
    println!();
    println!("Next steps:");
    println!("  1. Run `mttx validate` to check the configuration");
    println!("  2. Run `mttx deployment create -m 'Initial deployment'`");
    Ok(())
}

fn ask_tenant_name() -> Result<String, Error> {
    loop {
        let name = prompt::ask("Tenant name: ")?;
        if !name.trim().is_empty() {
            return Ok(name.trim().to_owned());
        }
        eprintln!("Tenant name cannot be empty.");
    }
}

fn yaml_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{}\"", value.replace('"', "\\\"")))
}
