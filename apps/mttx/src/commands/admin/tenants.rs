//! `mttx tenants ...`: the tenants the signed-in person can reach, across
//! every session on the server and the Mattrax account.

use lexopt::prelude::*;
use mttx_api::ListState;

use crate::commands::{Kind, Node, block_on, print_help, target_server};
use crate::error::{Error, Usage};

pub const COMMAND: Node = Node {
    name: "tenants",
    about: "List the tenants you can reach on a server",
    usage: "mttx tenants <action>",
    kind: Kind::Group {
        children: &[LIST, LS],
        default: None,
    },
};

const LIST: Node = Node {
    name: "list",
    about: "List tenants you can reach",
    usage: "mttx tenants list [--deleted | --all] [--server <url>]",
    kind: Kind::Leaf(list),
};

const LS: Node = Node {
    name: "ls",
    about: "List tenants you can reach",
    usage: "mttx tenants ls [--deleted | --all] [--server <url>]",
    kind: Kind::Leaf(list),
};

fn list(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut state = ListState::Active;
    let mut server = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Long("deleted") => state = ListState::Deleted,
            Long("all") => state = ListState::All,
            Long("server") => server = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let server = target_server(server)?;
    block_on(async {
        let context = crate::host::context()?;
        let listed = mttx_client::tenants::list_all(&context, &server, state)
            .await
            .map_err(crate::error::client)?;
        for (provider, error) in &listed.skipped {
            eprintln!("warning: could not list tenants through {provider}: {error}");
        }
        if listed.list.items.is_empty() {
            println!("No tenants.");
            return Ok(());
        }
        println!(
            "{:<28} {:<24} {:<8} {:<8} DELETED",
            "ID", "NAME", "ACTIVE", "PERMS"
        );
        for entry in listed.list.items {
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
