//! `mttx setup-secret`: makes the secret that lets an operator create tenants
//! on a self-hosted server. The server keeps only its hash.

use mttx_client::setup_secret::{SETUP_SECRET_ENV, SetupSecret};

use super::{Action, Command, no_args};
use crate::error::Error;

pub const COMMAND: Command = Command {
    name: "setup-secret",
    about: "Make a setup secret that lets you create tenants on a self-hosted server",
    actions: &[],
    run: Some(run),
};

const ACTION: Action = Action {
    name: "setup-secret",
    about: "Make a setup secret and print the MATTRAX_TENANT_CREATORS entry for it. Nothing is stored on this machine",
    usage: "mttx setup-secret",
    run: |parser, _| run(parser),
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    if !no_args(parser, &ACTION)? {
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
