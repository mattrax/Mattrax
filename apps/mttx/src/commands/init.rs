//! `mttx init`: create a tenant and write its configuration.
//!
//! The tenant ID is chosen and recorded in `<config>.pending` before the server
//! is asked to create the tenant. An interrupted run resumes from that file, and
//! a retry can't create a second tenant. The configuration and `AGENTS.md` are
//! written before the pending file is removed, so a finished init always leaves
//! a configuration behind.

use std::path::Path;
use std::time::Duration;

use lexopt::prelude::*;
use mttx_api::{CreateTenantResponse, SessionInfo};
use mttx_client::init::{self, PendingInit};
use mttx_client::{CLOUD_URL, Client, Context, Polled, normalise_server, wait};
use mttx_domain::{DeploymentVersion, Identifier, TenantId};
use std::str::FromStr as _;
use mttx_machine::Answer;

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};
use crate::prompt;
use crate::signin;

/// Guidance for coding agents working in a tenant's configuration repository.
const AGENTS_MD: &str = include_str!("../../templates/AGENTS.md");

pub const COMMAND: Command = Command {
    name: "init",
    about: "Create a tenant and write its configuration",
    actions: &[],
    run: Some(run),
};

pub const ACTION: Action = Action {
    name: "init",
    about: "Create a tenant and write its configuration at --config (default ./mattrax.yaml)",
    usage: "mttx init [--config <path>] [--server <url>] [--name <name>] [--abandon]",
    run: run_action,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    run_action(parser, &ACTION)
}

fn run_action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut server = None;
    let mut name = None;
    let mut abandon = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("server") => server = Some(parser.value()?.string()?),
            Long("name") => name = Some(parser.value()?.string()?),
            Long("abandon") => abandon = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let config_path = crate::host::init_config_path()?;
    let pending_path = init::pending_path(&config_path);
    let context = crate::host::context()?;

    if abandon {
        let pending = init::read_pending(&context, &pending_path).map_err(crate::error::client)?;
        init::remove_pending(&context, &pending_path).map_err(crate::error::client)?;
        match pending {
            Some(pending) => println!(
                "Abandoned the tenant {} that was being created. It stays on the server; delete it there if you don't need it.",
                pending.tenant_id
            ),
            None => println!("Nothing to abandon."),
        }
        return Ok(());
    }

    if crate::host::is_file(&config_path)? {
        let pending = init::read_pending(&context, &pending_path).map_err(crate::error::client)?;
        if let Some(pending) = pending {
            let existing = super::resolve_config(&config_path)?;
            if existing.config.tenant.id.as_ref() == Some(&pending.tenant_id) {
                init::remove_pending(&context, &pending_path).map_err(crate::error::client)?;
                println!("{} already has tenant {}; nothing to do.", config_path.display(), pending.tenant_id);
                return Ok(());
            }
        }
        return Err(crate::error::msg(format!(
            "a configuration already exists at '{}'; run `mttx validate` to check it",
            config_path.display()
        )));
    }

    super::block_on(init(server, name, &config_path, &pending_path))
}

async fn init(
    server: Option<String>,
    name_flag: Option<String>,
    config_path: &Path,
    pending_path: &Path,
) -> Result<(), Error> {
    let context = crate::host::context()?;
    let mut pending = match init::read_pending(&context, pending_path).map_err(crate::error::client)? {
        Some(pending) => {
            println!("Resuming the tenant {} from {}.", pending.tenant_id, pending_path.display());
            pending
        }
        None => start(&context, server, name_flag, pending_path).await?,
    };
    let server = pending.server.clone();

    let session = ensure_requester(&server, &pending).await?;
    if !session.can_create_tenants {
        return Err(crate::error::msg(format!(
            "this sign-in can't create tenants on {server}; the server's `MATTRAX_LOGIN_CLAIM` doesn't match it"
        )));
    }

    let tenant = create_tenant(&context, &server, &mut pending, pending_path).await?;
    let is_cloud = server == CLOUD_URL;
    let client = Client::new(&server, context.clone()).map_err(crate::error::client)?;
    let exported = client
        .get_deployment_config_yaml(&tenant.id, first_version()?)
        .await
        .map_err(crate::error::client)?;
    let text = init::render_config(&exported, &tenant.id, (!is_cloud).then_some(server.as_str()))
        .map_err(crate::error::client)?;
    crate::host::write_file(config_path, text.as_bytes())?;
    if let Err(error) = super::resolve_config(config_path) {
        // The pending file stays, so a retry exports again. A configuration
        // that doesn't resolve must not be left where a retry would accept it.
        context.files.remove(config_path).map_err(|removal| {
            crate::error::msg(format!(
                "could not remove the invalid configuration '{}': {removal}",
                config_path.display()
            ))
        })?;
        return Err(error);
    }

    let directory = config_path.parent().unwrap_or_else(|| Path::new("."));
    let agents_path = directory.join("AGENTS.md");
    if crate::host::is_file(&agents_path)? {
        println!("Skipped {} because it already exists", agents_path.display());
    } else {
        crate::host::write_file(&agents_path, AGENTS_MD.as_bytes())?;
        println!("Wrote {}", agents_path.display());
    }
    init::remove_pending(&context, pending_path).map_err(crate::error::client)?;

    println!("Created tenant {} ({})", tenant.id, tenant.name);
    println!("Wrote {}", config_path.display());
    println!();
    println!("Next steps:");
    println!("  1. Run `mttx validate` to check the configuration");
    println!("  2. Run `mttx deployment create -m 'Initial deployment'`");
    Ok(())
}

