//! `mttx services ...`: link the configuration's tenant to Mattrax Cloud
//! Services, or unlink it.

use std::time::Duration;

use lexopt::prelude::*;
use mttx_api::TenantLinkStatus;
use mttx_client::{Client, Polled, wait};
use mttx_domain::TenantId;
use mttx_machine::Answer;

use super::{Action, Command, no_args, print_action_help, with_tenant};
use crate::error::{Error, Usage};
use crate::signin::open_browser;

pub const COMMAND: Command = Command {
    name: "services",
    about: "Link the tenant to Mattrax Cloud Services, or unlink it",
    actions: &[LINK, UNLINK],
    run: None,
};

const LINK: Action = Action {
    name: "link",
    about: "Link the tenant to Mattrax Cloud Services (opens the approval page)",
    usage: "mttx services link",
    run: link,
};

const UNLINK: Action = Action {
    name: "unlink",
    about: "Unlink the tenant from Mattrax Cloud Services",
    usage: "mttx services unlink",
    run: unlink,
};

fn link(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    if let Some(arg) = parser.next()? {
        return match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                Ok(())
            }
            arg => Err(Usage::unexpected(arg).into()),
        };
    }
    with_tenant(async |client, tenant| link_tenant(client, tenant).await)
}

/// Starts the link and waits for it to become active. A link that is already
/// active counts as success, so running this again after an interruption is safe.
async fn link_tenant(client: &Client, tenant: &TenantId) -> Result<(), Error> {
    if is_active(client, tenant).await? {
        println!("The tenant is already linked to Mattrax Cloud Services.");
        return Ok(());
    }
    let started = client
        .start_tenant_services_link(tenant)
        .await
        .map_err(crate::error::client)?;
    println!("Open this URL to approve the link and add billing:");
    println!("  {}", started.approve_url);
    open_browser(&started.approve_url);
    println!("Waiting for approval...");

    let context = crate::host::context()?;
    let outcome = wait::until(
        &context,
        Duration::from_secs(2),
        started.expires_at,
        async || {
            Ok(if is_active(client, tenant).await? {
                Answer::Ready(())
            } else {
                Answer::Pending
            })
        },
    )
    .await
    .map_err(crate::error::client)?;
    match outcome {
        Polled::Ready(()) => {
            println!("Linked the tenant to Mattrax Cloud Services.");
            Ok(())
        }
        Polled::Refused => Err(crate::error::msg(
            "the link was refused; run `mttx services link` again".to_owned(),
        )),
        Polled::TimedOut => Err(crate::error::msg(
            "the approval expired before it was granted; run `mttx services link` again"
                .to_owned(),
        )),
    }
}

async fn is_active(client: &Client, tenant: &TenantId) -> Result<bool, mttx_client::Error> {
    let view = client.get_tenant(tenant).await?;
    Ok(view
        .link
        .is_some_and(|link| link.status == TenantLinkStatus::Active))
}

fn unlink(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        client
            .unlink_tenant_services(tenant)
            .await
            .map_err(crate::error::client)?;
        println!("Unlinked the tenant from Mattrax Cloud Services.");
        Ok::<(), Error>(())
    })
}
