use super::{Command, command_run};
use crate::error::{Error, Usage};
use lexopt::prelude::*;
pub const COMMAND: Command = command_run("version", "Print the CLI version", run);
fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            super::print_command_help(&COMMAND);
            Ok(())
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => {
            print_version();
            Ok(())
        }
    }
}
pub fn print_version() {
    println!("{} {}", env!("CARGO_PKG_NAME"), mattrax_version::version!());
}
