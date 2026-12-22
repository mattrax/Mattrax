//! Root argument parsing and dispatch to a top-level command.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use lexopt::prelude::*;

use crate::commands;
use crate::error::{Error, Usage};
use crate::host;

pub fn run() -> Result<(), Error> {
    let mut arguments = std::env::args_os();
    let program = arguments.next();
    let (config, rest) = split_config(arguments)?;
    host::select_config(config);
    let mut parser = lexopt::Parser::from_iter(program.into_iter().chain(rest));
    parse(&mut parser)
}

/// Takes `--config <path>` (or `--config=<path>`) out of the arguments, wherever
/// it appears, so every command sees the same selection.
fn split_config(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<(Option<PathBuf>, Vec<OsString>), Error> {
    let mut config = None;
    let mut rest = Vec::new();
    let mut iter = arguments.into_iter();
    while let Some(argument) = iter.next() {
        match argument.to_str() {
            Some("--config") => {
                let value = iter
                    .next()
                    .ok_or_else(|| Usage::new("--config needs a path"))?;
                config = Some(PathBuf::from(value));
            }
            Some(text) if let Some(path) = text.strip_prefix("--config=") => {
                config = Some(PathBuf::from(path));
            }
            _ => rest.push(argument),
        }
    }
    Ok((config, rest))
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
#[allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::split_config;

    fn split(arguments: &[&str]) -> (Option<PathBuf>, Vec<String>) {
        let (config, rest) = split_config(arguments.iter().copied().map(OsString::from)).unwrap();
        (
            config,
            rest.into_iter()
                .map(|argument| argument.into_string().unwrap())
                .collect(),
        )
    }

    #[test]
    fn config_is_taken_from_any_position() {
        let expected = Some(PathBuf::from("staging.yaml"));
        assert_eq!(
            split(&["--config", "staging.yaml", "validate", "--offline"]),
            (
                expected.clone(),
                vec!["validate".into(), "--offline".into()]
            )
        );
        assert_eq!(
            split(&["validate", "--config=staging.yaml"]),
            (expected, vec!["validate".into()])
        );
    }

    #[test]
    fn a_missing_config_path_is_an_error() {
        assert!(
            split_config(["validate", "--config"].iter().copied().map(OsString::from)).is_err()
        );
    }
}
