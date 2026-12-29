//! `mttx tenant ...`: show, delete and restore the configuration's tenant.

use lexopt::prelude::*;
use mttx_api::TenantPath;
use mttx_client::Client;
use mttx_domain::TenantId;

use crate::commands::{Kind, Node, no_args, print_help, with_tenant};
use crate::error::{Error, Usage};
use crate::prompt;

pub const COMMAND: Node = Node {
    name: "tenant",
    about: "Show, delete and restore the configuration's tenant",
    usage: "mttx tenant <action>",
    kind: Kind::Group {
        children: &[SHOW, DELETE, RESTORE],
        default: None,
    },
};

const SHOW: Node = Node {
    name: "show",
    about: "Show the tenant, your permissions and its warnings",
    usage: "mttx tenant show",
    kind: Kind::Leaf(show),
};

const DELETE: Node = Node {
    name: "delete",
    about: "Delete the tenant (recoverable until its restore date)",
    usage: "mttx tenant delete [--yes]",
    kind: Kind::Leaf(delete),
};

const RESTORE: Node = Node {
    name: "restore",
    about: "Restore a deleted tenant",
    usage: "mttx tenant restore",
    kind: Kind::Leaf(restore),
};

fn show(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let view = client
            .get_tenant(TenantPath {
                tenant: tenant.clone(),
            })
            .await
            .map_err(crate::error::client)?;
        let server = client.server().to_owned();
        let tenant_record = &view.tenant;
        println!("Tenant: {} ({})", tenant_record.name, tenant_record.id);
        println!("Web: {server}/t/{}", tenant_record.id);
        println!("Enrollment URL: {server}/enroll/{}", tenant_record.id);
        match &tenant_record.active_deployment {
            Some(deployment) => println!("Active deployment: {deployment}"),
            None => println!("Active deployment: none"),
        }
        if view.permissions.is_empty() {
            println!("Your permissions: none");
        } else {
            println!("Your permissions: {}", view.permissions.join(", "));
        }
        crate::commands::admin::services::print_tenant_services(&view.services);
        let warnings = view
            .warnings
            .iter()
            .map(|issue| (issue.code.as_ref(), issue.message.as_str()))
            .collect::<Vec<_>>();
        if warnings.is_empty() {
            println!("Warnings: none");
        } else {
            println!("Warnings:");
            for (code, message) in warnings {
                println!("  {code}: {message}");
            }
        }
        Ok::<(), Error>(())
    })
}

fn delete(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut yes = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Short('y') | Long("yes") => yes = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_tenant(async |client, tenant| {
        if !yes {
            confirm_name(client, tenant).await?;
        }
        let deleted = client
            .delete_tenant(TenantPath {
                tenant: tenant.clone(),
            })
            .await
            .map_err(crate::error::client)?;
        println!("Deleted tenant {} ({})", deleted.id, deleted.name);
        if let Some(restore_by) = deleted.restore_by {
            println!("It can be restored until {restore_by} with `mttx tenant restore`");
        }
        Ok::<(), Error>(())
    })
}

/// Asks the person to type the tenant's name before deleting it.
async fn confirm_name(client: &Client, tenant: &TenantId) -> Result<(), Error> {
    let name = client
        .get_tenant(TenantPath {
            tenant: tenant.clone(),
        })
        .await
        .map_err(crate::error::client)?
        .tenant
        .name;
    let typed = prompt::ask(&format!(
        "Type the tenant name '{name}' to confirm deletion: "
    ))?;
    if typed != name {
        return Err(crate::error::msg(
            "tenant name did not match; deletion cancelled".to_owned(),
        ));
    }
    Ok(())
}

fn restore(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let restored = client
            .restore_tenant(TenantPath {
                tenant: tenant.clone(),
            })
            .await
            .map_err(crate::error::client)?;
        println!("Restored tenant {} ({})", restored.id, restored.name);
        Ok::<(), Error>(())
    })
}
