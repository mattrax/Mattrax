//! `mttx auth ...`: the Mattrax account and the sessions held on each server.
//! `mttx setup-secret` sits here too: it makes the secret that lets an operator
//! create tenants on a self-hosted server, which the server keeps only the hash of.
//!
//! `mttx auth login` signs in to a Mattrax account on Cloud Services, which
//! stands in for a session on any tenant that offers `mattrax`. With
//! `--server` (and `--tenant`), it signs in to that server through one of
//! the tenant's providers instead, and keeps the session under that provider.

use lexopt::prelude::*;
use mttx_api::TenantPath;
use mttx_client::setup_secret::{SETUP_SECRET_ENV, SetupSecret};
use mttx_client::{Credentials, ProviderIdentity, StoredCredential, auth, normalise_server};
use mttx_domain::TenantId;

use super::{
    Configured, Kind, Node, block_on, no_args, print_help, selected_config, target_server,
    tenant_client,
};
use crate::error::{Error, Usage};
use crate::signin;

pub const COMMAND: Node = Node {
    name: "auth",
    about: "Sign in to your Mattrax account or a server, sign out, and show sign-ins",
    usage: "mttx auth <action>",
    kind: Kind::Group {
        children: &[LOGIN, LOGOUT, STATUS],
        default: None,
    },
};

pub const SETUP_SECRET: Node = Node {
    name: "setup-secret",
    about: "Make a setup secret that lets you create tenants on a self-hosted server",
    usage: "mttx setup-secret",
    kind: Kind::Leaf(setup_secret),
};

const LOGIN: Node = Node {
    name: "login",
    about: "Sign in to your Mattrax account, or with --server to a server through a tenant's sign-in",
    usage: "mttx auth login [--server <url>] [--tenant <id>]",
    kind: Kind::Leaf(login),
};

const LOGOUT: Node = Node {
    name: "logout",
    about: "Sign out of your Mattrax account, or with --server out of that server's sessions",
    usage: "mttx auth logout [--server <url> [--provider <identity>]]",
    kind: Kind::Leaf(logout),
};

const STATUS: Node = Node {
    name: "status",
    about: "Show your Mattrax account, every server session, and your permissions in the configuration's tenant",
    usage: "mttx auth status [--server <url>] [--config <path>]",
    kind: Kind::Leaf(status),
};

#[derive(Default)]
struct Options {
    server: Option<String>,
    tenant: Option<TenantId>,
    provider: Option<ProviderIdentity>,
}

/// Parses the options `action` accepts. `None` after `--help`.
fn parse(
    parser: &mut lexopt::Parser,
    action: &'static Node,
    accepts: &[&str],
) -> Result<Option<Options>, Error> {
    let mut options = Options::default();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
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
                    _ => {
                        options.provider =
                            Some(value.parse::<ProviderIdentity>().map_err(Usage::new)?);
                    }
                }
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    Ok(Some(options))
}

fn login(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some(options) = parse(parser, action, &["server", "tenant"])? else {
        return Ok(());
    };
    if options.server.is_none() && options.tenant.is_none() {
        return block_on(async { signin::sign_in_account().await.map(drop) });
    }
    let server = target_server(options.server)?;
    block_on(signin::sign_in_and_store(&server, options.tenant.as_ref()))
}

fn logout(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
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
        let outcome = auth::sign_out(&context, &server, options.provider.as_ref())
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
                session.identity
            );
        }
        Ok(())
    })
}

fn status(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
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
    let servers: Vec<(&String, Vec<(&ProviderIdentity, &StoredCredential)>)> = credentials
        .servers
        .iter()
        .filter(|(server, _)| {
            options
                .server
                .as_ref()
                .is_none_or(|wanted| wanted == *server)
        })
        .map(|(server, sessions)| (server, sessions.iter().collect()))
        .collect();
    if servers.is_empty() {
        println!("Server sessions: none");
    }
    for (server, sessions) in servers {
        println!();
        println!("{server}");
        for (identity, session) in sessions {
            println!(
                "  {} through {identity} (key: {})",
                session.display_name(),
                signin::key_label(session.key.protection())
            );
        }
    }
    if options.server.is_some() || crate::host::config_path()?.is_none() {
        return Ok(());
    }
    let (path, resolved) = selected_config()?;
    if resolved.config.tenant.id.is_none() {
        return Ok(());
    }
    let Configured { tenant, server } = Configured::new(&path, &resolved)?;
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
            .get_tenant(TenantPath {
                tenant: tenant.clone(),
            })
            .await
            .map_err(crate::error::client)?;
        let via = client
            .stored()
            .map(|(identity, session)| format!(" as {} through {identity}", session.display_name()))
            .unwrap_or_default();
        if view.permissions.is_empty() {
            println!("Tenant {tenant}{via}: no permissions");
        } else {
            println!("Tenant {tenant}{via}: {}", view.permissions.join(", "));
        }
        Ok(())
    })
}

fn setup_secret(parser: &mut lexopt::Parser, node: &'static Node) -> Result<(), Error> {
    if !no_args(parser, node)? {
        return Ok(());
    }
    let context = crate::host::context()?;
    let secret = SetupSecret::generate(&*context.entropy);
    println!("Setup secret (shown once, keep it safe):");
    println!("  {}", secret.expose());
    println!();
    println!("Add this to the server's environment to let the secret create tenants:");
    println!("  MATTRAX_TENANT_CREATORS={}", secret.creators_entry());
    println!("Separate several entries with commas. Then run:");
    println!("  {SETUP_SECRET_ENV}=<secret> mttx init --server <url>");
    Ok(())
}
