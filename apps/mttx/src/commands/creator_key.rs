//! `mttx creator-key ...`: the keys that let this machine create tenants on a
//! server that lists them in `MATTRAX_TENANT_CREATORS`.

use lexopt::prelude::*;
use mttx_client::KeyStore;
use mttx_client::creator::{self, CreatorKeys};

use super::{Action, Command, no_args, print_action_help};
use crate::error::{Error, Usage};
use crate::signin::warn_software_key;

pub const COMMAND: Command = Command {
    name: "creator-key",
    about: "Make and list the keys that let you create tenants on a self-hosted server",
    actions: &[CREATE, LIST],
    run: None,
};

const CREATE: Action = Action {
    name: "create",
    about: "Make a creator key (hardware-backed when possible) and print the MATTRAX_TENANT_CREATORS entry for it",
    usage: "mttx creator-key create [--name <name>] [--software]",
    run: create,
};

const LIST: Action = Action {
    name: "list",
    about: "List this machine's creator keys",
    usage: "mttx creator-key list",
    run: list,
};

fn create(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut name = None;
    let mut keys = KeyStore::Hardware;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("name") => name = Some(parser.value()?.string()?),
            Long("software") => keys = KeyStore::Software,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let context = crate::host::context()?;
    let name = name.unwrap_or_else(|| "creator key".to_owned());
    let made = creator::create(&context, &name, keys).map_err(crate::error::client)?;
    if let Some(reason) = &made.hardware_unavailable {
        warn_software_key(reason);
    }
    let protection = made.key.key.protection();
    println!("Created creator key {} ({name})", made.key.id);
    println!(
        "Key: {}{}",
        protection.name(),
        if protection.hardware_backed() {
            " (hardware-backed)"
        } else {
            " (not hardware-backed; the private key is in the creator keys file)"
        }
    );
    println!();
    println!("Add this to the server's environment to let this key create tenants:");
    println!("  MATTRAX_TENANT_CREATORS={}", made.key.creators_value());
    println!("Separate several entries with commas. Then run `mttx init --server <url>`.");
    Ok(())
}

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    let context = crate::host::context()?;
    let file = CreatorKeys::load(&context).map_err(crate::error::client)?;
    if file.keys.is_empty() {
        println!("No creator keys. Make one with `mttx creator-key create`.");
        return Ok(());
    }
    for key in file.keys {
        println!("{} {}", key.id, key.name);
        println!("  key: {}", key.key.protection().name());
        println!("  created: {}", key.created_at);
        println!("  MATTRAX_TENANT_CREATORS={}", key.creators_value());
    }
    Ok(())
}
