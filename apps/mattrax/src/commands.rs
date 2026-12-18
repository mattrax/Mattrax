use crate::error::Error;
use std::env;
mod healthcheck;
mod serve;
pub struct Command {
    pub name: &'static str,
    pub about: &'static str,
    pub usage: &'static str,
    pub run: RunFn,
}
pub type RunFn = fn(&mut lexopt::Parser) -> Result<(), Error>;
const COMMANDS: &[Command] = &[serve::COMMAND, healthcheck::COMMAND];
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
    println!(
        "Usage: mattrax <command> [options]\n\n{}\n\nCommands:",
        env!("CARGO_PKG_DESCRIPTION")
    );
    print_rows(COMMANDS.iter().map(|command| (command.name, command.about)));
    println!("\nOptions:");
    print_rows([
        ("-h, --help", "Print help"),
        ("-V, --version", "Print the server version"),
    ]);
    println!("\nRun 'mattrax <command> --help' for more information on a command.");
}
pub fn print_command_help(command: &'static Command) {
    println!("Usage: {}\n\n{}", command.usage, command.about);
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
pub fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
