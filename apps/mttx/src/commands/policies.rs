//! `mttx policies ...`: validate portable policy documents.

use std::path::{Path, PathBuf};

use apple_dm_policy::{ApplePolicyKind, Os, VersionConstraint};
use lexopt::prelude::*;
use mttx_definitions::{Loaded, Scope, Source};
use mttx_domain::Timestamp;
use mttx_policy::{
    Catalog, DocumentKind, Invalid, Platform, SignatureStatus, Target, compile_apple_yaml,
    compile_windows,
};
use mttx_source::{Diagnostic, Diagnostics, Span, pointer_span};

use super::lint::{self, Checked};
use super::{Kind, Node};
use crate::error::{Error, Reported, Usage};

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
    about: "Validate a portable policy document and lint it against definitions",
    usage: "mttx policies validate [--kind profile|yaml_profile|declaration|certificate] [--definitions <dir|bundle>] [--os <os>] [--os-version <constraint>] [--raw] <file>",
    kind: Kind::Leaf(validate),
};

fn validate(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut file = None;
    let mut kind: Option<ApplePolicyKind> = None;
    let mut definitions = None;
    let mut os = None;
    let mut os_version = None;
    let mut raw = false;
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
            Long("definitions") => definitions = Some(PathBuf::from(parser.value()?.string()?)),
            Long("os") => {
                let value = parser.value()?.string()?;
                os = Some(
                    value
                        .parse::<Os>()
                        .map_err(|error| Usage::new(format!("invalid --os: {error}")))?,
                );
            }
            Long("os-version") => {
                let value = parser.value()?.string()?;
                os_version = Some(
                    VersionConstraint::parse(&value)
                        .map_err(|error| Usage::new(format!("invalid --os-version: {error}")))?,
                );
            }
            Long("raw") => raw = true,
            Value(value) => {
                if file.is_some() {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                file = Some(PathBuf::from(value.string()?));
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let file = file.ok_or_else(|| Usage::new("a policy file is required"))?;
    let format = match kind {
        Some(ApplePolicyKind::Certificate) => None,
        Some(ApplePolicyKind::Profile) => Some(DocumentKind::AppleProfile),
        Some(ApplePolicyKind::YamlProfile) => Some(DocumentKind::AppleYaml),
        Some(ApplePolicyKind::Declaration) => Some(DocumentKind::AppleDeclaration),
        None => Some(DocumentKind::from_path(&file).ok_or_else(|| {
            Usage::new(format!(
                "cannot tell the policy type of '{}' from its extension; pass --kind declaration or --kind certificate",
                file.display()
            ))
        })?),
    };
    let bytes = crate::host::read_file(&file)?;
    let Some(kind) = format else {
        return validate_certificate(&file, &bytes);
    };

    let sources = match definitions {
        Some(path) => vec![load_definitions(&path)?],
        None if crate::host::config_path()?.is_some() => {
            super::selected_config_with_definitions(false)?.2
        }
        None => Vec::new(),
    };
    if sources.is_empty() {
        eprintln!(
            "note: no definitions, so lints are not checked; pass --definitions <dir|bundle> or run in a configuration directory"
        );
    }
    let catalog = Catalog::new(sources);
    let target = match kind {
        DocumentKind::WindowsPolicy => Target::for_windows(Scope::Device),
        DocumentKind::AndroidPolicy => Target::for_android(),
        _ => Target {
            platform: os.map(Platform::from),
            os_version,
            ..Target::for_apple(None, Scope::Device)
        },
    };

    let checked = match lint::check(kind, &file, &bytes, &target, &catalog, raw, lint::now()?) {
        Ok(checked) => checked,
        Err(diagnostics) => return Err(Reported(diagnostics.render()).into()),
    };
    let valid = validity(kind, &file, &bytes, &checked, &catalog);
    let signature = checked.policy.parsed.signature.as_ref().map(signature_line);
    let mut report = lint::Report::default();
    report.add(checked);
    report.print();
    let summary = valid?;
    if let Some(signature) = signature {
        println!("{signature}");
    }
    println!("Policy {} is valid ({summary})", file.display());
    Ok(())
}

/// Whether a checked document is valid: it compiles or passes its format's checks. Lints
/// don't count.
fn validity(
    kind: DocumentKind,
    file: &Path,
    bytes: &[u8],
    checked: &Checked,
    catalog: &Catalog,
) -> Result<String, Error> {
    let document = &checked.policy.parsed.document;
    let identifier = file.display().to_string();
    match kind {
        DocumentKind::AppleProfile => apple_dm_policy::validate_profile(bytes)
            .map(|info| {
                if info.is_signed {
                    "signed Apple profile".to_owned()
                } else {
                    "unsigned Apple profile; devices show it as unverified unless it is signed and sent with `raw: true`".to_owned()
                }
            })
            .map_err(|issues| {
                reported(
                    issues
                        .into_iter()
                        .map(|issue| format!("{}: {}\n", issue.code, issue.message))
                        .collect(),
                )
            }),
        DocumentKind::AppleYaml => compile_apple_yaml(document, catalog, &identifier)
            .map(|_| "Apple YAML profile".to_owned())
            .map_err(|problems| invalid(checked, problems)),
        DocumentKind::AppleDeclaration => apple_dm_policy::validate_declaration(bytes)
            .map(|_| "Apple declaration".to_owned())
            .map_err(|error| reported(format!("{}: {}\n", error.code, error.message))),
        DocumentKind::WindowsPolicy => compile_windows(document, catalog, &identifier)
            .map(|policy| format!("Windows policy, {} command(s)", policy.commands.len()))
            .map_err(|problems| invalid(checked, problems)),
        DocumentKind::AndroidPolicy => validate_android(file, bytes),
    }
}

fn validate_certificate(file: &Path, bytes: &[u8]) -> Result<(), Error> {
    apple_dm_policy::validate_certificate(bytes)
        .map_err(|error| reported(format!("{}: {}\n", error.code, error.message)))?;
    println!("Policy {} is valid (Apple certificate)", file.display());
    Ok(())
}

fn invalid(checked: &Checked, problems: Vec<Invalid>) -> Error {
    let document = &checked.policy.parsed.document;
    let diagnostics = problems
        .into_iter()
        .map(|problem| {
            let span = pointer_span(document, &problem.pointer)
                .unwrap_or_else(|| Span::at_file_start(checked.source.path()));
            Diagnostic::new("policy-schema", problem.message, span)
        })
        .collect();
    Reported(Diagnostics::from_parts(diagnostics, vec![checked.source.clone()]).render()).into()
}

fn validate_android(file: &Path, bytes: &[u8]) -> Result<String, Error> {
    let json = file
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    let text = std::str::from_utf8(bytes)
        .map_err(|_| format!("'{}' is not valid UTF-8", file.display()))?;
    let document = android_dm_policy::PolicyDocument::parse(text, json)
        .map_err(|issue| format!("{}: {}", file.display(), issue.message))?;
    match document.validate() {
        Ok(validated) => Ok(format!(
            "{} setting(s), token {}",
            validated.settings.len(),
            validated.token
        )),
        Err(issues) => Err(reported(
            issues
                .into_iter()
                .map(|issue| format!("{} {}: {}\n", issue.code, issue.pointer, issue.message))
                .collect(),
        )),
    }
}

fn reported(message: String) -> Error {
    Reported(message).into()
}

/// The definitions in a directory of definition files, or a processed bundle.
fn load_definitions(path: &Path) -> Result<Source, Error> {
    if crate::host::is_file(path)? {
        let bytes = crate::host::read_file(path)?;
        return mttx_definitions::load_bundle(&bytes)
            .map_err(|message| format!("{}: {message}", path.display()).into());
    }
    let files = mttx_definitions::read_dir(path)
        .map_err(|error| format!("could not read '{}': {error}", path.display()))?;
    let Loaded {
        source,
        diagnostics,
    } = mttx_definitions::load(files);
    match source {
        Some(source)
            if diagnostics
                .iter()
                .all(|diagnostic| !diagnostic.issue.is_error()) =>
        {
            if !diagnostics.is_empty() {
                eprintln!("{}", diagnostics.render());
            }
            Ok(source)
        }
        _ => Err(reported(diagnostics.render())),
    }
}

/// The signature of an Apple profile, shown like a padlock.
fn signature_line(status: &SignatureStatus) -> String {
    match status {
        SignatureStatus::Unsigned => "signature: unsigned".to_owned(),
        SignatureStatus::Valid(signer) => format!(
            "signature: valid — signed by {}, issued by {}, expires {}",
            signer.subject,
            signer.issuer,
            expiry(signer.not_after)
        ),
        SignatureStatus::Untrusted { reason, .. } => format!("signature: untrusted ({reason})"),
        SignatureStatus::Expired(_) => "signature: expired".to_owned(),
        SignatureStatus::Invalid { reason } => format!("signature: invalid ({reason})"),
    }
}

fn expiry(not_after: i64) -> String {
    Timestamp::from_unix_timestamp(not_after).map_or_else(
        |_| not_after.to_string(),
        |timestamp| timestamp.to_offset_date_time().date().to_string(),
    )
}
