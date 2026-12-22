//! `mttx auth ...`: sign in, sign out and inspect the session for a server.

use lexopt::prelude::*;

use super::{Action, Command, block_on, print_action_help, target_server};
use crate::error::{Error, Usage};
use crate::signin;
use mttx_client::{Client, auth};

pub const COMMAND: Command = Command {
    name: "auth",
    about: "Sign in, sign out and inspect the session for a server",
    actions: &[LOGIN, LOGOUT, STATUS],
    run: None,
};

const LOGIN: Action = Action {
    name: "login",
    about: "Sign in to a Mattrax server",
    usage: "mttx auth login [--server <url>]",
    run: login,
};

const LOGOUT: Action = Action {
    name: "logout",
    about: "End the session and remove its credentials for a server",
    usage: "mttx auth logout [--server <url>]",
    run: logout,
};

const STATUS: Action = Action {
    name: "status",
    about: "Show the signed-in account for a server",
    usage: "mttx auth status [--server <url>]",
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

fn login(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(server) = parse_server(parser, action)? else {
        return Ok(());
    };
    let server = target_server(server)?;
    block_on(async {
        let context = crate::host::context()?;
        let credential = signin::sign_in(&server).await?;
        let account = credential.account().to_owned();
        let key = auth::save_credential(&context, &server, credential)?;
        println!("Signed in to {key} as {account}");
        Ok::<(), Error>(())
    })
}

fn logout(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(server) = parse_server(parser, action)? else {
        return Ok(());
    };
    let server = target_server(server)?;
    block_on(async {
        let outcome = auth::sign_out(&crate::host::context()?, &server).await?;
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
    let server = target_server(server)?;
    block_on(async {
        let mut client = Client::new(&server, crate::host::context()?)?;
        let session = client.session().await?;
        println!("Server: {}", client.server());
        match &session.email {
            Some(email) => println!("Account: {email}"),
            None => println!("Account: {}", session.subject),
        }
        if let Some(provider) = &session.provider_name {
            println!("Provider: {provider}");
        }
        Ok::<(), Error>(())
    })
}
