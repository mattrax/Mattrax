//! Root argument parsing and dispatch to a top-level command.

use std::ffi::OsString;
use std::iter::once;
use std::path::PathBuf;

use crate::commands;
use crate::error::{Error, Usage};
use crate::host;

pub fn run() -> Result<(), Error> {
    let (config, rest) = split_config(std::env::args_os().skip(1))?;
    host::select_config(config);
    let first = rest.first().and_then(|word| word.to_str());
    if rest.is_empty() || matches!(first, Some("-h" | "--help")) {
        commands::print_root_help();
        return Ok(());
    }
    if matches!(first, Some("-V" | "--version")) {
        commands::print_version();
        return Ok(());
    }
    let mut parser =
        lexopt::Parser::from_iter(once(OsString::from(commands::ROOT.name)).chain(rest));
    commands::run(&commands::ROOT, &mut parser)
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
