use crate::error::{Error, Result, Usage};
pub struct Command {
    pub name: &'static str,
    pub about: &'static str,
    pub usage: &'static str,
    pub run: RunFn,
}
pub type RunFn = fn(&mut lexopt::Parser) -> Result<(), Error>;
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
    let bin = env!("CARGO_PKG_NAME");
    println!(
        "Usage: {bin} <command> [options]\n\n{}\n\nCommands:",
        env!("CARGO_PKG_DESCRIPTION")
    );
    print_rows(COMMANDS.iter().map(|command| (command.name, command.about)));
    println!("\nOptions:");
    print_rows([
        ("-h, --help", "Print help"),
        ("-V, --version", VERSION_HELP),
    ]);
    println!("\nRun '{bin} <command> --help' for more information on a command.");
}
pub fn print_command_help(command: &'static Command) {
    println!("Usage: {}\n\n{}", command.usage, command.about);
}
pub fn option_value(parser: &mut lexopt::Parser, message: &str) -> Result<String, Error> {
    let value = lexopt::ValueExt::string(parser.value()?)?;
    if value.trim().is_empty() {
        return Err(Usage::new(message).into());
    }
    Ok(value)
}
pub fn print_version() {
    println!("{} {}", env!("CARGO_PKG_NAME"), mattrax_version::version!());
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
