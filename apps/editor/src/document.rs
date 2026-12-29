//! The open document: its text, what it checks to, and the problems it has.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use mttx_domain::Severity;
use mttx_policy::{
    Catalog, DocumentKind, Fix, Invalid, Lint, SignatureStatus, Target, check_policy,
    compile_apple_yaml, compile_windows, unwrap_signed,
};
use mttx_source::{Diagnostic, Node, NodeKind};
use serde_json::Value;

use crate::edits;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `mattrax.yaml`, the folder's configuration.
    Config,
    Policy(DocumentKind),
}

impl Kind {
    pub fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "mattrax.yaml" | "mattrax.yml" | "mattrax.json"
        ) {
            return Some(Self::Config);
        }
        DocumentKind::from_path(path).map(Self::Policy)
    }

    /// The format the document's text is edited in. A configuration is YAML or JSON,
    /// which `apply_edit` edits the same way as the Android policy format.
    pub fn edit_kind(self) -> DocumentKind {
        match self {
            Self::Config => DocumentKind::AndroidPolicy,
            Self::Policy(kind) => kind,
        }
    }
}

/// A validity error or a lint, located in a file.
#[derive(Clone)]
pub struct Problem {
    pub error: bool,
    pub code: String,
    pub message: String,
    pub file: Option<PathBuf>,
    pub pointer: Option<String>,
    pub line: usize,
    pub column: usize,
    pub fix: Option<Fix>,
}

impl Problem {
    pub fn from_diagnostic(diagnostic: &Diagnostic) -> Self {
        Self {
            error: diagnostic.issue.severity == Severity::Error,
            code: diagnostic.issue.code.to_string(),
            message: diagnostic.issue.message.clone(),
            file: Some(diagnostic.primary.file.to_path_buf()),
            pointer: None,
            line: diagnostic.primary.start.line,
            column: diagnostic.primary.start.column,
            fix: None,
        }
    }

    pub fn in_file(mut self, file: Option<PathBuf>) -> Self {
        self.file = file;
        self
    }

    fn from_invalid(node: &Node, invalid: Invalid) -> Self {
        let (line, column) = located(node, &invalid.pointer);
        Self {
            error: true,
            code: "policy-invalid".to_owned(),
            message: invalid.message,
            file: None,
            pointer: (!invalid.pointer.is_empty()).then_some(invalid.pointer),
            line,
            column,
            fix: None,
        }
    }

    fn from_lint(node: &Node, lint: Lint) -> Self {
        let (line, column) = located(node, &lint.pointer);
        Self {
            error: false,
            code: lint.code.to_owned(),
            message: lint.message,
            file: None,
            pointer: (!lint.pointer.is_empty()).then_some(lint.pointer),
            line,
            column,
            fix: lint.fix,
        }
    }
}

fn located(node: &Node, pointer: &str) -> (usize, usize) {
    let span = node.span_at(pointer);
    (span.start.line, span.start.column)
}

/// The top-level key that starts on `line` or the last line before it, as a pointer.
pub fn key_at_line(node: &Node, line: usize) -> Option<String> {
    let NodeKind::Map(entries) = &node.kind else {
        return None;
    };
    entries
        .iter()
        .rfind(|entry| entry.key_span.start.line <= line)
        .map(|entry| edits::child("", &entry.key))
}

/// A policy checked from its bytes.
pub struct Checked {
    pub node: Option<Node>,
    pub json: Value,
    pub signature: Option<SignatureStatus>,
    pub problems: Vec<Problem>,
}

/// Parses and lints a policy for `target`, validity errors first.
pub fn check_bytes(
    kind: DocumentKind,
    path: &Path,
    bytes: &[u8],
    target: &Target,
    catalog: &Catalog,
) -> Checked {
    let checked = match check_policy(kind, path, bytes, target, catalog, now(), false) {
        Ok(checked) => checked,
        Err(diagnostics) => {
            return Checked {
                node: None,
                json: Value::Null,
                signature: None,
                problems: diagnostics.iter().map(Problem::from_diagnostic).collect(),
            };
        }
    };
    let node = checked.parsed.document;
    let signature = checked.parsed.signature;
    let json = node.to_json(&mut Vec::new()).unwrap_or(Value::Null);
    let id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("policy")
        .to_owned();
    let invalid = match kind {
        _ if catalog.is_empty() => None,
        DocumentKind::AppleYaml => compile_apple_yaml(&node, catalog, &id).err(),
        DocumentKind::WindowsPolicy => compile_windows(&node, catalog, &id).err(),
        _ => None,
    };
    let mut problems: Vec<Problem> = invalid
        .into_iter()
        .flatten()
        .map(|invalid| Problem::from_invalid(&node, invalid))
        .collect();
    problems.extend(
        checked
            .lints
            .into_iter()
            .map(|lint| Problem::from_lint(&node, lint)),
    );
    Checked {
        node: Some(node),
        json,
        signature,
        problems,
    }
}

