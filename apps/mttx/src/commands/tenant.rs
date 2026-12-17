//! `mttx tenant ...`: list, delete and restore tenants.

use lexopt::prelude::*;
use mttx_domain::TenantId;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};
use crate::prompt;
use mttx_client::Client;
use mttx_client::config as config_file;

pub const COMMAND: Command = Command {
    name: "tenant",
    about: "List, delete and restore tenants",
    actions: &[LIST, LS, DELETE, RESTORE],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List tenants",
    usage: "mttx tenant list [--deleted]",
    run: list,
};
const LS: Action = Action {
    name: "ls",
    about: "List tenants",
    usage: "mttx tenant ls [--deleted]",
    run: list,
};
const DELETE: Action = Action {
    name: "delete",
    about: "Delete a tenant (recoverable for 30 days)",
    usage: "mttx tenant delete [--tenant <id>] [--yes]",
    run: delete,
};
const RESTORE: Action = Action {
    name: "restore",
    about: "Restore a deleted tenant",
    usage: "mttx tenant restore <id>",
    run: restore,
};

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}

fn server_from_metadata() -> Result<String, Error> {
    Ok(config_file::load_metadata()?.server_url())
}

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut deleted = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("deleted") => deleted = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let server = server_from_metadata()?;
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let list = client.list_tenants(deleted).await?;
        if list.items.is_empty() {
            println!("No tenants.");
            return Ok(());
        }
        println!(
            "{:<32} {:<24} {:<10} {}",
            "ID", "NAME", "ACTIVE", "DELETED/RESTORE BY"
        );
        for tenant in list.items {
            let active = tenant
                .active_deployment
                .map(|version| format!("v{version}"))
                .unwrap_or_default();
            let deleted_text = match (tenant.deleted_at, tenant.restore_by) {
                (Some(deleted_at), Some(restore_by)) => {
                    format!("deleted {deleted_at}, restore by {restore_by}")
                }
                (Some(deleted_at), None) => format!("deleted {deleted_at}"),
                _ => String::new(),
            };
            println!(
                "{:<32} {:<24} {:<10} {}",
                tenant.id, tenant.name, active, deleted_text
            );
        }
        Ok::<(), Error>(())
    })
}

fn delete(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut tenant_arg: Option<TenantId> = None;
    let mut yes = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("tenant") => {
                let value = parser.value()?.string()?;
                tenant_arg = Some(TenantId::parse(&value).map_err(|error| error.to_string())?);
            }
            Short('y') | Long("yes") => yes = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = match tenant_arg {
        Some(tenant) => tenant,
        None => metadata.tenant_id()?,
    };
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        if !yes {
            let record = client.get_tenant(&tenant).await?;
            let typed = prompt::ask(&format!(
                "Type the tenant name '{}' to confirm deletion: ",
                record.name
            ))?;
            if typed != record.name {
                return Err("tenant name did not match; deletion cancelled"
                    .to_owned()
                    .into());
            }
        }
        let deleted = client.delete_tenant(&tenant).await?;
        println!("Deleted tenant {} ({})", deleted.id, deleted.name);
        if let Some(restore_by) = deleted.restore_by {
            println!(
                "It can be restored until {restore_by} with `mttx tenant restore {}`",
                deleted.id
            );
        }
        Ok::<(), Error>(())
    })
}

fn restore(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut tenant_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => tenant_arg = Some(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let text = tenant_arg.ok_or_else(|| Usage::new("a tenant id is required"))?;
    let tenant = TenantId::parse(&text).map_err(|error| error.to_string())?;
    let server = server_from_metadata()?;
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let restored = client.restore_tenant(&tenant).await?;
        println!("Restored tenant {} ({})", restored.id, restored.name);
        Ok::<(), Error>(())
    })
}
