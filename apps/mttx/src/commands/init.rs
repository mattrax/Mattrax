//! `mttx init`: create a tenant and initial configuration.

use std::env;
use std::fs;
use std::path::Path;

use lexopt::prelude::*;
use mttx_api::Registration;

use super::{Action, Command};
use crate::error::{Error, Reported, Usage};
use crate::prompt;
use crate::signin;
use mttx_client::config::CONFIG_NAMES;
use mttx_client::{CLOUD_URL, Client, Credentials, auth};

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
    about: "Create a tenant and initial configuration",
    usage: "mttx init [path]",
    run: run_action,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    run_action(parser, &ACTION)
}

fn run_action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut path = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                super::print_action_help(action);
                return Ok(());
            }
            Value(value) => {
                let value = value.into_string().map_err(|value| {
                    Usage::new(format!("path is not UTF-8: {}", value.to_string_lossy()))
                })?;
                if path.is_some() {
                    return Err(Usage::new(format!("unexpected argument '{value}'")).into());
                }
                path = Some(value);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let directory = path.unwrap_or_else(|| ".".to_owned());
    let directory = Path::new(&directory);
    if directory.exists() && !directory.is_dir() {
        return Err(format!("'{}' is not a directory", directory.display()).into());
    }
    if directory.is_dir() {
        for name in CONFIG_NAMES {
            let candidate = directory.join(name);
            if candidate.exists() {
                return Err(format!(
                    "a configuration already exists at '{}'; run `mttx auth login` to use it",
                    candidate.display()
                )
                .into());
            }
        }
    }

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}"))?
        .block_on(init(directory))
}

async fn init(directory: &Path) -> Result<(), Error> {
    let answer = prompt::ask("Server URL (leave empty for Mattrax Cloud): ")?;
    let (server, cloud) = if answer.trim().is_empty() {
        (CLOUD_URL.to_owned(), true)
    } else {
        (answer.trim().trim_end_matches('/').to_owned(), false)
    };

    let mut probe = Client::new(&server)?;
    let health = probe.health().await.map_err(|error| {
        crate::error::msg(format!("server '{}' is not usable: {error}", server))
    })?;
    if let Some(error) = &health.error {
        return Err(format!("server '{server}' reported unhealthy: {error}").into());
    }

    if health.registration == Registration::Disabled {
        return Err(format!(
            "server '{}' does not allow creating tenants (registration is disabled)",
            server
        )
        .into());
    }

    let (tenant, owner_email, owner_name) = match health.registration {
        Registration::Admin => {
            let admin_token = match env::var("MATTRAX_ADMIN_TOKEN") {
                Ok(token) if !token.trim().is_empty() => token.trim().to_owned(),
                _ => prompt::ask_hidden("Admin token: ")?,
            };
            let suggested = prompt::git_config("user.email");
            let owner_text = match &suggested {
                Some(email) => prompt::ask(&format!("Owner email [{email}]: "))?,
                None => prompt::ask("Owner email: ")?,
            };
            let owner_text = if owner_text.is_empty() {
                suggested.ok_or_else(|| "an owner email is required".to_owned())?
            } else {
                owner_text
            };
            let owner_email =
                mttx_domain::Email::parse(&owner_text).map_err(|error| error.to_string())?;
            let name = ask_tenant_name()?;

            let mut client = Client::with_token(&server, admin_token)?;
            let response = client
                .create_tenant(name, Some(owner_email.clone()))
                .await?;
            let grant = response.owner_grant.ok_or_else(|| {
                crate::error::msg("server did not return an owner OAuth grant".to_owned())
            })?;
            auth::save_credential(
                &server,
                signin::credential_from_grant(owner_email.clone(), grant)?,
            )?;
            (
                response.tenant,
                owner_email,
                prompt::git_config("user.name"),
            )
        }
        Registration::Open => {
            let credentials = Credentials::load().map_err(crate::error::msg)?;
            let has_stored = credentials
                .get(&mttx_client::normalise_server(&server))
                .is_some();
            let has_env = env::var("MTTX_TOKEN")
                .map(|token| !token.trim().is_empty())
                .unwrap_or(false);
            if !has_stored && !has_env {
                let credential = signin::sign_in(&server, false).await?;
                auth::save_credential(&server, credential)?;
            }
            let mut client = Client::new(&server)?;
            let me = client.get_me().await?;
            let owner_email = me.account.email;
            let name = ask_tenant_name()?;
            let response = client.create_tenant(name, None).await?;
            (
                response.tenant,
                owner_email,
                prompt::git_config("user.name"),
            )
        }
        Registration::Disabled => unreachable!(),
    };

    fs::create_dir_all(directory)
        .map_err(|error| format!("could not create '{}': {error}", directory.display()))?;
    let config_path = directory.join("mattrax.yaml");
    let mut yaml = String::new();
    yaml.push_str("tenant:\n");
    yaml.push_str(&format!("  id: {}\n", tenant.id));
    if !cloud {
        yaml.push_str(&format!("  server: {}\n", yaml_string(&server)));
    }
    yaml.push_str(&format!("  name: {}\n", yaml_string(&tenant.name)));
    yaml.push_str("accounts:\n");
    if let Some(owner_name) = &owner_name {
        yaml.push_str(&format!("  - name: {}\n", yaml_string(owner_name)));
        yaml.push_str(&format!(
            "    email: {}\n",
            yaml_string(owner_email.as_str())
        ));
    } else {
        yaml.push_str(&format!(
            "  - email: {}\n",
            yaml_string(owner_email.as_str())
        ));
    }
    fs::write(&config_path, yaml)
        .map_err(|error| format!("could not write '{}': {error}", config_path.display()))?;

    println!("Created tenant {}", tenant.id);
    println!("Wrote {}", config_path.display());

    let agents_path = directory.join("AGENTS.md");
    if agents_path.exists() {
        println!(
            "Skipped {} because it already exists",
            agents_path.display()
        );
    } else {
        fs::write(&agents_path, AGENTS_MD)
            .map_err(|error| format!("could not write '{}': {error}", agents_path.display()))?;
        println!("Wrote {}", agents_path.display());
    }
    if prompt::stdin_is_terminal()
        && prompt::confirm(
            "Link this tenant to Mattrax Services for APNs signing and email?",
            false,
        )?
    {
        match Client::new(&server) {
            Ok(mut client) => {
                if let Err(error) =
                    super::services::link_tenant(&mut client, &tenant.id, None, None, true).await
                {
                    eprintln!("warning: could not link the tenant: {error}");
                    eprintln!("Run `mttx services link` to try again later.");
                }
            }
            Err(error) => {
                eprintln!("warning: could not link the tenant: {error}");
            }
        }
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

#[allow(unused_imports)]
use Reported as _Reported;
