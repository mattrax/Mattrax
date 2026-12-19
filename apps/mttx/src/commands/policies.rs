//! `mttx policies ...`: portable policy documents and idempotent apply.

use super::{Action, Command, stub};
use crate::error::{Error, Reported, Usage};
use lexopt::prelude::*;

pub const COMMAND: Command = Command {
    name: "policies",
    about: "Portable policy documents and idempotent apply",
    actions: &[LIST, GET, EXPORT, APPLY, VALIDATE],
    run: None,
};

const LIST: Action = Action {
    name: "list",
    about: "List policies",
    usage: "mttx policies list",
    run: list,
};

const GET: Action = Action {
    name: "get",
    about: "Show one policy",
    usage: "mttx policies get <id>",
    run: get,
};

const EXPORT: Action = Action {
    name: "export",
    about: "Export policies as a portable document",
    usage: "mttx policies export [-o <file>]",
    run: export,
};

const APPLY: Action = Action {
    name: "apply",
    about: "Apply a portable policy document",
    usage: "mttx policies apply [--dry-run] <file>",
    run: apply,
};

const VALIDATE: Action = Action {
    name: "validate",
    about: "Validate a portable policy document",
    usage: "mttx policies validate [--kind profile|declaration|certificate] <file>",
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
    let mut file = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                super::print_action_help(action);
                return Ok(());
            }
            Value(value) => {
                if file.is_some() {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                file = Some(std::path::PathBuf::from(value.string()?));
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let file = file.ok_or_else(|| Usage::new("a policy file is required"))?;
    let text = std::fs::read_to_string(&file)
        .map_err(|error| format!("could not read '{}': {error}", file.display()))?;
    let json = file
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    let document = android_dm_policy::PolicyDocument::parse(&text, json)
        .map_err(|issue| format!("{}: {}", file.display(), issue.message))?;
    match document.validate() {
        Ok(validated) => {
            println!(
                "Policy {} is valid ({} setting(s), token {})",
                file.display(),
                validated.settings.len(),
                validated.token
            );
            Ok(())
        }
        Err(issues) => {
            let mut message = String::new();
            for issue in issues {
                message.push_str(&format!(
                    "{} {}: {}\n",
                    issue.code, issue.pointer, issue.message
                ));
            }
            Err(Reported(message).into())
        }
    }
}
