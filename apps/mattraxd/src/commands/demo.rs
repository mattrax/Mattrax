use super::{Command, print_command_help, print_version};
use crate::error::{Error, Usage};
use lexopt::prelude::*;
pub const COMMAND: Command = Command {
    name: "demo",
    about: "Print a hello message and the version",
    usage: "mattraxd demo",
    run,
};
fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_command_help(&COMMAND);
            Ok(())
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => {
            println!("hello, world!");
            print_version();
            Ok(())
        }
    }
}
