//! `mattrax policies ...`: portable policy documents and idempotent apply.

use super::{Action, Command, stub};
use crate::error::Error;

pub const COMMAND: Command = Command {
    name: "policies",
    about: "Portable policy documents and idempotent apply",
    actions: &[LIST, GET, EXPORT, APPLY, VALIDATE],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List policies",
    usage: "mattrax policies list",
    run: list,
};

const GET: Action = Action {
    name: "get",
    about: "Show one policy",
    usage: "mattrax policies get <id>",
    run: get,
};

const EXPORT: Action = Action {
    name: "export",
    about: "Export policies as a portable document",
    usage: "mattrax policies export [-o <file>]",
    run: export,
};

const APPLY: Action = Action {
    name: "apply",
    about: "Apply a portable policy document",
    usage: "mattrax policies apply [--dry-run] <file>",
    run: apply,
};

const VALIDATE: Action = Action {
    name: "validate",
    about: "Validate a portable policy document",
    usage: "mattrax policies validate <file>",
    run: validate,
};

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "policies list")
}

fn get(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "policies get")
}

fn export(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "policies export")
}

fn apply(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "policies apply")
}

fn validate(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "policies validate")
}
