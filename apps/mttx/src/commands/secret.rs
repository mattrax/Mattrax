//! `mttx secret ...`: manage encrypted tenant secrets.

use lexopt::prelude::*;
use mttx_config::ResolvedConfig;
use mttx_domain::{SecretName, TenantId};

use super::{Action, Command, print_action_help};
use crate::client::Client;
use crate::config_file;
use crate::error::{Error, Usage};
use crate::prompt;

pub const COMMAND: Command = Command {
    name: "secret",
    about: "Create, list and delete tenant secrets",
    actions: &[LIST, LS, CREATE, DELETE, REMOVE, RM],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List secrets",
    usage: "mttx secret list",
    run: list,
};
const LS: Action = Action {
    name: "ls",
    about: "List secrets",
    usage: "mttx secret ls",
    run: list,
};
const CREATE: Action = Action {
    name: "create",
    about: "Create or replace a secret",
    usage: "mttx secret create [name] [--redeploy | --no-redeploy]",
    run: create,
};
const DELETE: Action = Action {
    name: "delete",
    about: "Delete a secret",
    usage: "mttx secret delete [name]",
    run: delete,
};
const REMOVE: Action = Action {
    name: "remove",
    about: "Delete a secret",
    usage: "mttx secret remove [name]",
    run: delete,
};
const RM: Action = Action {
    name: "rm",
    about: "Delete a secret",
    usage: "mttx secret rm [name]",
    run: delete,
};

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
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
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let secrets = client.list_secrets(&tenant).await?;
        if secrets.items.is_empty() {
            println!("No secrets.");
        } else {
            println!("{:<24}  {:<24}  {}", "NAME", "CREATED", "UPDATED");
            for secret in secrets.items {
                println!(
                    "{:<24}  {:<24}  {}",
                    secret.name, secret.created_at, secret.updated_at
                );
            }
        }
        Ok::<(), Error>(())
    })
}

fn create(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut name_arg = None;
    let mut redeploy: Option<bool> = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("redeploy") => {
                if redeploy == Some(false) {
                    return Err(Usage::new("--redeploy and --no-redeploy cannot be used together").into());
                }
                redeploy = Some(true);
            }
            Long("no-redeploy") => {
                if redeploy == Some(true) {
                    return Err(Usage::new("--redeploy and --no-redeploy cannot be used together").into());
                }
                redeploy = Some(false);
            }
            Value(value) => {
                if name_arg.is_some() {
                    return Err(Usage::new(format!(
                        "unexpected argument '{}'",
                        value.to_string_lossy()
                    ))
                    .into());
                }
                name_arg = Some(
                    value
                        .into_string()
                        .map_err(|v| Usage::new(format!("name is not UTF-8: {}", v.to_string_lossy())))?,
                );
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let name_text = match name_arg {
        Some(name) => name,
        None => prompt::ask("Secret name: ")?,
    };
    let name = SecretName::parse(&name_text).map_err(|error| error.to_string())?;

    let value = if !prompt::stdin_is_terminal() {
        let raw = prompt::read_stdin()?;
        raw.trim_end_matches(&['\r', '\n'][..]).to_owned()
    } else {
        prompt::ask_hidden(&format!("Value for {name}: "))?
    };

    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let (created, info) = client.put_secret(&tenant, &name, &value).await?;
        if created {
            println!("Created secret {}", info.name);
        } else {
            println!("Replaced secret {}", info.name);
        }

        let active = client
            .list_deployments(&tenant, Some(1), None)
            .await
            .map(|list| list.active)
            .unwrap_or(None);
        let Some(active) = active else {
            return Ok(());
        };
        let referenced = match client.get_deployment_config(&tenant, active).await {
            Ok(config) => references_secret(&config, &name),
            Err(_) => false,
        };
        let should_redeploy = match redeploy {
            Some(value) => value && (referenced || value),
            None if referenced => prompt::confirm(
                &format!(
                    "The active deployment v{active} references {name}. Create a new deployment with the updated secret?"
                ),
                true,
            )?,
            None => false,
        };
        if should_redeploy {
            let deployment = client
                .redeploy_deployment(
                    &tenant,
                    active,
                    Some(format!("Update secret {name}")),
                )
                .await?;
            println!(
                "Created deployment v{} (pending approval)",
                deployment.version
            );
        }
        Ok::<(), Error>(())
    })
}

fn delete(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut name_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => {
                if name_arg.is_some() {
                    return Err(Usage::new(format!(
                        "unexpected argument '{}'",
                        value.to_string_lossy()
                    ))
                    .into());
                }
                name_arg = Some(
                    value
                        .into_string()
                        .map_err(|v| Usage::new(format!("name is not UTF-8: {}", v.to_string_lossy())))?,
                );
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let name_text = match name_arg {
        Some(name) => name,
        None => prompt::ask("Secret name: ")?,
    };
    let name = SecretName::parse(&name_text).map_err(|error| error.to_string())?;

    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let active = client
            .list_deployments(&tenant, Some(1), None)
            .await
            .map(|list| list.active)
            .unwrap_or(None);
        if let Some(active) = active
            && let Ok(config) = client.get_deployment_config(&tenant, active).await
            && references_secret(&config, &name)
        {
            eprintln!(
                "warning: active deployment v{active} references {name}; its snapshot keeps working"
            );
        }
        client.delete_secret(&tenant, &name).await?;
        println!("Deleted secret {name}");
        Ok::<(), Error>(())
    })
}

pub fn references_secret(config: &ResolvedConfig, name: &SecretName) -> bool {
    fn walk(value: &serde_json::Value, name: &SecretName) -> bool {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(serde_json::Value::String(found)) = map.get("$secret") {
                    return found == name.as_str();
                }
                map.values().any(|child| walk(child, name))
            }
            serde_json::Value::Array(items) => items.iter().any(|item| walk(item, name)),
            _ => false,
        }
    }
    serde_json::to_value(config)
        .map(|value| walk(&value, name))
        .unwrap_or(false)
}

#[allow(unused_imports)]
use TenantId as _TenantId;
