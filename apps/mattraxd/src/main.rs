#[path = "../../mattrax/src/cli.rs"]
mod cli;
mod commands;
#[path = "../../mttx/src/error.rs"]
mod error;
use std::process::ExitCode;
fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error::report(&error),
    }
}
