//! `mattrax groups ...`: group metadata and membership.

use super::{Action, Command, stub};
use crate::error::Error;

pub const COMMAND: Command = Command {
    name: "groups",
    about: "Group metadata and membership",
    actions: &[LIST, GET, CREATE, APPLY],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List groups",
    usage: "mattrax groups list",
    run: list,
};

const GET: Action = Action {
    name: "get",
    about: "Show one group",
    usage: "mattrax groups get <id>",
    run: get,
};

const CREATE: Action = Action {
    name: "create",
    about: "Create a group",
    usage: "mattrax groups create <name>",
    run: create,
};

const APPLY: Action = Action {
    name: "apply",
    about: "Apply group metadata and membership",
    usage: "mattrax groups apply [--dry-run] <file>",
    run: apply,
};

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "groups list")
}

fn get(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "groups get")
}

fn create(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "groups create")
}

fn apply(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "groups apply")
}
