//! Root argument parsing and dispatch to a top-level command.
//!
//! There are no global flags yet; once there are, this is the place to consume
//! them before handing the remaining arguments to a command.

use std::ffi::OsStr;

use lexopt::prelude::*;

use crate::commands;
use crate::error::{Error, Usage};

pub fn run() -> Result<(), Error> {
    let mut parser = lexopt::Parser::from_env();
    parse(&mut parser)
}

fn parse(parser: &mut lexopt::Parser) -> Result<(), Error> {
    match parser.next()? {
        None => {
            commands::print_root_help();
            Ok(())
        }
        Some(Short('h') | Long("help")) => {
            commands::print_root_help();
            Ok(())
        }
        Some(Short('V') | Long("version")) => {
            println!("{} {}", env!("CARGO_PKG_NAME"), mattrax_version::version!());

            Ok(())
        }
        Some(Value(name)) => dispatch(&name, parser),
        Some(arg) => Err(Usage::unexpected(arg).into()),
    }
}

fn dispatch(name: &OsStr, parser: &mut lexopt::Parser) -> Result<(), Error> {
    let Some(name) = name.to_str() else {
        return Err(Usage::new(format!("unknown command '{}'", name.to_string_lossy())).into());
    };

    let Some(command) = commands::find(name) else {
        return Err(Usage::new(format!(
            "unknown command '{name}'; expected one of: {}",
            commands::command_names()
        ))
        .into());
    };

    commands::run(command, parser)
}
