//! `mttx tenant ...`: show, delete and restore the configuration's tenant.

use lexopt::prelude::*;
use mttx_api::{TenantLinkInfo, TenantLinkStatus};
use mttx_client::Client;
use mttx_domain::TenantId;

use super::{Action, Command, no_args, print_action_help, with_tenant};
use crate::error::{Error, Usage};
use crate::prompt;

pub const COMMAND: Command = Command {
    name: "tenant",
    about: "Show, delete and restore the configuration's tenant",
    actions: &[SHOW, DELETE, RESTORE],
    run: None,
};

const SHOW: Action = Action {
    name: "show",
    about: "Show the tenant, your permissions, its warnings and its links",
    usage: "mttx tenant show",
    run: show,
};

const DELETE: Action = Action {
    name: "delete",
    about: "Delete the tenant (recoverable until its restore date)",
    usage: "mttx tenant delete [--yes]",
    run: delete,
};

const RESTORE: Action = Action {
    name: "restore",
    about: "Restore a deleted tenant",
    usage: "mttx tenant restore",
    run: restore,
};

fn show(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut rotate = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("rotate-enrollment-url") => rotate = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_tenant(async |client, tenant| {
        if rotate {
            let rotated = client
                .rotate_enrollment_url(tenant)
                .await
                .map_err(crate::error::client)?;
            println!("Enrollment URL: {}", rotated.url);
            println!("The previous enrollment URL no longer works.");
        }
        let view = client
            .get_tenant(tenant)
            .await
            .map_err(crate::error::client)?;
        let server = client.server().to_owned();
        let tenant_record = &view.tenant;
        println!("Tenant: {} ({})", tenant_record.name, tenant_record.id);
        println!("Web: {server}/t/{}", tenant_record.id);
        match tenant_record.active_deployment {
            Some(version) => println!("Active deployment: v{version}"),
            None => println!("Active deployment: none"),
        }
        if view.permissions.is_empty() {
            println!("Your permissions: none");
        } else {
            println!("Your permissions: {}", view.permissions.join(", "));
        }
        if let Some(url) = &view.enrollment_url {
            println!("Enrollment URL: {url}");
        }
        print_link(view.link.as_ref());
        let warnings = view
            .warnings
            .iter()
            .map(|issue| (issue.code.as_str(), issue.message.as_str()))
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

fn print_link(link: Option<&TenantLinkInfo>) {
    match link {
        Some(link) => {
            let status = match link.status {
                TenantLinkStatus::Active => "active",
                TenantLinkStatus::Revoked => "revoked",
            };
            println!("Cloud Services link: {} ({status})", link.id);
            if let Some(billing) = link.billing_status {
                println!("Billing: {billing:?}");
            }
            if let Some(url) = &link.billing_url {
                println!("Billing URL: {url}");
            }
            if let Some(error) = &link.last_error {
                println!(
                    "Last Cloud Services error: {} ({})",
                    error.message, error.code
                );
            }
        }
        None => println!("Cloud Services link: not linked"),
    }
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
            confirm_name(client, tenant).await?;
        }
        let deleted = client
            .delete_tenant(tenant)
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
        .get_tenant(tenant)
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

fn restore(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let restored = client
            .restore_tenant(tenant)
            .await
            .map_err(crate::error::client)?;
        println!("Restored tenant {} ({})", restored.id, restored.name);
        Ok::<(), Error>(())
    })
}
