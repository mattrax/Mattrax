//! `mttx tenant ...`: list, delete and restore tenants.

use lexopt::prelude::*;

use super::{Action, Command, print_action_help, with_server, with_tenant};
use crate::error::{Error, Usage};
use crate::prompt;

pub const COMMAND: Command = Command {
    name: "tenant",
    about: "List, delete and restore tenants",
    actions: &[LIST, LS, DELETE, RESTORE],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List tenants",
    usage: "mttx tenant list [--deleted] [--server <url>]",
    run: list,
};
const LS: Action = Action {
    name: "ls",
    about: "List tenants",
    usage: "mttx tenant ls [--deleted] [--server <url>]",
    run: list,
};
const DELETE: Action = Action {
    name: "delete",
    about: "Delete a tenant (recoverable for 30 days)",
    usage: "mttx tenant delete [--yes]",
    run: delete,
};
const RESTORE: Action = Action {
    name: "restore",
    about: "Restore a deleted tenant",
    usage: "mttx tenant restore",
    run: restore,
};

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut deleted = false;
    let mut server = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("deleted") => deleted = true,
            Long("server") => server = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_server(server, async |client| {
        let list = client.list_tenants(deleted).await?;
        if list.items.is_empty() {
            println!("No tenants.");
            return Ok(());
        }
        println!(
            "{:<32} {:<24} {:<10} DELETED/RESTORE BY",
            "ID", "NAME", "ACTIVE"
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
    let mut yes = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Short('y') | Long("yes") => yes = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_tenant(async |client, tenant| {
        if !yes {
            let record = client.get_tenant(tenant).await?;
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
        let deleted = client.delete_tenant(tenant).await?;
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
    if !super::no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let restored = client.restore_tenant(tenant).await?;
        println!("Restored tenant {} ({})", restored.id, restored.name);
        Ok::<(), Error>(())
    })
}
