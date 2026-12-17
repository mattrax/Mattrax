//! Error plumbing shared by every command.
//!
//! Commands return an opaque boxed error rather than declaring an error enum
//! each. Anything that is not a usage mistake is reported as-is and exits with
//! code 1; anything tagged as [`Usage`] (or produced by `lexopt` while parsing)
//! exits with code 2. This keeps the common path free of boilerplate while still
//! giving scripts a stable way to tell "you called me wrong" from "it failed".

use std::error::Error as StdError;
use std::fmt;
use std::process::ExitCode;

use lexopt::Arg;

/// The untyped error every command propagates. Downcast it to inspect, box it
/// to add context, or just let `main` report it.
pub type Error = Box<dyn StdError + Send + Sync + 'static>;

/// Build an opaque runtime error from a plain message.
pub fn msg(message: impl Into<String>) -> Error {
    Box::new(Reported(message.into()))
}

/// The command line itself was wrong: unknown command, missing value, extra
/// argument. Carrying a marker type means no command has to declare an error
/// enum just to distinguish usage mistakes from runtime failures.
#[derive(Debug)]
pub struct Usage(String);

impl Usage {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// Report an option or positional argument the current command does not
    /// accept.
    pub fn unexpected(arg: Arg<'_>) -> Self {
        let found = match arg {
            Arg::Short(value) => format!("-{value}"),
            Arg::Long(value) => format!("--{value}"),
            Arg::Value(value) => value.to_string_lossy().into_owned(),
        };
        Self::new(format!("unexpected argument '{found}'"))
    }
}

impl fmt::Display for Usage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for Usage {}

/// An error whose message is already formatted for the terminal (for
/// example, source diagnostics rendered like rustc errors).
#[derive(Debug)]
pub struct Reported(pub String);

impl fmt::Display for Reported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for Reported {}

/// Convert a client error, rendering configuration diagnostics without the
/// generic error prefix used for runtime failures.
pub fn client(error: mttx_client::Error) -> Error {
    match error {
        mttx_client::Error::Config(diagnostics) => Reported(diagnostics.render()).into(),
        other => other.into(),
    }
}

/// A placeholder for commands that are wired into the CLI but not built yet.
pub fn not_implemented(command: &str) -> Error {
    format!("'{command}' is not implemented yet").into()
}

/// Whether an error is the caller's fault rather than a runtime failure.
pub fn is_usage(error: &Error) -> bool {
    error.is::<Usage>() || error.is::<lexopt::Error>()
}

/// Print an error and pick the process exit code.
///
/// 2 for usage mistakes, 1 for runtime failures, so shell scripts can react to
/// the difference without parsing stderr.
pub fn report(error: &Error) -> ExitCode {
    if let Some(reported) = error.downcast_ref::<Reported>() {
        eprintln!("{}", reported.0);
        return ExitCode::FAILURE;
    }

    eprintln!("error: {error}");

    if is_usage(error) {
        eprintln!();
        eprintln!("Run '{} --help' for usage.", env!("CARGO_PKG_NAME"));
        ExitCode::from(2)
    } else {
        ExitCode::FAILURE
    }
}
