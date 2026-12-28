//! `mttx policies ...`: validate portable policy documents.

use super::{Kind, Node};
use crate::error::{Error, Reported, Usage};
use lexopt::prelude::*;

pub const COMMAND: Node = Node {
    name: "policies",
    about: "Validate portable policy documents",
    usage: "mttx policies <action>",
    kind: Kind::Group {
        children: &[VALIDATE],
        default: None,
    },
};

const VALIDATE: Node = Node {
    name: "validate",
    about: "Validate a portable policy document",
    usage: "mttx policies validate [--kind profile|declaration|certificate] <file>",
    kind: Kind::Leaf(validate),
};

fn validate(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut file = None;
    let mut kind = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                super::print_help(action);
                return Ok(());
            }
            Long("kind") => {
                let value = parser.value()?.string()?;
                kind = Some(
                    serde_json::from_value(serde_json::Value::String(value))
                        .map_err(|error| Usage::new(error.to_string()))?,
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
    let bytes = crate::host::read_file(&file)?;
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
        apple_dm_policy::ApplePolicyKind::YamlProfile => Err(
            "YAML profiles are not checked by this command yet; deploy them to a server to validate them\n".to_owned(),
        ),
        apple_dm_policy::ApplePolicyKind::Declaration => {
            apple_dm_policy::validate_declaration(&bytes)
                .map(|_| "Apple declaration".to_owned())
                .map_err(|error| format!("{}: {}\n", error.code, error.message))
        }
        apple_dm_policy::ApplePolicyKind::Certificate => {
            apple_dm_policy::validate_certificate(&bytes)
                .map(|()| "Apple certificate".to_owned())
                .map_err(|error| format!("{}: {}\n", error.code, error.message))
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
