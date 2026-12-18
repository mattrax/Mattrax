mod cli;
mod commands;
#[path = "../../mttx/src/error.rs"]
mod error;
mod telemetry;
use std::process::ExitCode;
fn main() -> ExitCode {
    load_env();
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error::report(&error),
    }
}
fn load_env() {
    if let Err(error) = dotenvy::dotenv()
        && !error.not_found()
    {
        eprintln!("warning: could not load .env: {error}");
    }
}
