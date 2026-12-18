use super::*;
use mttx_client::secret;
use mttx_domain::SecretName;
pub const COMMAND: Command = command(
    "secret",
    "Create, list and delete tenant secrets",
    &[LIST, LS, CREATE, DELETE, REMOVE, RM],
);
actions! {
    LIST = ("list", "List secrets", "mttx secret list [--deleted]", list),
    LS = ("ls", "List secrets", "mttx secret ls [--deleted]", list),
    CREATE = ("create", "Add a new version of a secret", "mttx secret create [name]", create),
    DELETE = ("delete", "Delete a secret", "mttx secret delete [name]", delete),
    REMOVE = ("remove", "Delete a secret", "mttx secret remove [name]", delete),
    RM = ("rm", "Delete a secret", "mttx secret rm [name]", delete),
}
fn ask_name(cli: &mut Cli<'_>) -> Result<Option<SecretName>> {
    #[derive(Default)]
    struct Args {
        name: Option<String>,
    }
    let positional = |o: &mut Args, value: String| {
        if o.name.is_some() {
            return Err(Usage::new(format!("unexpected argument '{value}'")).into());
        }
        o.name = Some(value);
        Ok(())
    };
    let Some(args) = cli.args(&[], Some(positional))? else {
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
fn list(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct Args {
        deleted: bool,
    }
    let options: &[OptionSpec<Args>] = &[flag(None, "deleted", |o| o.deleted = true)];
    let Some(args) = cli.args(options, None)? else {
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
fn create(mut cli: Cli<'_>) -> Result<()> {
    let Some(name) = ask_name(&mut cli)? else {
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
fn delete(mut cli: Cli<'_>) -> Result<()> {
    let Some(name) = ask_name(&mut cli)? else {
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
