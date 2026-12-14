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

/// Parse arguments that do **not** include the binary name.
#[cfg(test)]
fn run_from<I>(args: I) -> Result<(), Error>
where
    I: IntoIterator,
    I::Item: Into<std::ffi::OsString>,
{
    let mut parser = lexopt::Parser::from_args(args);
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
            commands::print_version();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<(), Error> {
        run_from(args.iter().copied())
    }

    #[test]
    fn version_succeeds() {
        assert!(run(&["--version"]).is_ok());
        assert!(run(&["-V"]).is_ok());
    }

    #[test]
    fn demo_succeeds() {
        assert!(run(&["demo"]).is_ok());
    }

    #[test]
    fn demo_help_succeeds() {
        assert!(run(&["demo", "--help"]).is_ok());
    }

    #[test]
    fn no_arguments_prints_help() {
        assert!(run(&[]).is_ok());
    }

    #[test]
    fn unknown_command_is_a_usage_error() {
        let error = run(&["nope"]).expect_err("unknown command should fail");
        assert!(crate::error::is_usage(&error));
        assert!(error.to_string().contains("unknown command 'nope'"));
    }

    #[test]
    fn extra_argument_is_a_usage_error() {
        let error = run(&["demo", "extra"]).expect_err("extra argument should fail");
        assert!(crate::error::is_usage(&error));
    }

    #[test]
    fn unknown_option_is_a_usage_error() {
        let error = run(&["demo", "--nope"]).expect_err("unknown option should fail");
        assert!(crate::error::is_usage(&error));
    }
}
