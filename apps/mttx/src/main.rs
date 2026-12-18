mod cli;
mod commands;
mod error;
mod prompt;
mod signin;
use std::process::ExitCode;
fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error::report(&error),
    }
}
