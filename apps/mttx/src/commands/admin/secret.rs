//! `mttx secret ...`: manage encrypted tenant secrets.

use lexopt::prelude::*;
use mttx_api::ListState;
use mttx_api::{CreateSecretVersionRequest, ListSecretsQuery, SecretPath, TenantPath};
use mttx_domain::SecretName;

use crate::commands::{Kind, Node, positionals, print_help, with_tenant};
use crate::error::{Error, Usage};
use crate::prompt;
use mttx_client::secret;

pub const COMMAND: Node = Node {
    name: "secret",
    about: "Create, list and delete tenant secrets",
    usage: "mttx secret <action>",
    kind: Kind::Group {
        children: &[LIST, LS, CREATE, DELETE, REMOVE, RM],
        default: None,
    },
};

const LIST: Node = Node {
    name: "list",
    about: "List secrets",
    usage: "mttx secret list [--deleted | --all]",
    kind: Kind::Leaf(list),
};
const LS: Node = Node {
    name: "ls",
    about: "List secrets",
    usage: "mttx secret ls [--deleted | --all]",
    kind: Kind::Leaf(list),
};
const CREATE: Node = Node {
    name: "create",
    about: "Add a new version of a secret",
    usage: "mttx secret create [name]",
    kind: Kind::Leaf(create),
};
const DELETE: Node = Node {
    name: "delete",
    about: "Delete a secret",
    usage: "mttx secret delete [name]",
    kind: Kind::Leaf(delete),
};
const REMOVE: Node = Node {
    name: "remove",
    about: "Delete a secret",
    usage: "mttx secret remove [name]",
    kind: Kind::Leaf(delete),
};
const RM: Node = Node {
    name: "rm",
    about: "Delete a secret",
    usage: "mttx secret rm [name]",
    kind: Kind::Leaf(delete),
};

fn list(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut state = ListState::Active;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Long("deleted") => state = ListState::Deleted,
            Long("all") => state = ListState::All,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_tenant(async |client, tenant| {
        let secrets = client
            .list_secrets(
                TenantPath {
                    tenant: tenant.clone(),
                },
                ListSecretsQuery { state: Some(state) },
            )
            .await?;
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

/// The optional `[name]` argument, prompted for when absent. `None` after `--help`.
fn name_argument(
    parser: &mut lexopt::Parser,
    action: &'static Node,
) -> Result<Option<SecretName>, Error> {
    let Some(values) = positionals(parser, action, 1)? else {
        return Ok(None);
    };
    let text = match values.into_iter().next() {
        Some(name) => name,
        None => prompt::ask("Secret name: ")?,
    };
    Ok(Some(
        SecretName::parse(&text).map_err(|error| error.to_string())?,
    ))
}

fn create(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some(name) = name_argument(parser, action)? else {
        return Ok(());
    };

    let value = if !prompt::stdin_is_terminal() {
        let raw = prompt::read_stdin()?;
        raw.trim_end_matches(&['\r', '\n'][..]).to_owned()
    } else {
        prompt::ask_hidden(&format!("Value for {name}: "))?
    };

    with_tenant(async |client, tenant| {
        let info = client
            .create_secret_version(
                SecretPath {
                    tenant: tenant.clone(),
                    name: name.clone(),
                },
                CreateSecretVersionRequest {
                    value: value.to_owned(),
                },
            )
            .await?;
        println!("Created secret {}@{}", info.name, info.version);
        println!("Created by {}", info.created_by);
        println!(
            "Update your configuration to reference !Secret {}@{}",
            info.name, info.version
        );
        Ok::<(), Error>(())
    })
}

fn delete(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some(name) = name_argument(parser, action)? else {
        return Ok(());
    };

    with_tenant(async |client, tenant| {
        if let Some(usage) = secret::active_usage(client, tenant, &name).await?
            && usage.referenced
        {
            eprintln!(
                "warning: active deployment {} references {name}; its snapshot keeps working",
                usage.deployment
            );
        }
        client
            .delete_secret(SecretPath {
                tenant: tenant.clone(),
                name: name.clone(),
            })
            .await?;
        println!("Deleted secret {name}");
        Ok::<(), Error>(())
    })
}
