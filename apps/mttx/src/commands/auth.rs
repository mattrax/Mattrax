//! `mttx auth ...`: the Mattrax account and the sessions held on each server.
//!
//! `mttx auth login` signs in to a Mattrax account on Cloud Services, which
//! stands in for a session on any tenant that offers `mattrax`. With
//! `--server` (and `--tenant`), it signs in to that server through one of
//! the tenant's providers instead, and keeps the session under that provider.

use lexopt::prelude::*;
use mttx_client::{Credentials, StoredCredential, auth, normalise_server};
use mttx_domain::TenantId;

use super::{
    Action, Command, block_on, print_action_help, selected_config, target_server, tenant_client,
};
use crate::error::{Error, Usage};
use crate::signin;

pub const COMMAND: Command = Command {
    name: "auth",
    about: "Sign in to your Mattrax account or a server, sign out, and show sign-ins",
    actions: &[LOGIN, LOGOUT, STATUS],
    run: None,
};

const LOGIN: Action = Action {
    name: "login",
    about: "Sign in to your Mattrax account, or with --server to a server through a tenant's sign-in",
    usage: "mttx auth login [--server <url>] [--tenant <id>]",
    run: login,
};

const LOGOUT: Action = Action {
    name: "logout",
    about: "Sign out of your Mattrax account, or with --server out of that server's sessions",
    usage: "mttx auth logout [--server <url> [--provider <identity>]]",
    run: logout,
};

const STATUS: Action = Action {
    name: "status",
    about: "Show your Mattrax account, every server session, and your permissions in the configuration's tenant",
    usage: "mttx auth status [--server <url>] [--config <path>]",
    run: status,
};

#[derive(Default)]
struct Options {
    server: Option<String>,
    tenant: Option<TenantId>,
    provider: Option<String>,
}

/// Parses the options `action` accepts. `None` after `--help`.
fn parse(
    parser: &mut lexopt::Parser,
    action: &'static Action,
    accepts: &[&str],
) -> Result<Option<Options>, Error> {
    let mut options = Options::default();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(None);
            }
            Long(name) if accepts.contains(&name) => {
                let name = name.to_owned();
                let value = parser.value()?.string()?;
                match name.as_str() {
                    "server" => options.server = Some(normalise_server(&value)),
                    "tenant" => {
                        options.tenant =
                            Some(TenantId::parse(&value).map_err(|_| {
                                Usage::new(format!("'{value}' is not a tenant ID"))
                            })?);
                    }
                    _ => options.provider = Some(value),
                }
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    Ok(Some(options))
}

fn login(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(options) = parse(parser, action, &["server", "tenant"])? else {
        return Ok(());
    };
    if options.server.is_none() && options.tenant.is_none() {
        return block_on(async { signin::sign_in_account().await.map(drop) });
    }
    let server = target_server(options.server)?;
    block_on(signin::sign_in_and_store(&server, options.tenant.as_ref()))
}

fn logout(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(options) = parse(parser, action, &["server", "provider"])? else {
        return Ok(());
    };
    let context = crate::host::context()?;
    let Some(server) = options.server else {
        if options.provider.is_some() {
            return Err(Usage::new("--provider needs --server").into());
        }
        return block_on(async {
            let outcome = auth::sign_out_account(&context)
                .await
                .map_err(crate::error::client)?;
            let Some(account) = outcome.account else {
                println!("Not signed in to a Mattrax account");
                return Ok(());
            };
            if let Some(error) = outcome.logout_error {
                eprintln!("warning: could not end the session on Cloud Services: {error}");
            }
            println!(
                "Signed out of your Mattrax account{}",
                account
                    .email
                    .map(|email| format!(" ({email})"))
                    .unwrap_or_default()
            );
            Ok(())
        });
    };
    block_on(async {
        let outcome = auth::sign_out(&context, &server, options.provider.as_deref())
            .await
            .map_err(crate::error::client)?;
        if outcome.sessions.is_empty() {
            println!("Not signed in to {}", outcome.server);
            return Ok(());
        }
        for session in outcome.sessions {
            if let Some(error) = session.logout_error {
                eprintln!("warning: could not end the session on the server: {error}");
            }
            println!(
                "Signed out of {} ({} through {})",
                outcome.server,
                session.credential.display_name(),
                session.credential.provider
            );
        }
        Ok(())
    })
}

fn status(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(options) = parse(parser, action, &["server"])? else {
        return Ok(());
    };
    let context = crate::host::context()?;
    let credentials = Credentials::load(&context).map_err(crate::error::msg)?;
    match &credentials.account {
        Some(account) => println!(
            "Mattrax account: {} ({})",
            account.email.as_deref().unwrap_or("signed in"),
            account.services_url
        ),
        None => println!("Mattrax account: not signed in"),
    }
    let servers: Vec<(&String, Vec<&StoredCredential>)> = credentials
        .servers
        .iter()
        .filter(|(server, _)| {
            options
                .server
                .as_ref()
                .is_none_or(|wanted| wanted == *server)
        })
        .map(|(server, sessions)| (server, sessions.values().collect()))
        .collect();
    if servers.is_empty() {
        println!("Server sessions: none");
    }
    for (server, sessions) in servers {
        println!();
        println!("{server}");
        for session in sessions {
            let protection = session.key.protection();
            println!(
                "  {} through {} (key: {}{})",
                session.display_name(),
                session.provider,
                protection.name(),
                if protection.hardware_backed() {
                    ", hardware-backed"
                } else {
                    ""
                }
            );
        }
    }
    if options.server.is_some() || crate::host::config_path()?.is_none() {
        return Ok(());
    }
    let (_, resolved) = selected_config()?;
    let Some(tenant) = resolved.config.tenant.id.clone() else {
        return Ok(());
    };
    let server = super::server_url(&resolved);
    block_on(async {
        println!();
        let client = match tenant_client(&server, &tenant).await {
            Ok(client) => client,
            Err(error) => {
                println!("Tenant {tenant}: {error}");
                return Ok(());
            }
        };
        let view = client
            .get_tenant(&tenant)
            .await
            .map_err(crate::error::client)?;
        let via = client
            .stored()
            .map(|session| {
                format!(
                    " as {} through {}",
                    session.display_name(),
                    session.provider
                )
            })
            .unwrap_or_default();
        if view.permissions.is_empty() {
            println!("Tenant {tenant}{via}: no permissions");
        } else {
            println!("Tenant {tenant}{via}: {}", view.permissions.join(", "));
        }
        Ok(())
    })
}
