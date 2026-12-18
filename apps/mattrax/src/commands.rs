use std::env;
mod healthcheck;
mod serve;
const COMMANDS: &[Command] = &[serve::COMMAND, healthcheck::COMMAND];
const VERSION_HELP: &str = "Print the server version";
include!("commands_body.rs");
pub fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
