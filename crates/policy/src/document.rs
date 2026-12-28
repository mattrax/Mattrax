//! Recognising and parsing policy files.

use std::path::Path;

use mttx_source::{Diagnostic, Node, Span, parse_document};

use crate::plist_node::{parse_plist, unwrap_signed};
use crate::signature::SignatureStatus;

/// The format of a policy file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DocumentKind {
    /// `.mobileconfig` or `.plist`: an Apple configuration profile.
    AppleProfile,
    /// `.apple.yaml`, `.apple.yml` or `.apple.json`: an Apple profile written as YAML.
    AppleYaml,
    /// An Apple declaration (`kind: declaration`).
    AppleDeclaration,
    /// `.windows.yaml`, `.windows.yml` or `.windows.json`: a Windows policy.
    WindowsPolicy,
    /// Any other `.yaml`, `.yml` or `.json`: an Android policy.
    AndroidPolicy,
}

impl DocumentKind {
    /// The kind a file's name implies, or `None` for unrecognised extensions.
    pub fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        let ends_with_any =
            |suffixes: &[&str]| suffixes.iter().any(|suffix| name.ends_with(suffix));
        if ends_with_any(&[".apple.yaml", ".apple.yml", ".apple.json"]) {
            Some(Self::AppleYaml)
        } else if ends_with_any(&[".windows.yaml", ".windows.yml", ".windows.json"]) {
            Some(Self::WindowsPolicy)
        } else if ends_with_any(&[".mobileconfig", ".plist"]) {
            Some(Self::AppleProfile)
        } else if ends_with_any(&[".yaml", ".yml", ".json"]) {
            Some(Self::AndroidPolicy)
        } else {
            None
        }
    }
}

/// A parsed policy file. For a signed Apple profile the spans index the signed
/// content (see [`unwrap_signed`]), not the signed file's bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedPolicy {
    pub kind: DocumentKind,
    pub document: Node,
    /// The signature of an Apple profile; `None` for every other kind.
    pub signature: Option<SignatureStatus>,
}

/// Parses a policy file of the given kind. `now` (Unix seconds) decides
/// whether a profile's signing certificate has expired.
pub fn parse_policy(
    kind: DocumentKind,
    path: &Path,
    bytes: &[u8],
    now: i64,
) -> Result<ParsedPolicy, Vec<Diagnostic>> {
    match kind {
        DocumentKind::AppleProfile => {
            let content = unwrap_signed(bytes).map_err(|reason| {
                vec![Diagnostic::new(
                    "policy-parse",
                    reason,
                    Span::at_file_start(path),
                )]
            })?;
            let document = parse_plist(path, content.as_deref().unwrap_or(bytes))?;
            let signature =
                crate::signature::verify_signature(bytes, crate::signature::trust_roots(), now);
            Ok(ParsedPolicy {
                kind,
                document,
                signature: Some(signature),
            })
        }
        DocumentKind::AppleYaml
        | DocumentKind::AppleDeclaration
        | DocumentKind::WindowsPolicy
        | DocumentKind::AndroidPolicy => {
            let text = std::str::from_utf8(bytes).map_err(|error| {
                vec![Diagnostic::new(
                    "policy-parse",
                    format!("file is not UTF-8: {error}"),
                    Span::at_file_start(path),
                )]
            })?;
            let mut diagnostics = Vec::new();
            match parse_document(path, text, &mut diagnostics) {
                Some(document) if diagnostics.is_empty() => Ok(ParsedPolicy {
                    kind,
                    document,
                    signature: None,
                }),
                _ => Err(diagnostics),
            }
        }
    }
}
