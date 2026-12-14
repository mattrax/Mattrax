//! `mattrax enrollment ...`: enrollment links and platform status.

use super::{Action, Command, stub};
use crate::error::Error;

pub const COMMAND: Command = Command {
    name: "enrollment",
    about: "Enrollment links and platform status",
    actions: &[SHOW],
    run: None,
};

const SHOW: Action = Action {
    name: "show",
    about: "Show the enrollment link and platform status",
    usage: "mattrax enrollment show",
    run: show,
};

fn show(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "enrollment show")
}
