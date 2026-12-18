mod demo;
const COMMANDS: &[Command] = &[demo::COMMAND];
const VERSION_HELP: &str = "Print the daemon version";
include!("../../mattrax/src/commands_body.rs");
