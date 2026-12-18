//! `mttx secret ...`: manage encrypted tenant secrets.

use lexopt::prelude::*;
use mttx_domain::SecretName;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};
use crate::prompt;
use mttx_client::Client;
use mttx_client::config as config_file;
use mttx_client::secret;

pub const COMMAND: Command = Command {
    name: "secret",
    about: "Create, list and delete tenant secrets",
    actions: &[LIST, LS, CREATE, DELETE, REMOVE, RM],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List secrets",
    usage: "mttx secret list [--deleted]",
    run: list,
};
const LS: Action = Action {
    name: "ls",
    about: "List secrets",
    usage: "mttx secret ls [--deleted]",
    run: list,
};
const CREATE: Action = Action {
    name: "create",
    about: "Add a new version of a secret",
    usage: "mttx secret create [name]",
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
    let mut include_deleted = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("deleted") => include_deleted = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let secrets = client.list_secrets(&tenant, include_deleted).await?;
        if secrets.items.is_empty() {
            println!("No secrets.");
        } else {
            println!(
                "{:<24}  {:<7}  {:<24}  {:<24}  DELETED",
                "NAME", "VERSION", "CREATED", "UPDATED"
            );
            for secret in secrets.items {
                println!(
                    "{:<24}  {:<7}  {:<24}  {:<24}  {}",
                    secret.name,
                    secret.latest_version,
                    secret.created_at,
                    secret.updated_at,
                    secret
                        .deleted_at
                        .map(|at| at.to_string())
                        .unwrap_or_default()
                );
            }
        }
        Ok::<(), Error>(())
    })
}

fn create(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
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
                name_arg = Some(value.into_string().map_err(|v| {
                    Usage::new(format!("name is not UTF-8: {}", v.to_string_lossy()))
                })?);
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
        let info = client.put_secret(&tenant, &name, &value).await?;
        println!("Created secret {}@{}", info.name, info.version);
        println!(
            "Update your configuration to reference !Secret {}@{}",
            info.name, info.version
        );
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
                name_arg = Some(value.into_string().map_err(|v| {
                    Usage::new(format!("name is not UTF-8: {}", v.to_string_lossy()))
                })?);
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
        if let Some(usage) = secret::active_usage(&mut client, &tenant, &name).await?
            && usage.referenced
        {
            eprintln!(
                "warning: active deployment v{} references {name}; its snapshot keeps working",
                usage.version
            );
        }
        client.delete_secret(&tenant, &name).await?;
        println!("Deleted secret {name}");
        Ok::<(), Error>(())
    })
}
