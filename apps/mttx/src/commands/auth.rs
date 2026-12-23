//! `mttx auth ...`: sign in, sign out and inspect the session for a server.
//!
//! With a configuration, the server and tenant come from it, and sign-in is
//! approved for that tenant. Without one, Mattrax Cloud is used, or `--server`.

use lexopt::prelude::*;
use mttx_client::{Client, auth, normalise_server};
use mttx_domain::TenantId;

use super::{Action, Command, block_on, print_action_help, selected_config, target_server};
use crate::error::{Error, Usage};
use crate::signin;

pub const COMMAND: Command = Command {
    name: "auth",
    about: "Sign in, sign out and inspect the session for a server",
    actions: &[LOGIN, LOGOUT, STATUS],
    run: None,
};

const LOGIN: Action = Action {
    name: "login",
    about: "Sign in to the configuration's server and tenant, or to Mattrax Cloud",
    usage: "mttx auth login [--server <url>] [--config <path>]",
    run: login,
};

const LOGOUT: Action = Action {
    name: "logout",
    about: "End the session and remove its credentials for a server",
    usage: "mttx auth logout [--server <url>] [--config <path>]",
    run: logout,
};

const STATUS: Action = Action {
    name: "status",
    about: "Show the signed-in account, its key and its permissions in the configuration's tenant",
    usage: "mttx auth status [--server <url>] [--config <path>]",
    run: status,
};

/// Parses the `--server` option every `auth` action takes. `None` after `--help`.
fn parse_server(
    parser: &mut lexopt::Parser,
    action: &'static Action,
) -> Result<Option<Option<String>>, Error> {
    let mut server = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(None);
            }
            Long("server") => server = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    Ok(Some(server))
}

/// The server, and the tenant to approve sign-in for, that an `auth` action
/// acts on. `--server` names a server without a tenant.
fn target(server: Option<String>) -> Result<(String, Option<TenantId>), Error> {
    if let Some(server) = server {
        return Ok((normalise_server(&server), None));
    }
    if crate::host::config_path()?.is_none() {
        return Ok((target_server(None)?, None));
    }
    let (_, resolved) = selected_config()?;
    let tenant = resolved.config.tenant.id.clone();
    Ok((super::server_url(&resolved), tenant))
}

fn login(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(server) = parse_server(parser, action)? else {
        return Ok(());
    };
    let (server, tenant) = target(server)?;
    block_on(signin::sign_in_and_store(&server, tenant.as_ref()))
}

fn logout(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(server) = parse_server(parser, action)? else {
        return Ok(());
    };
    let (server, _) = target(server)?;
    block_on(async {
        let outcome = auth::sign_out(&crate::host::context()?, &server)
            .await
            .map_err(crate::error::client)?;
        if !outcome.was_signed_in {
            println!("Not signed in to {}", outcome.server);
            return Ok::<(), Error>(());
        }
        if let Some(error) = outcome.logout_error {
            eprintln!("warning: could not end the session on the server: {error}");
        }
        println!("Signed out of {}", outcome.server);
        Ok::<(), Error>(())
    })
}

fn status(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(server) = parse_server(parser, action)? else {
        return Ok(());
    };
    let (server, tenant) = target(server)?;
    block_on(async {
        let context = crate::host::context()?;
        let client = Client::new(&server, context).map_err(crate::error::client)?;
        let session = client.session().await.map_err(crate::error::client)?;
        println!("Server: {}", client.server());
        println!(
            "Account: {}",
            session
                .email
                .as_ref()
                .map_or_else(|| session.subject.clone(), ToString::to_string)
        );
        println!("Provider: {}", session.provider);
        if let Some(stored) = client.stored() {
            let protection = stored.key.protection();
            if protection.hardware_backed() {
                println!("Key: {} (hardware-backed)", protection.name());
            } else {
                println!(
                    "Key: {} (not hardware-backed; the private key is in the credentials file)",
                    protection.name()
                );
            }
        }
        println!(
            "Server sign-in: {}",
            if session.can_create_tenants {
                "can create tenants"
            } else {
                "no"
            }
        );
        if let Some(tenant) = tenant {
            let view = client
                .get_tenant(&tenant)
                .await
                .map_err(crate::error::client)?;
            if view.permissions.is_empty() {
                println!("Tenant {tenant}: no permissions");
            } else {
                println!("Tenant {tenant}: {}", view.permissions.join(", "));
            }
        }
        Ok::<(), Error>(())
    })
}
