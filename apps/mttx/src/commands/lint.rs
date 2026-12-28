//! Lints for policy documents: the warnings `mttx validate`, `mttx deployment create` and
//! `mttx policies validate` print. Lints are never errors; a policy that doesn't parse is.

use std::path::Path;

use apple_dm_policy::ApplePolicyKind;
use mttx_config::{PolicyEntry, Resolved};
use mttx_definitions::{Scope, Source};
use mttx_policy::{Catalog, CheckedPolicy, DocumentKind, Target, check_policy, unwrap_signed};
use mttx_source::{Diagnostic, Diagnostics, SourceFile, Span, pointer_span};

use crate::error::{Error, Reported};

/// A policy checked against definitions, with the source its spans index.
pub struct Checked {
    pub policy: CheckedPolicy,
    pub source: SourceFile,
}

/// Checks a policy file for `kind` and `target`. Failures to parse come back as
/// diagnostics against the file.
pub fn check(
    kind: DocumentKind,
    path: &Path,
    bytes: &[u8],
    target: &Target,
    catalog: &Catalog,
    raw: bool,
    now: i64,
) -> Result<Checked, Diagnostics> {
    let source = SourceFile::new(path, source_text(kind, bytes));
    match check_policy(kind, path, bytes, target, catalog, now, raw) {
        Ok(policy) => Ok(Checked { policy, source }),
        Err(diagnostics) => Err(Diagnostics::from_parts(diagnostics, vec![source])),
    }
}

/// The text a policy's spans index: a signed profile's content, else the file itself.
fn source_text(kind: DocumentKind, bytes: &[u8]) -> String {
    let content = match kind {
        DocumentKind::AppleProfile => unwrap_signed(bytes).ok().flatten(),
        _ => None,
    };
    String::from_utf8_lossy(content.as_deref().unwrap_or(bytes)).into_owned()
}

/// The lints of several policies, rendered together.
#[derive(Default)]
pub struct Report {
    diagnostics: Vec<Diagnostic>,
    sources: Vec<SourceFile>,
    lints: usize,
    policies: usize,
}

impl Report {
    pub fn add(&mut self, checked: Checked) {
        let Checked { policy, source } = checked;
        if policy.lints.is_empty() {
            return;
        }
        for lint in &policy.lints {
            let span = pointer_span(&policy.parsed.document, &lint.pointer)
                .unwrap_or_else(|| Span::at_file_start(source.path()));
            let mut diagnostic = Diagnostic::warning(lint.code, lint.message.clone(), span);
            if let Some(fix) = &lint.fix {
                diagnostic = diagnostic.with_help(fix.title.clone());
            }
            self.diagnostics.push(diagnostic);
        }
        self.lints += policy.lints.len();
        self.policies += 1;
        self.sources.push(source);
    }

    /// The warnings followed by a summary line, or nothing when there are no lints.
    pub fn render(self) -> String {
        if self.lints == 0 {
            return String::new();
        }
        let summary = format!(
            "{} {} in {} {}; approving a deployment with lints needs --force",
            self.lints,
            plural(self.lints, "lint", "lints"),
            self.policies,
            plural(self.policies, "policy", "policies"),
        );
        let rendered = Diagnostics::from_parts(self.diagnostics, self.sources).render();
        format!("{rendered}\n{summary}")
    }

    pub fn print(self) {
        let rendered = self.render();
        if !rendered.is_empty() {
            eprintln!("{rendered}");
        }
    }
}

fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}

/// Lints every validated policy the configuration lists, against `definitions`.
pub fn config(resolved: &Resolved, definitions: Vec<Source>) -> Result<Report, Error> {
    let catalog = Catalog::new(definitions);
    let now = now()?;
    let mut report = Report::default();
    for (entry, path) in resolved.config.policies.iter().zip(&resolved.policy_paths) {
        let Some((kind, target, raw)) = document(entry) else {
            continue;
        };
        let bytes = crate::host::read_file(path)?;
        match check(kind, path, &bytes, &target, &catalog, raw, now) {
            Ok(checked) => report.add(checked),
            Err(diagnostics) => return Err(Reported(diagnostics.render()).into()),
        }
    }
    Ok(report)
}

/// The seconds since the Unix epoch, from the CLI's clock.
pub fn now() -> Result<i64, Error> {
    Ok(crate::host::context()?.clock.now().unix_millis() / 1000)
}

/// How a configured policy is checked: its document kind, the devices it reaches and whether
/// it is sent as written. Certificates and policies with `validate: false` are not checked.
fn document(entry: &PolicyEntry) -> Option<(DocumentKind, Target, bool)> {
    match entry {
        PolicyEntry::Android(policy) => policy
            .validate
            .then(|| (DocumentKind::AndroidPolicy, Target::for_android(), false)),
        PolicyEntry::Windows(policy) => policy.validate.then(|| {
            (
                DocumentKind::WindowsPolicy,
                Target::for_windows(Scope::Device),
                false,
            )
        }),
        PolicyEntry::Apple(policy) => {
            let target = Target::for_apple(policy.conditions.as_ref(), Scope::Device);
            match policy.kind {
                _ if !policy.validate => None,
                ApplePolicyKind::Certificate => None,
                ApplePolicyKind::Profile => Some((DocumentKind::AppleProfile, target, policy.raw)),
                ApplePolicyKind::YamlProfile => Some((DocumentKind::AppleYaml, target, false)),
                ApplePolicyKind::Declaration => {
                    Some((DocumentKind::AppleDeclaration, target, false))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use mttx_definitions::{Scope, load, read_dir};
    use mttx_policy::{Catalog, DocumentKind, Target};

    use super::{Report, check};

    #[test]
    fn near_miss_key_is_warned_with_its_rename() {
        let loaded = load(
            read_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/definitions"))
                .expect("fixture is readable"),
        );
        let source = loaded.source.expect("fixture builds a source");
        let checked = check(
            DocumentKind::AppleYaml,
            Path::new("restrictions.apple.yaml"),
            include_bytes!("../../tests/fixtures/policies/restrictions.apple.yaml"),
            &Target::for_apple(None, Scope::Device),
            &Catalog::new([source]),
            false,
            0,
        )
        .expect("the fixture parses");
        let mut report = Report::default();
        report.add(checked);
        let rendered = report.render();
        assert!(rendered.contains("lint-unknown-key"), "{rendered}");
        assert!(rendered.contains("Rename to `allowCamera`"), "{rendered}");
        assert!(rendered.contains("1 lint in 1 policy"), "{rendered}");
    }
}
