//! `mttx services ...`: link the configuration's tenant to Mattrax Services, or
//! unlink it.

use std::time::Duration;

use lexopt::prelude::*;
use mttx_api::{TenantLinkStatus, TenantServices};
use mttx_client::{Client, Polled, wait};
use mttx_domain::TenantId;
use mttx_machine::Answer;

use super::{Action, Command, no_args, print_action_help, with_tenant};
use crate::error::{Error, Usage};
use crate::signin::open_browser;

pub const COMMAND: Command = Command {
    name: "services",
    about: "Link the tenant to Mattrax Services, or unlink it",
    actions: &[LINK, UNLINK],
    run: None,
};

const LINK: Action = Action {
    name: "link",
    about: "Link the tenant to Mattrax Services (opens the approval page)",
    usage: "mttx services link",
    run: link,
};

const UNLINK: Action = Action {
    name: "unlink",
    about: "Unlink the tenant from Mattrax Services",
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
    let started = client
        .start_tenant_services_link(tenant)
        .await
        .map_err(crate::error::client)?;
    println!("Link: {}", started.link_id);
    match started.status {
        TenantLinkStatus::Active => {
            println!("The tenant is linked to Mattrax Services.");
            return Ok(());
        }
        TenantLinkStatus::Revoked => {
            return Err(crate::error::msg(
                "the link was revoked; unlink it, then run `mttx services link` again".to_owned(),
            ));
        }
        TenantLinkStatus::Replaced => {
            return Err(crate::error::msg("another server holds this link".to_owned()));
        }
        TenantLinkStatus::Pending => {}
    }
    if let Some(url) = &started.authorize_url {
        println!("Open this URL to approve the link and add billing:");
        println!("  {url}");
        open_browser(url);
    }
    if let Some(code) = &started.user_code {
        println!("Code: {code}");
    }
    println!("Waiting for approval...");

    let context = crate::host::context()?;
    let deadline = match started.expires_at {
        Some(expires_at) => expires_at,
        None => context.clock.now().add_minutes(60),
    };
    let outcome = wait::until(&context, Duration::from_secs(2), deadline, async || {
        let services = client.get_tenant_services(tenant).await?;
        Ok(match services.link.map(|link| link.status) {
            Some(TenantLinkStatus::Active) => Answer::Ready(()),
            Some(TenantLinkStatus::Pending) => Answer::Pending,
            _ => Answer::Refused,
        })
    })
    .await
    .map_err(crate::error::client)?;
    match outcome {
        Polled::Ready(()) => {
            println!("Linked the tenant to Mattrax Services.");
            Ok(())
        }
        Polled::Refused => Err(crate::error::msg(
            "the link was denied or expired; run `mttx services link` again".to_owned(),
        )),
        Polled::TimedOut => Err(crate::error::msg(
            "timed out waiting for the link to be approved".to_owned(),
        )),
    }
}

fn unlink(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let services = client
            .unlink_tenant_services(tenant)
            .await
            .map_err(crate::error::client)?;
        println!("Unlinked the tenant from Mattrax Services.");
        print_warnings(&services);
        Ok(())
    })
}

fn print_warnings(services: &TenantServices) {
    for warning in &services.warnings {
        eprintln!("warning: {}: {}", warning.code, warning.message);
    }
}
