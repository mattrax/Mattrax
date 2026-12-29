//! Process entry point.
//!
//! All the work happens in `cli::run`; this file only turns its result into a
//! process exit code. Commands return opaque errors (see `error`), so adding a
//! command never means touching error types or this file.

mod cli;
mod commands;
mod error;
mod host;
mod prompt;
mod signin;

use std::process::ExitCode;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error::report(&error),
    }
}
