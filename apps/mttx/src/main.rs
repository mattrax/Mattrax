#[path = "../../mattrax/src/cli.rs"]
mod cli;
mod commands;
mod error;
pub mod prompt;
pub mod signin;
use std::process::ExitCode;
fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error::report(&error),
    }
}
