//! `mttx version`, also behind `--version`.

use lexopt::prelude::*;

use super::Command;
use crate::error::{Error, Usage};

pub const COMMAND: Command = Command {
    name: "version",
    about: "Print the CLI version",
    actions: &[],
    run: Some(run),
};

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
