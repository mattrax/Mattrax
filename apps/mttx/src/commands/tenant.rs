use super::{Action, Command, action, command, parse, parse_tenant, with_metadata};
use crate::error::{Error, Usage};
use crate::prompt;
use lexopt::prelude::*;
use mttx_domain::TenantId;
pub const COMMAND: Command = command(
    "tenant",
    "List, delete and restore tenants",
    &[LIST, LS, DELETE, RESTORE],
);
const LIST: Action = action("list", "List tenants", "mttx tenant list [--deleted]", list);
const LS: Action = action("ls", "List tenants", "mttx tenant ls [--deleted]", list);
const DELETE: Action = action(
    "delete",
    "Delete a tenant (recoverable for 30 days)",
    "mttx tenant delete [--tenant <id>] [--yes]",
    delete,
);
const RESTORE: Action = action(
    "restore",
    "Restore a deleted tenant",
    "mttx tenant restore <id>",
    restore,
);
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
    with_metadata(async |client, _| {
        let list = client.list_tenants(args.deleted).await?;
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
        Ok(())
    })
}
fn delete(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    #[derive(Default)]
    struct Args {
        tenant: Option<TenantId>,
        yes: bool,
    }
    let Some(args) = parse::<Args>(parser, action, |o: &mut Args, arg| match arg {
        Long("tenant") => Ok(Some(|o: &mut Args, v: String| {
            o.tenant = Some(parse_tenant(&v)?);
            Ok(())
        })),
        Short('y') | Long("yes") => {
            o.yes = true;
            Ok(None)
        }
        arg => Err(Usage::unexpected(arg).into()),
    })?
    else {
        return Ok(());
    };
    with_metadata(async |client, metadata| {
        let tenant = match args.tenant {
            Some(tenant) => tenant,
            None => metadata.tenant_id()?,
        };
        if !args.yes {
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
        Ok(())
    })
}
fn restore(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    #[derive(Default)]
    struct Args {
        tenant: Option<String>,
    }
    let Some(args) = parse::<Args>(parser, action, |o: &mut Args, arg| match arg {
        Value(value) => {
            o.tenant = Some(value.string()?);
            Ok(None)
        }
        arg => Err(Usage::unexpected(arg).into()),
    })?
    else {
        return Ok(());
    };
    let tenant = parse_tenant(
        &args
            .tenant
            .ok_or_else(|| Usage::new("a tenant id is required"))?,
    )?;
    with_metadata(async |client, _| {
        let restored = client.restore_tenant(&tenant).await?;
        println!("Restored tenant {} ({})", restored.id, restored.name);
        Ok(())
    })
}
