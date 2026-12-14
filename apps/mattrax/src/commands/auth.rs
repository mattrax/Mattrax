//! `mattrax auth ...`: store, remove or inspect credentials.

use lexopt::prelude::*;

use super::{Action, Command, print_action_help, stub};
use crate::error::{Error, Usage, not_implemented};

pub const COMMAND: Command = Command {
    name: "auth",
    about: "Store, remove or inspect the token and origin",
    actions: &[LOGIN, LOGOUT, STATUS],
    run: None,
};

const LOGIN: Action = Action {
    name: "login",
    about: "Store a token and origin in the config file",
    usage: "mattrax auth login [--url <url>] [--token <token>]",
    run: login,
};

const LOGOUT: Action = Action {
    name: "logout",
    about: "Remove the stored token and origin",
    usage: "mattrax auth logout",
    run: logout,
};

const STATUS: Action = Action {
    name: "status",
    about: "Show the current origin and whether a token is stored",
    usage: "mattrax auth status",
    run: status,
};

// Login parses its own options to show the pattern: every flag is one match
// arm, and `parser.value()` produces the usual lexopt errors for free.
fn login(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut url = None;
    let mut token = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("url") => url = Some(parser.value()?.string()?),
            Long("token") => token = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let _ = (url, token);
    Err(not_implemented("auth login"))
}

fn logout(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "auth logout")
}

fn status(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    stub(parser, action, "auth status")
}
