//! `mttx services ...`: the tenant's link to Mattrax Services and its warnings.

use lexopt::prelude::*;
use mttx_api::{TenantLinkStatus, TenantServices};
use mttx_client::Client;
use mttx_client::config as config_file;
use mttx_domain::TenantId;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};

pub const COMMAND: Command = Command {
    name: "services",
    about: "Mattrax Services link and tenant warnings",
    actions: &[STATUS],
    run: None,
};

const STATUS: Action = Action {
    name: "status",
    about: "Show the tenant's Mattrax Services link and any warnings",
    usage: "mttx services status [--tenant <id>]",
    run: status,
};

fn status(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut tenant_arg: Option<TenantId> = None;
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
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = match tenant_arg {
        Some(tenant) => tenant,
        None => metadata.tenant_id()?,
    };
    let server = metadata.server_url();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}"))?;
    runtime.block_on(async {
        let mut client = Client::new(&server)?;
        let services = client.get_tenant_services(&tenant).await?;
        print_status(&services);
        Ok::<(), Error>(())
    })
}

fn print_status(services: &TenantServices) {
    match &services.link {
        Some(link) => {
            let status = match link.status {
                TenantLinkStatus::Pending => "pending",
                TenantLinkStatus::Active => "active",
                TenantLinkStatus::Revoked => "revoked",
                TenantLinkStatus::Replaced => "replaced",
            };
            println!("Link: {} ({status})", link.id);
        }
        None => println!("Link: not linked to Mattrax Services"),
    }
    if services.warnings.is_empty() {
        println!("Warnings: none");
        return;
    }
    println!("Warnings:");
    for warning in &services.warnings {
        println!("  {}: {}", warning.code, warning.message);
    }
}
