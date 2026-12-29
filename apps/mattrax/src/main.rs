//! Process entry point.
//!
//! All the work happens in `cli::run`; this file only turns its result into a
//! process exit code. Commands return opaque errors (see `error`), so adding a
//! command never means touching error types or this file.

#![expect(
    clippy::disallowed_methods,
    clippy::disallowed_macros,
    reason = "the process entry point, telemetry and the serve wiring read the process environment, start the async runtime and wait on shutdown signals"
)]

mod cli;
mod commands;
mod error;
mod telemetry;

use std::process::ExitCode;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    load_env();

    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error::report(&error),
    }
}

/// Loads `.env` from the working directory or a parent, if one exists.
///
/// Variables already set in the environment win. A missing file is fine; a
/// malformed one is reported but does not stop the CLI.
fn load_env() {
    if let Err(error) = dotenvy::dotenv()
        && !error.not_found()
    {
        eprintln!("warning: could not load .env: {error}");
    }
}
