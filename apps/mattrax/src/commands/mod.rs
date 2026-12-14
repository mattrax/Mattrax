//! The command tree.
//!
//! Each top-level command lives in its own module and exports a [`Command`]
//! describing its name, summary, usage and the function that runs it. Dispatch
//! and help output are generated from those descriptions, so adding a command is
//! a new file plus one entry in `COMMANDS`.
//!
//! Commands take the parser plus their own [`Command`] (for `--help`), which
//! keeps every command's arguments local to its file. There is no derive macro
//! or builder to learn: handling an option is just a `match` arm.

use crate::error::Error;

mod doctor;
mod serve;

/// A top-level command, e.g. `mattrax serve`.
pub struct Command {
    pub name: &'static str,
    pub about: &'static str,
    /// Full invocation including flags, shown by `--help`.
    pub usage: &'static str,
    pub run: RunFn,
}

pub type RunFn = fn(&mut lexopt::Parser) -> Result<(), Error>;

/// Every top-level command, in help order.
const COMMANDS: &[Command] = &[serve::COMMAND, doctor::COMMAND];

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.name == name)
}

pub fn command_names() -> String {
    COMMANDS
        .iter()
        .map(|command| command.name)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn run(command: &'static Command, parser: &mut lexopt::Parser) -> Result<(), Error> {
    (command.run)(parser)
}

pub fn print_root_help() {
    println!("Usage: mattrax <command> [options]");
    println!();
    println!("{}", env!("CARGO_PKG_DESCRIPTION"));
    println!();
    println!("Commands:");
    print_rows(COMMANDS.iter().map(|command| (command.name, command.about)));
    println!();
    println!("Options:");
    print_rows([
        ("-h, --help", "Print help"),
        ("-V, --version", "Print the server version"),
    ]);
    println!();
    println!("Run 'mattrax <command> --help' for more information on a command.");
}

pub fn print_command_help(command: &'static Command) {
    println!("Usage: {}", command.usage);
    println!();
    println!("{}", command.about);
}

pub fn print_version() {
    println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
}

fn print_rows<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>) {
    let rows = rows.into_iter().collect::<Vec<_>>();
    let width = rows
        .iter()
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or_default();

    for (name, about) in rows {
        println!("  {name:width$}  {about}");
    }
}
