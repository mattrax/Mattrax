//! `mttx services ...`: link the configuration's tenant to Mattrax Cloud
//! Services, or unlink it.

use lexopt::prelude::*;
use mttx_client::machines::{Link, LinkEffect, LinkError, LinkEvent, LinkReport, LinkState};
use mttx_client::{Client, Context};
use mttx_domain::TenantId;
use mttx_machine::{Cx, run};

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

async fn link_tenant(client: &Client, tenant: &TenantId) -> Result<(), Error> {
    let context = crate::host::context()?;
    run_link(client, tenant, &context).await
}

async fn run_link(client: &Client, tenant: &TenantId, context: &Context) -> Result<(), Error> {
    let mut state: Option<LinkState> = None;
    let mut event = LinkEvent::Begin;
    loop {
        let cx = Cx {
            now: context.clock.now().to_offset_date_time(),
            entropy: context,
        };
        let transition = run::<Link>(state.as_ref(), event, &cx).map_err(|error| match error {
            LinkError::SessionExpired => crate::error::client(mttx_client::Error::session_expired()),
            other => crate::error::msg(other.to_string()),
        })?;
        let (_, next) = transition.into_parts();
        state = next.state;
        let mut next_event = None;
        for effect in next.effects {
            match effect {
                LinkEffect::CheckTenant => {
                    let result = client.get_tenant_typed(tenant).await;
                    next_event = Some(LinkEvent::TenantChecked(result));
                }
                LinkEffect::StartLink => {
                    let result = client.start_tenant_services_link_typed(tenant).await;
                    next_event = Some(LinkEvent::Started(result));
                }
                LinkEffect::OpenBrowser { approve_url } => {
                    println!("Open this URL to approve the link and add billing:");
                    println!("  {approve_url}");
                    open_browser(&approve_url);
                }
                LinkEffect::Report(report) => match report {
                    LinkReport::AlreadyLinked => {
                        println!("The tenant is already linked to Mattrax Cloud Services.");
                    }
                    LinkReport::Waiting => println!("Waiting for approval..."),
                    LinkReport::Linked => {
                        println!("Linked the tenant to Mattrax Cloud Services.");
                    }
                },
                LinkEffect::PollTenant => {
                    let result = client.get_tenant_typed(tenant).await;
                    next_event = Some(LinkEvent::Polled(result));
                }
                LinkEffect::Sleep(duration) => {
                    let duration = std::time::Duration::try_from(duration)
                        .map_err(|error| crate::error::msg(format!("invalid sleep: {error}")))?;
                    tokio::time::sleep(duration).await;
                    next_event = Some(LinkEvent::Due);
                }
            }
        }
        if let Some(next_event) = next_event {
            event = next_event;
        } else if matches!(state, Some(LinkState::Linked)) {
            return Ok(());
        } else if matches!(state, Some(LinkState::TimedOut)) {
            return Err(crate::error::msg(
                "the approval expired before it was granted; run `mttx services link` again"
                    .to_owned(),
            ));
        } else {
            return Err(crate::error::msg("the link ended unexpectedly".to_owned()));
        }
    }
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