#[derive(Clone)]
/// A document open in the editor. `text` is what the form and source edit; for a
/// signed profile it is the signed content, and `pristine` holds the file's bytes
/// for as long as `text` still matches them.
pub struct Doc {
    pub path: Option<PathBuf>,
    pub kind: Kind,
    pub text: String,
    pub pristine: Option<Vec<u8>>,
    pub baseline_text: Option<String>,
    pub baseline_json: Option<Value>,
    pub dirty: bool,
    /// The file was signed when it was opened; saving removes the signature.
    pub signed: bool,
    pub signature: Option<SignatureStatus>,
    pub node: Option<Node>,
    pub json: Value,
}

impl Doc {
    pub fn open(path: PathBuf, kind: Kind, bytes: Vec<u8>) -> Self {
        let content = match kind {
            Kind::Policy(DocumentKind::AppleProfile) => unwrap_signed(&bytes).ok().flatten(),
            _ => None,
        };
        let signed = content.is_some();
        let text = String::from_utf8_lossy(content.as_deref().unwrap_or(&bytes)).into_owned();
        Self {
            path: Some(path),
            kind,
            text: text.clone(),
            pristine: Some(bytes),
            baseline_text: Some(text),
            baseline_json: None,
            dirty: false,
            signed,
            signature: None,
            node: None,
            json: Value::Null,
        }
    }

    pub fn unsaved(kind: Kind, text: String) -> Self {
        Self {
            path: None,
            kind,
            text,
            pristine: None,
            baseline_text: None,
            baseline_json: None,
            dirty: true,
            signed: false,
            signature: None,
            node: None,
            json: Value::Null,
        }
    }

    pub fn edit(&mut self, text: String) {
        self.dirty = self.baseline_text.as_deref() != Some(text.as_str());
        self.text = text;
    }

    /// Marks clean when a form edit returns the document to its original state.
    pub fn sync_dirty_from_json(&mut self) {
        if let Some(baseline) = &self.baseline_json {
            self.dirty = baseline != &self.json;
        }
    }

    pub fn capture_baseline_json(&mut self) {
        if self.baseline_text.is_some() && self.baseline_json.is_none() {
            self.baseline_json = Some(self.json.clone());
        }
    }

    pub fn mark_saved(&mut self, path: PathBuf, bytes: Vec<u8>) {
        self.path = Some(path);
        self.pristine = Some(bytes);
        self.baseline_text = Some(self.text.clone());
        self.baseline_json = Some(self.json.clone());
        self.dirty = false;
        self.signed = false;
    }

    fn bytes(&self) -> Vec<u8> {
        if self.dirty {
            return self.text.clone().into_bytes();
        }
        self.pristine
            .clone()
            .unwrap_or_else(|| self.text.clone().into_bytes())
    }

    /// Parses the configuration's text, keeping its tree and JSON for the form and the problems.
    pub fn check_config(&mut self) {
        let path = self
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("mattrax.yaml"));
        let mut diagnostics = Vec::new();
        self.node = Node::parse(&path, &self.text, &mut diagnostics);
        self.json = self
            .node
            .as_ref()
            .and_then(|node| node.to_json(&mut Vec::new()))
            .unwrap_or(Value::Null);
    }

    /// Parses and lints the document for `target`, keeping its tree and JSON. Returns
    /// the problems, validity errors first.
    pub fn check(&mut self, catalog: &Catalog, target: &Target) -> Vec<Problem> {
        let Kind::Policy(kind) = self.kind else {
            return Vec::new();
        };
        let path = self
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled"));
        let checked = check_bytes(kind, &path, &self.bytes(), target, catalog);
        self.node = checked.node;
        self.json = checked.json;
        self.signature = checked.signature;
        let file = self.path.clone();
        checked
            .problems
            .into_iter()
            .map(|problem| problem.in_file(file.clone()))
            .collect()
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64)
}
