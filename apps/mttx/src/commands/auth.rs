//! `mttx auth ...`: store, remove or inspect credentials.

use lexopt::prelude::*;

use super::{Action, Command, print_action_help};
use crate::client::Client;
use crate::config_file;
use crate::credentials::{Credentials, StoredCredential};
use crate::error::{Error, Usage};
use crate::prompt;
use crate::signin;

pub const COMMAND: Command = Command {
    name: "auth",
    about: "Store, remove or inspect the token and server",
    actions: &[LOGIN, LOGOUT, STATUS],
    run: None,
};

const LOGIN: Action = Action {
    name: "login",
    about: "Sign in to a Mattrax server",
    usage: "mttx auth login [--server <url>] [--email <email>] [--token <token>]",
    run: login,
};

const LOGOUT: Action = Action {
    name: "logout",
    about: "Remove stored credentials for a server",
    usage: "mttx auth logout [--server <url>]",
    run: logout,
};

const STATUS: Action = Action {
    name: "status",
    about: "Show the signed-in account and accessible tenants",
    usage: "mttx auth status [--server <url>]",
    run: status,
};

fn server_from(args: Option<String>) -> Result<String, Error> {
    if let Some(server) = args {
        return Ok(server);
    }
    let metadata = config_file::load_metadata()?;
    Ok(metadata.server_url())
}

fn login(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut server = None;
    let mut email = None;
    let mut token = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("server") | Long("url") => server = Some(parser.value()?.string()?),
            Long("email") => email = Some(parser.value()?.string()?),
            Long("token") => token = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    if token.is_none() && !prompt::stdin_is_terminal() {
        let piped = prompt::read_stdin()?.trim().to_owned();
        if !piped.is_empty() && !piped.chars().any(char::is_whitespace) {
            token = Some(piped);
        } else if !piped.is_empty() {
            return Err("stdin did not contain a single token; pass --token <token> or set MTTX_TOKEN"
                .to_owned()
                .into());
        } else {
            return Err("no token was provided on stdin; pass --token <token> or set MTTX_TOKEN"
                .to_owned()
                .into());
        }
    }

    let server = server_from(server)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}"))?
        .block_on(async {
            let credential = if let Some(token) = token {
                signin::sign_in_token(&server, &token).await?
            } else {
                signin::sign_in_email(&server, email).await?
            };
            let email = credential.email().clone();
            let key = signin::save_credential(&server, credential)?;
            println!("Signed in to {key} as {email}");

            if let Ok(metadata) = config_file::load_metadata()
                && let Some(tenant_id) = metadata.tenant_id
            {
                let mut client = Client::new(&key)?;
                match client.list_tenants(false).await {
                    Ok(list) => {
                        if !list.items.iter().any(|tenant| tenant.id == tenant_id) {
                            eprintln!(
                                "warning: tenant {tenant_id} from the configuration is not accessible with this account"
                            );
                        }
                    }
                    Err(error) => {
                        eprintln!("warning: could not check accessible tenants: {error}");
                    }
                }
            }
            Ok::<(), Error>(())
        })
}

fn logout(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut server_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("server") | Long("url") => server_arg = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let server = server_from(server_arg)?;
    let key = crate::client::normalise_server(&server);
    let mut credentials = Credentials::load().map_err(|error| crate::error::msg(error))?;
    let Some(credential) = credentials.remove(&key) else {
        println!("Not signed in to {key}");
        return Ok(());
    };

    if let StoredCredential::Session { refresh_token, .. } = &credential {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("could not start async runtime: {error}"))?
            .block_on(async {
                let mut client = Client::new(&key)?;
                if let Err(error) = client.logout(refresh_token).await {
                    eprintln!("warning: server logout failed: {error}");
                }
                Ok::<(), Error>(())
            })?;
    }
    credentials.save().map_err(|error| crate::error::msg(error))?;
    println!("Signed out of {key}");
    Ok(())
}

fn status(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut server_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("server") | Long("url") => server_arg = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let server = server_from(server_arg)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}"))?
        .block_on(async {
            let mut client = Client::new(&server)?;
            let session = client.get_session().await?;
            let tenants = client.list_tenants(false).await?;
            println!("Server: {}", client.server());
            println!("Account: {}", session.account.email);
            println!(
                "Token: {} ({})",
                session.token.kind_name(),
                session.token.expires_at
            );
            println!("Tenants ({}):", tenants.items.len());
            for tenant in tenants.items {
                let active = tenant
                    .active_deployment
                    .map(|version| format!("active v{version}"))
                    .unwrap_or_else(|| "no active deployment".to_owned());
                println!("  {}  {}  ({active})", tenant.id, tenant.name);
            }
            Ok::<(), Error>(())
        })
}

trait TokenKindName {
    fn kind_name(&self) -> &'static str;
}
impl TokenKindName for mttx_domain::TokenInfo {
    fn kind_name(&self) -> &'static str {
        match self.kind {
            mttx_domain::TokenKind::Access => "session",
            mttx_domain::TokenKind::Personal => "personal",
        }
    }
}
