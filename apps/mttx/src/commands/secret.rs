use super::{Action, Command, action, command, parse, with_tenant};
use crate::error::{Error, Usage};
use crate::prompt;
use lexopt::prelude::*;
use mttx_client::secret;
use mttx_domain::SecretName;
pub const COMMAND: Command = command(
    "secret",
    "Create, list and delete tenant secrets",
    &[LIST, LS, CREATE, DELETE, REMOVE, RM],
);
const LIST: Action = action("list", "List secrets", "mttx secret list [--deleted]", list);
const LS: Action = action("ls", "List secrets", "mttx secret ls [--deleted]", list);
const CREATE: Action = action(
    "create",
    "Add a new version of a secret",
    "mttx secret create [name]",
    create,
);
const DELETE: Action = action(
    "delete",
    "Delete a secret",
    "mttx secret delete [name]",
    delete,
);
const REMOVE: Action = action(
    "remove",
    "Delete a secret",
    "mttx secret remove [name]",
    delete,
);
const RM: Action = action("rm", "Delete a secret", "mttx secret rm [name]", delete);
fn ask_name(
    parser: &mut lexopt::Parser,
    action: &'static Action,
) -> Result<Option<SecretName>, Error> {
    #[derive(Default)]
    struct Args {
        name: Option<String>,
    }
    let Some(args) = parse::<Args>(parser, action, |o: &mut Args, arg| match arg {
        Value(value) => {
            if o.name.is_some() {
                return Err(Usage::new(format!(
                    "unexpected argument '{}'",
                    value.to_string_lossy()
                ))
                .into());
            }
            o.name =
                Some(value.into_string().map_err(|v| {
                    Usage::new(format!("name is not UTF-8: {}", v.to_string_lossy()))
                })?);
            Ok(None)
        }
        arg => Err(Usage::unexpected(arg).into()),
    })?
    else {
        return Ok(None);
    };
    let name_text = match args.name {
        Some(name) => name,
        None => prompt::ask("Secret name: ")?,
    };
    Ok(Some(
        SecretName::parse(&name_text).map_err(|error| error.to_string())?,
    ))
}
fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    #[derive(Default)]
    struct Args {
        deleted: bool,
    }
    let Some(args) = parse::<Args>(parser, action, |o: &mut Args, arg| match arg {
        Long("deleted") => {
            o.deleted = true;
            Ok(None)
        }
        arg => Err(Usage::unexpected(arg).into()),
    })?
    else {
        return Ok(());
    };
    with_tenant(async |client, tenant| {
        let secrets = client.list_secrets(tenant, args.deleted).await?;
        if secrets.items.is_empty() {
            println!("No secrets.");
            return Ok(());
        }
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
        Ok(())
    })
}
fn create(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(name) = ask_name(parser, action)? else {
        return Ok(());
    };
    let value = if !prompt::stdin_is_terminal() {
        prompt::read_stdin()?
            .trim_end_matches(&['\r', '\n'][..])
            .to_owned()
    } else {
        prompt::ask_hidden(&format!("Value for {name}: "))?
    };
    with_tenant(async |client, tenant| {
        let info = client.put_secret(tenant, &name, &value).await?;
        println!("Created secret {}@{}", info.name, info.version);
        println!(
            "Update your configuration to reference !Secret {}@{}",
            info.name, info.version
        );
        Ok(())
    })
}
fn delete(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(name) = ask_name(parser, action)? else {
        return Ok(());
    };
    with_tenant(async |client, tenant| {
        if let Some(usage) = secret::active_usage(client, tenant, &name).await?
            && usage.referenced
        {
            eprintln!(
                "warning: active deployment v{} references {name}; its snapshot keeps working",
                usage.version
            );
        }
        client.delete_secret(tenant, &name).await?;
        println!("Deleted secret {name}");
        Ok(())
    })
}
