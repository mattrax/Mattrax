//! `mttx tenants ...`: the tenants the signed-in person can reach.

use lexopt::prelude::*;

use super::{Action, Command, print_action_help, with_server};
use crate::error::{Error, Usage};

pub const COMMAND: Command = Command {
    name: "tenants",
    about: "List the tenants you can reach on a server",
    actions: &[LIST, LS],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List tenants you can reach",
    usage: "mttx tenants list [--deleted] [--server <url>]",
    run: list,
};

const LS: Action = Action {
    name: "ls",
    about: "List tenants you can reach",
    usage: "mttx tenants ls [--deleted] [--server <url>]",
    run: list,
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
        let list = client
            .list_tenants(deleted)
            .await
            .map_err(crate::error::client)?;
        if list.items.is_empty() {
            println!("No tenants.");
            return Ok(());
        }
        println!(
            "{:<28} {:<24} {:<8} {:<8} DELETED",
            "ID", "NAME", "ACTIVE", "PERMS"
        );
        for entry in list.items {
            let tenant = entry.tenant;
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
                "{:<28} {:<24} {:<8} {:<8} {}",
                tenant.id,
                tenant.name,
                active,
                entry.permissions.len(),
                deleted_text
            );
        }
        Ok::<(), Error>(())
    })
}
