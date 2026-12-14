//! `mattrax devices ...`: search, inspect and act on devices.

use super::{Action, Command, stub};
use crate::error::Error;

pub const COMMAND: Command = Command {
    name: "devices",
    about: "Search, inspect and act on devices",
    actions: &[LIST, GET, ACTION, UNENROLL],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List devices",
    usage: "mattrax devices list",
    run: list,
};

const GET: Action = Action {
    name: "get",
    about: "Show one device",
    usage: "mattrax devices get <id>",
    run: get,
};

const ACTION: Action = Action {
    name: "action",
    about: "Queue an action for a device",
    usage: "mattrax devices action <id> <action>",
    run: action,
};

const UNENROLL: Action = Action {
    name: "unenroll",
    about: "Unenroll a device",
    usage: "mattrax devices unenroll <id>",
    run: unenroll,
};

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "devices list")
}

fn get(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "devices get")
}

fn action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "devices action")
}

fn unenroll(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "devices unenroll")
}
