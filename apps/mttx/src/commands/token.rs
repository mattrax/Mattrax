//! `mttx token ...`: manage personal API tokens.

use lexopt::prelude::*;
use mttx_domain::{Timestamp, TokenId};

use super::{Action, Command, print_action_help};
use crate::error::{Error, Usage};
use crate::prompt;
use mttx_client::config as config_file;
use mttx_client::{Client, auth};

pub const COMMAND: Command = Command {
    name: "token",
    about: "Create, list and delete personal API tokens",
    actions: &[CREATE, LIST, LS, RM, REMOVE, DELETE],
    run: None,
};

const CREATE: Action = Action {
    name: "create",
    about: "Create a personal token",
    usage: "mttx token create [name] [--expires <duration>]",
    run: create,
};
const LIST: Action = Action {
    name: "list",
    about: "List personal tokens",
    usage: "mttx token list",
    run: list,
};
const LS: Action = Action {
    name: "ls",
    about: "List personal tokens",
    usage: "mttx token ls",
    run: list,
};
const RM: Action = Action {
    name: "rm",
    about: "Delete a personal token",
    usage: "mttx token rm <id>",
    run: rm,
};
const REMOVE: Action = Action {
    name: "remove",
    about: "Delete a personal token",
    usage: "mttx token remove <id>",
    run: rm,
};
const DELETE: Action = Action {
    name: "delete",
    about: "Delete a personal token",
    usage: "mttx token delete <id>",
    run: rm,
};

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}

fn server() -> Result<String, Error> {
    Ok(config_file::load_metadata()?.server_url())
}

fn create(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut name = None;
    let mut expires = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("expires") => expires = Some(parser.value()?.string()?),
            Value(value) => name = Some(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let name = match name {
        Some(name) => name,
        None => prompt::ask("Token name: ")?,
    };
    let expires_at = match expires {
        Some(value) => {
            let duration = auth::parse_duration(&value).map_err(Usage::new)?;
            let seconds = i64::try_from(duration.as_secs()).unwrap_or(365 * 24 * 60 * 60);
            Some(Timestamp::now().add_seconds(seconds))
        }
        None => None,
    };
    let server = server()?;
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let token = client.create_token(name, expires_at).await?;
        println!(
            "Created token {} ({})",
            token.info.id,
            token.info.name.unwrap_or_default()
        );
        println!("Token: {}", token.token);
        println!("Store this token now; it will not be shown again.");
        Ok::<(), Error>(())
    })
}

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let server = server()?;
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let list = client.list_tokens().await?;
        if list.items.is_empty() {
            println!("No tokens.");
            return Ok(());
        }
        println!(
            "{:<32} {:<20} {:<20} {}",
            "ID", "NAME", "EXPIRES", "LAST USED"
        );
        for token in list.items {
            println!(
                "{:<32} {:<20} {:<20} {}",
                token.id,
                token.name.unwrap_or_default(),
                token.expires_at,
                token
                    .last_used_at
                    .map(|time| time.to_string())
                    .unwrap_or_else(|| "never".to_owned())
            );
        }
        Ok::<(), Error>(())
    })
}

fn rm(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut id_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => id_arg = Some(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let text = id_arg.ok_or_else(|| Usage::new("a token id is required"))?;
    let id = TokenId::parse(&text).map_err(|error| error.to_string())?;
    let server = server()?;
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        client.delete_token(&id).await?;
        println!("Deleted token {id}");
        Ok::<(), Error>(())
    })
}
