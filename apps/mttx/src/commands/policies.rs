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
    let mut kind = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                super::print_action_help(action);
                return Ok(());
            }
            Long("kind") => {
                let value = parser.value()?.string()?;
                kind = Some(
                    value
                        .parse::<apple_dm_policy::ApplePolicyKind>()
                        .map_err(Usage::new)?,
                );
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
    let bytes = std::fs::read(&file)
        .map_err(|error| format!("could not read '{}': {error}", file.display()))?;
    let extension = file
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let kind = match (kind, extension.as_deref()) {
        (Some(kind), _) => kind,
        (None, Some("mobileconfig" | "plist")) => apple_dm_policy::ApplePolicyKind::Profile,
        (None, Some("yaml" | "yml" | "json")) => {
            return validate_android(&file, &bytes, extension.as_deref() == Some("json"));
        }
        (None, _) => {
            return Err(Usage::new(format!(
                "cannot tell the policy type of '{}' from its extension; pass --kind declaration or --kind certificate",
                file.display()
            ))
            .into());
        }
    };
    let result = match kind {
        apple_dm_policy::ApplePolicyKind::Profile => apple_dm_policy::validate_profile(&bytes)
            .map(|info| {
                if info.is_signed {
                    "signed Apple profile".to_owned()
                } else {
                    "unsigned Apple profile; devices show it as unverified unless it is signed and sent with `raw: true`".to_owned()
                }
            })
            .map_err(|issues| {
                issues
                    .into_iter()
                    .map(|issue| format!("{}: {}\n", issue.code, issue.message))
                    .collect::<String>()
            }),
        apple_dm_policy::ApplePolicyKind::Declaration => {
            apple_dm_policy::validate_declaration(&bytes)
                .map(|_| "Apple declaration".to_owned())
                .map_err(|error| format!("invalid-declaration: {error}\n"))
        }
        apple_dm_policy::ApplePolicyKind::Certificate => {
            apple_dm_policy::validate_certificate(&bytes)
                .map(|()| "Apple certificate".to_owned())
                .map_err(|error| format!("invalid-certificate: {error}\n"))
        }
    };
    match result {
        Ok(summary) => {
            println!("Policy {} is valid ({summary})", file.display());
            Ok(())
        }
        Err(message) => Err(Reported(message).into()),
    }
}

fn validate_android(file: &std::path::Path, bytes: &[u8], json: bool) -> Result<(), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| format!("'{}' is not valid UTF-8", file.display()))?;
    let document = android_dm_policy::PolicyDocument::parse(text, json)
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
