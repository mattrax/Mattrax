//! `mttx services ...`: link a tenant to Mattrax Services and inspect its state.

use std::time::Duration;

use lexopt::prelude::*;
use mttx_api::{StartTenantLinkRequest, TenantLinkStatus, TenantServices};
use mttx_client::Client;
use mttx_client::config as config_file;
use mttx_domain::TenantId;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};

pub const COMMAND: Command = Command {
    name: "services",
    about: "Mattrax Services link and tenant warnings",
    actions: &[LINK, STATUS, RETRY, UNLINK],
    run: None,
};

const LINK: Action = Action {
    name: "link",
    about: "Link the tenant to Mattrax Services, or re-key an existing link",
    usage: "mttx services link [--rekey <tl_id> --code <code>] [--no-open] [--tenant <id>]",
    run: link,
};

const STATUS: Action = Action {
    name: "status",
    about: "Show the tenant's Mattrax Services link and any warnings",
    usage: "mttx services status [--tenant <id>]",
    run: status,
};

const RETRY: Action = Action {
    name: "retry",
    about: "Retry queued Services requests and refresh the link state now",
    usage: "mttx services retry [--tenant <id>]",
    run: retry,
};

const UNLINK: Action = Action {
    name: "unlink",
    about: "Unlink the tenant from Mattrax Services",
    usage: "mttx services unlink [--tenant <id>]",
    run: unlink,
};

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}

fn parse_tenant(
    parser: &mut lexopt::Parser,
    action: &'static Action,
) -> Result<Option<TenantId>, Error> {
    let mut tenant_arg: Option<TenantId> = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(None);
            }
            Long("tenant") => {
                let value = parser.value()?.string()?;
                tenant_arg = Some(TenantId::parse(&value).map_err(|error| error.to_string())?);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    match tenant_arg {
        Some(tenant) => Ok(Some(tenant)),
        None => Ok(Some(metadata.tenant_id()?)),
    }
}

fn link(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut tenant_arg: Option<TenantId> = None;
    let mut rekey_of: Option<String> = None;
    let mut code: Option<String> = None;
    let mut no_open = false;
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
            Long("rekey") => rekey_of = Some(parser.value()?.string()?),
            Long("code") => code = Some(parser.value()?.string()?),
            Long("no-open") => no_open = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    if rekey_of.is_some() != code.is_some() {
        return Err(Usage::new("--rekey and --code must be given together").into());
    }
    let metadata = config_file::load_metadata()?;
    let tenant = match tenant_arg {
        Some(tenant) => tenant,
        None => metadata.tenant_id()?,
    };
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        link_tenant(&mut client, &tenant, rekey_of, code, !no_open).await
    })
}

/// Run the linking (or re-keying) flow and wait for the link to become active.
pub(crate) async fn link_tenant(
    client: &mut Client,
    tenant: &TenantId,
    rekey_of: Option<String>,
    code: Option<String>,
    open_browser_on_code: bool,
) -> Result<(), Error> {
    let is_rekey = rekey_of.is_some();
    let created = client
        .start_tenant_services_link(tenant, &StartTenantLinkRequest { rekey_of, code })
        .await?;
    println!("Link: {}", created.link_id);
    println!("Fingerprint: {}", created.fingerprint);
    match created.status {
        TenantLinkStatus::Active => {
            if is_rekey {
                println!("Re-keyed the Mattrax Services link.");
            } else {
                println!("Tenant is linked to Mattrax Services.");
            }
            return Ok(());
        }
        TenantLinkStatus::Revoked => return Err("the link is revoked".into()),
        TenantLinkStatus::Replaced => return Err("another server holds this link".into()),
        TenantLinkStatus::Pending => {}
    }
    if let Some(user_code) = &created.user_code {
        println!("User code: {user_code}");
    }
    if let Some(url) = &created.authorize_url {
        println!("Open this URL to approve the tenant and add billing:");
        println!("  {url}");
        if open_browser_on_code {
            let _ = open_browser(url);
        }
    }
    println!("Waiting for approval...");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60 * 60);
    loop {
        if tokio::time::Instant::now() > deadline {
            return Err("timed out waiting for the link to be approved".into());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let services = client.get_tenant_services(tenant).await?;
        let Some(link) = services.link else {
            return Err("the link was denied or expired; run `mttx services link` again".into());
        };
        match link.status {
            TenantLinkStatus::Active => {
                println!("Linked tenant to Mattrax Services (link {}).", link.id);
                return Ok(());
            }
            TenantLinkStatus::Pending => {}
            TenantLinkStatus::Revoked => {
                return Err("Mattrax Services revoked the link".into());
            }
            TenantLinkStatus::Replaced => {
                return Err("another server re-keyed the link".into());
            }
        }
    }
}

fn open_browser(url: &str) -> Result<(), std::io::Error> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
}

fn status(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(tenant) = parse_tenant(parser, action)? else {
        return Ok(());
    };
    let metadata = config_file::load_metadata()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let services = client.get_tenant_services(&tenant).await?;
        print_status(&services);
        Ok::<(), Error>(())
    })
}

fn retry(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(tenant) = parse_tenant(parser, action)? else {
        return Ok(());
    };
    let metadata = config_file::load_metadata()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let services = client.retry_tenant_services(&tenant).await?;
        print_status(&services);
        Ok::<(), Error>(())
    })
}

fn unlink(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(tenant) = parse_tenant(parser, action)? else {
        return Ok(());
    };
    let metadata = config_file::load_metadata()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let services = client.unlink_tenant_services(&tenant).await?;
        println!("Unlinked the tenant from Mattrax Services.");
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
            if let Some(billing) = &link.billing_status {
                println!("Billing: {billing}");
            }
            if let Some(success) = link.last_success_at {
                println!("Last success: {success}");
            }
            if let Some(error) = &link.last_error {
                println!(
                    "Last error: {} at {}: {}",
                    error.code, error.at, error.message
                );
            }
            if link.outbox_pending > 0 {
                println!("Outbox: {} pending", link.outbox_pending);
            }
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
