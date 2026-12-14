//! `mattrax doctor`: check the local setup.

use lexopt::prelude::*;

use super::{Command, print_command_help};
use crate::error::{Error, Usage, not_implemented};

pub const COMMAND: Command = Command {
    name: "doctor",
    about: "Check the local setup and bucket connectivity",
    usage: "mattrax doctor",
    run,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_command_help(&COMMAND);
            Ok(())
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => Err(not_implemented("doctor")),
    }
}