/// Chooses the tenant's ID and name, and records them before anything is sent.
async fn start(
    context: &Context,
    server: Option<String>,
    name_flag: Option<String>,
    pending_path: &Path,
) -> Result<PendingInit, Error> {
    let server = server
        .map(|server| normalise_server(&server))
        .unwrap_or_else(|| CLOUD_URL.to_owned());
    let probe = Client::new(&server, context.clone()).map_err(crate::error::client)?;
    let health = probe
        .health()
        .await
        .map_err(|error| crate::error::msg(format!("server '{server}' is not usable: {error}")))?;
    if health.storage != mttx_api::HealthStatus::Ok || health.depot != mttx_api::HealthStatus::Ok {
        return Err(crate::error::msg(format!(
            "server '{server}' is not healthy (storage: {:?}, database: {:?})",
            health.storage, health.depot
        )));
    }

    let session = ensure_session(&server, None).await?;
    println!(
        "Signed in as {}",
        session.email.as_ref().map_or_else(|| session.subject.clone(), ToString::to_string)
    );

    let name = match name_flag {
        Some(name) if !name.trim().is_empty() => name.trim().to_owned(),
        _ => ask_tenant_name()?,
    };
    let tenant_id = TenantId::generate(context.clock.as_ref(), context.entropy.as_ref());
    let pending = PendingInit {
        server,
        name,
        tenant_id,
        requester_provider: session.provider.clone(),
        requester_subject: session.subject.clone(),
        approve_url: None,
        expires_at: None,
    };
    init::write_pending(context, pending_path, &pending).map_err(crate::error::client)?;
    Ok(pending)
}

/// The session that will own the tenant. If the stored one belongs to someone
/// else, signs in again as the requester.
async fn ensure_requester(server: &str, pending: &PendingInit) -> Result<SessionInfo, Error> {
    let session = ensure_session(server, None).await?;
    if session.provider == pending.requester_provider && session.subject == pending.requester_subject {
        return Ok(session);
    }
    println!("This tenant was started by another account. Sign in as that account to continue.");
    signin::sign_in_and_store(server, None).await?;
    let session = ensure_session(server, None).await?;
    if session.provider != pending.requester_provider || session.subject != pending.requester_subject {
        return Err(crate::error::msg(
            "signed in as a different account than the one that started this tenant; sign in as that account, or run `mttx init --abandon`".to_owned(),
        ));
    }
    Ok(session)
}

/// The stored session for `server` if it still works, else a fresh sign-in.
async fn ensure_session(server: &str, tenant: Option<&TenantId>) -> Result<SessionInfo, Error> {
    let context = crate::host::context()?;
    let client = Client::new(server, context.clone()).map_err(crate::error::client)?;
    if client.stored().is_some() {
        match client.session().await {
            Ok(session) => return Ok(session),
            Err(error) if error.is_session_expired() => {}
            Err(error) => return Err(crate::error::client(error)),
        }
    }
    signin::sign_in_and_store(server, tenant).await?;
    let client = Client::new(server, context).map_err(crate::error::client)?;
    client.session().await.map_err(crate::error::client)
}

/// Creates the tenant, waiting for its approval when Cloud Services is on.
/// Retries with the same ID once an approval has expired, so nothing is orphaned.
async fn create_tenant(
    context: &Context,
    server: &str,
    pending: &mut PendingInit,
    pending_path: &Path,
) -> Result<mttx_domain::Tenant, Error> {
    let client = Client::new(server, context.clone()).map_err(crate::error::client)?;
    loop {
        match client
            .create_tenant(&pending.tenant_id, &pending.name)
            .await
            .map_err(crate::error::client)?
        {
            CreateTenantResponse::Created { tenant } => return Ok(tenant),
            CreateTenantResponse::AwaitingApproval {
                approve_url,
                expires_at,
                ..
            } => {
                pending.approve_url = Some(approve_url.clone());
                pending.expires_at = Some(expires_at);
                init::write_pending(context, pending_path, pending).map_err(crate::error::client)?;
                println!("Open this URL to approve the tenant:");
                println!("  {approve_url}");
                signin::open_browser(&approve_url);
                println!("Waiting for approval...");
                let outcome = wait::until(context, Duration::from_secs(2), expires_at, async || {
                    match client.get_tenant(&pending.tenant_id).await {
                        Ok(view) => Ok(Answer::Ready(view.tenant)),
                        Err(error) if is_not_found(&error) => Ok(Answer::Pending),
                        Err(error) => Err(error),
                    }
                })
                .await
                .map_err(crate::error::client)?;
                match outcome {
                    Polled::Ready(tenant) => return Ok(tenant),
                    Polled::Refused => {
                        return Err(crate::error::msg("the approval was refused".to_owned()));
                    }
                    Polled::TimedOut => {
                        eprintln!("The approval expired. Requesting a new one.");
                    }
                }
            }
        }
    }
}

/// Whether the server says the tenant doesn't exist yet.
fn is_not_found(error: &mttx_client::Error) -> bool {
    matches!(error, mttx_client::Error::Api(api) if api.status.as_u16() == 404 || api.status.as_u16() == 403)
}

fn ask_tenant_name() -> Result<String, Error> {
    loop {
        let name = prompt::ask("Tenant name: ")?;
        if !name.trim().is_empty() {
            return Ok(name.trim().to_owned());
        }
        eprintln!("Tenant name cannot be empty.");
    }
}


/// The first deployment: the one `init` exports.
fn first_version() -> Result<DeploymentVersion, Error> {
    DeploymentVersion::from_str("1").map_err(|error| crate::error::msg(error.to_string()))
}
