//! The checks a policy goes through before it is stored or deployed: parsing,
//! lints against the definitions and the signature of an Apple profile.

use std::path::Path;

use mttx_source::Diagnostic;

use crate::catalog::Catalog;
use crate::document::{DocumentKind, ParsedPolicy, parse_policy};
use crate::lint::{Lint, lint};
use crate::signature::SignatureStatus;
use crate::target::Target;

/// A policy that parses, with the lints it has for its target.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckedPolicy {
    pub parsed: ParsedPolicy,
    pub lints: Vec<Lint>,
}

/// Parses a policy and lints it for `target`. `raw` says the profile is sent
/// exactly as written, so a signature that doesn't chain to a trusted root is
/// reported; otherwise the tenant CA signs it and that is not a problem.
pub fn check_policy(
    kind: DocumentKind,
    path: &Path,
    bytes: &[u8],
    target: &Target,
    catalog: &Catalog,
    now: i64,
    raw: bool,
) -> Result<CheckedPolicy, Vec<Diagnostic>> {
    let parsed = parse_policy(kind, path, bytes, now)?;
    let mut lints = lint(kind, &parsed.document, catalog, target);
    lints.extend(signature_lint(&parsed, raw));
    Ok(CheckedPolicy { parsed, lints })
}

fn signature_lint(parsed: &ParsedPolicy, raw: bool) -> Option<Lint> {
    let message = match parsed.signature.as_ref()? {
        SignatureStatus::Invalid { reason } => {
            format!("the profile's signature is invalid: {reason}")
        }
        SignatureStatus::Expired(_) => {
            "the profile's signing certificate has expired or is not yet valid".to_owned()
        }
        SignatureStatus::Untrusted { reason, .. } if raw => format!(
            "the profile is sent as written, but its signature doesn't chain to a trusted root: {reason}"
        ),
        SignatureStatus::Untrusted { .. }
        | SignatureStatus::Unsigned
        | SignatureStatus::Valid(_) => return None,
    };
    Some(Lint {
        code: "lint-signature",
        pointer: String::new(),
        message,
        fix: None,
    })
}
