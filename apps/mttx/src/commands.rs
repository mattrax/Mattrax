//! The command tree.
//!
//! Each top-level command lives in its own module and exports a [`Command`]
//! describing its name, summary, nested actions and the function that runs it.
//! Dispatch and help output are generated from those descriptions, so adding a
//! command is a new file plus one entry in `COMMANDS`.
//!
//! Leaf actions take the parser plus their own [`Action`] (for `--help`), which
//! keeps every command's arguments local to its file. There is no derive macro
//! or builder to learn: handling an option is just a `match` arm.

use lexopt::prelude::*;

use crate::error::{Error, Usage, not_implemented};

mod apple;
mod auth;
mod deployment;
mod devices;
mod enrollment;
mod groups;
mod init;
mod policies;
mod secret;
mod services;
mod tenant;
mod validate;
mod version;

pub use version::print_version;

/// A nested action, e.g. `mttx auth login`.
pub struct Action {
    pub name: &'static str,
    pub about: &'static str,
    /// Full invocation including flags, shown by `--help`.
    pub usage: &'static str,
    pub run: ActionFn,
}

pub type ActionFn = fn(&mut lexopt::Parser, &'static Action) -> Result<(), Error>;
pub type RunFn = fn(&mut lexopt::Parser) -> Result<(), Error>;

/// A top-level command: either it dispatches to actions, or it runs itself.
pub struct Command {
    pub name: &'static str,
    pub about: &'static str,
    pub actions: &'static [Action],
    pub run: Option<RunFn>,
}

/// Every top-level command, in help order.
const COMMANDS: &[Command] = &[
    apple::COMMAND,
    auth::COMMAND,
    init::COMMAND,
    validate::COMMAND,
    deployment::COMMAND,
    secret::COMMAND,
    services::COMMAND,
    tenant::COMMAND,
    devices::COMMAND,
    policies::COMMAND,
    groups::COMMAND,
    enrollment::COMMAND,
    version::COMMAND,
];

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
    if let Some(run) = command.run {
        return run(parser);
    }

    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_command_help(command);
            Ok(())
        }
        Some(Value(name)) => {
            let name = name.to_string_lossy();
            let Some(action) = command
                .actions
                .iter()
                .find(|action| action.name == name.as_ref())
            else {
                return Err(Usage::new(format!(
                    "unknown subcommand '{name}' for '{}'; expected one of: {}",
                    command.name,
                    action_names(command)
                ))
                .into());
            };

            (action.run)(parser, action)
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => Err(Usage::new(format!(
            "'{}' requires a subcommand; expected one of: {}",
            command.name,
            action_names(command)
        ))
        .into()),
    }
}

/// Shared body for actions that are wired up but not built yet.
pub fn stub(
    parser: &mut lexopt::Parser,
    action: &'static Action,
    label: &'static str,
) -> Result<(), Error> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_action_help(action);
            Ok(())
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => Err(not_implemented(label)),
    }
}

pub fn print_root_help() {
    println!("Usage: mttx <command> [options]");
    println!();
    println!("Manage Mattrax Cloud or a self-hosted Mattrax deployment from the terminal.");
    println!();
    println!("Commands:");
    print_rows(COMMANDS.iter().map(|command| (command.name, command.about)));
    println!();
    println!("Options:");
    print_rows([
        ("-h, --help", "Print help"),
        ("-V, --version", "Print the CLI version"),
    ]);
    println!();
    println!("Run 'mttx <command> --help' for more information on a command.");
}

pub fn print_command_help(command: &'static Command) {
    if command.actions.is_empty() {
        println!("Usage: mttx {}", command.name);
    } else {
        println!("Usage: mttx {} <action>", command.name);
    }
    println!();
    println!("{}", command.about);

    if !command.actions.is_empty() {
        println!();
        println!("Actions:");
        print_rows(
            command
                .actions
                .iter()
                .map(|action| (action.name, action.about)),
        );
        println!();
        println!(
            "Run 'mttx {} <action> --help' for more information on an action.",
            command.name
        );
    }
}

pub fn print_action_help(action: &Action) {
    println!("Usage: {}", action.usage);
    println!();
    println!("{}", action.about);
}

fn action_names(command: &Command) -> String {
    command
        .actions
        .iter()
        .map(|action| action.name)
        .collect::<Vec<_>>()
        .join(", ")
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
