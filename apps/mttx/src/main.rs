//! Process entry point.
//!
//! All the work happens in `cli::run`; this file only turns its result into a
//! process exit code. Commands return opaque errors (see `error`), so adding a
//! command never means touching error types or this file.

mod cli;
mod client;
mod commands;
mod config_file;
mod credentials;
mod error;
mod prompt;
mod signin;
mod transfer;

use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error::report(&error),
    }
}
