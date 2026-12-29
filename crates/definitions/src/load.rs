//! Loading definition sources from files and bundles.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use mttx_source::{
    Diagnostic, Diagnostics, MapEntry, Node, NodeKind, SourceFile, Span, parse_document,
    pointer_span, serde_error_span,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::check::{check_definition, check_source};
use crate::model::{Definition, FORMAT, MANIFEST_FILE, Source};

/// The result of loading a source: the source when it could be built, and
/// every diagnostic found along the way.
#[derive(Debug)]
pub struct Loaded {
    pub source: Option<Source>,
    pub diagnostics: Diagnostics,
}

/// Reads every definition file and the manifest under `root`.
#[expect(
    clippy::disallowed_methods,
    reason = "definition sources are read from the checkout once, when they are loaded"
)]
pub fn read_dir(root: &Path) -> io::Result<Vec<SourceFile>> {
    let mut paths = Vec::new();
    collect_files(root, &mut paths)?;
    paths.sort();
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let source = std::fs::read_to_string(&path)?;
        files.push(SourceFile::new(path, source));
    }
    Ok(files)
}

fn collect_files(dir: &Path, paths: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect_files(&path, paths)?;
        } else if is_definition_file(&path) && path.is_file() {
            paths.push(path);
        }
    }
    Ok(())
}

fn is_definition_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("yaml" | "yml" | "json")
    )
}

fn is_manifest(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some(MANIFEST_FILE)
}

/// Builds a source from its files and checks it.
pub fn load(files: Vec<SourceFile>) -> Loaded {
    let mut head = Vec::new();
    let mut manifest_file = None;
    let mut definition_files = Vec::new();
    for (index, file) in files.iter().enumerate() {
        if !is_manifest(&file.path) {
            definition_files.push(index);
        } else if manifest_file.is_none() {
            manifest_file = Some(index);
        } else {
            head.push(Diagnostic::new(
                "definition-duplicate-manifest",
                format!("more than one `{MANIFEST_FILE}` in this source"),
                Span::at_file_start(file.path.as_path()),
            ));
        }
    }
    if manifest_file.is_none() {
        head.push(Diagnostic::new(
            "definition-missing-manifest",
            format!("no `{MANIFEST_FILE}` in this source"),
            Span::at_file_start(Path::new(MANIFEST_FILE)),
        ));
    }

    let mut parsed: Vec<Vec<Diagnostic>> = vec![Vec::new(); files.len()];
    let mut schema = Vec::new();
    let mut manifest = None;
    let mut unsupported = None;
    if let Some(index) = manifest_file
        && let Some(root) = parse_file(&files[index], &mut parsed[index])
        && let Some(value) = root.to_json(&mut schema)
    {
        match unsupported_format(value.get("format")) {
            Some(format) => {
                unsupported = Some(
                    Diagnostic::new(
                        "definition-unsupported-format",
                        unsupported_format_message(format),
                        field_span(&root, "format"),
                    )
                    .with_help("upgrade mttx to use this source"),
                );
            }
            None => manifest = deserialize(&root, value, &mut schema),
        }
    }

    let mut definitions = Vec::new();
    let mut owners = Vec::new();
    for index in definition_files {
        let Some(root) = parse_file(&files[index], &mut parsed[index]) else {
            continue;
        };
        if let Some(definition) = decode_definition(&root, &mut schema) {
            definitions.push(definition);
            owners.push(index);
        }
    }

    let mut problems = Vec::new();
    for (position, definition) in definitions.iter().enumerate() {
        for problem in check_definition(definition) {
            problems.push((owners[position], problem));
        }
    }
    if let (Some(manifest), Some(index)) = (&manifest, manifest_file) {
        for (owner, problem) in check_source(manifest, &definitions) {
            problems.push((owner.map_or(index, |position| owners[position]), problem));
        }
    }

    let mut trees: BTreeMap<usize, Option<Node>> = BTreeMap::new();
    let mut located = Vec::with_capacity(problems.len());
    for (index, problem) in problems {
        let root = trees
            .entry(index)
            .or_insert_with(|| parse_file(&files[index], &mut Vec::new()));
        let Some(root) = root else {
            continue;
        };
        let span = pointer_span(root, &problem.pointer).unwrap_or_else(|| root.span.clone());
        located.push(Diagnostic::new(problem.code, problem.message, span));
    }

    if let Some(diagnostic) = unsupported {
        let diagnostics = head
            .into_iter()
            .chain(parsed.into_iter().flatten())
            .chain([diagnostic])
            .collect();
        return Loaded {
            source: None,
            diagnostics: Diagnostics::from_parts(diagnostics, files),
        };
    }

    let mut diagnostics = head;
    diagnostics.extend(parsed.into_iter().flatten());
    diagnostics.extend(schema);
    diagnostics.extend(located);

    let source = match manifest {
        Some(manifest)
            if diagnostics
                .iter()
                .all(|diagnostic| !diagnostic.issue.is_error()) =>
        {
            Some(Source {
                manifest,
                definitions,
            })
        }
        _ => None,
    };
    Loaded {
        source,
        diagnostics: Diagnostics::from_parts(diagnostics, files),
    }
}

fn parse_file(file: &SourceFile, diagnostics: &mut Vec<Diagnostic>) -> Option<Node> {
    parse_document(&file.path, &file.source, diagnostics)
}

/// Reads a processed bundle.
pub fn load_bundle(bytes: &[u8]) -> Result<Source, String> {
    match serde_json::from_slice::<Source>(bytes) {
        Ok(source) if source.manifest.format <= FORMAT => check_bundle(source),
        _ => load_bundle_from_value(bytes),
    }
}

fn load_bundle_from_value(bytes: &[u8]) -> Result<Source, String> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|error| format!("invalid bundle: {error}"))?;
    if let Some(format) = unsupported_format(value.pointer("/manifest/format")) {
        return Err(format!(
            "{}; upgrade mttx to use this source",
            unsupported_format_message(format)
        ));
    }
    let source: Source =
        serde_path_to_error::deserialize(value).map_err(|error| error.to_string())?;
    check_bundle(source)
}

fn check_bundle(source: Source) -> Result<Source, String> {
    let mut problems = Vec::new();
    for (position, definition) in source.definitions.iter().enumerate() {
        for problem in check_definition(definition) {
            problems.push(format!(
                "definitions/{position}{}: {}",
                problem.pointer, problem.message
            ));
        }
    }
    for (owner, problem) in check_source(&source.manifest, &source.definitions) {
        let location = match owner {
            Some(position) => format!("definitions/{position}"),
            None => "manifest".to_owned(),
        };
        problems.push(format!(
            "{location}{}: {}",
            problem.pointer, problem.message
        ));
    }

    if problems.is_empty() {
        Ok(source)
    } else {
        Err(problems.join("\n"))
    }
}

/// Writes a source as a processed bundle.
pub fn bundle(source: &Source) -> Vec<u8> {
    serde_json::to_vec(source).expect("a definition source always serialises to JSON")
}

fn unsupported_format(format: Option<&Value>) -> Option<u64> {
    format?.as_u64().filter(|format| *format > FORMAT)
}

fn unsupported_format_message(format: u64) -> String {
    format!(
        "this source uses definition format {format}, but this version of mttx only understands format {FORMAT}"
    )
}

fn decode_definition(root: &Node, diagnostics: &mut Vec<Diagnostic>) -> Option<Definition> {
    if let Some(definition) = root.decode() {
        return Some(definition);
    }
    let value = root.to_json(diagnostics)?;
    deserialize(root, value, diagnostics)
}

fn deserialize<T: DeserializeOwned>(
    root: &Node,
    value: Value,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<T> {
    match serde_path_to_error::deserialize(value) {
        Ok(parsed) => Some(parsed),
        Err(error) => {
            let span = serde_error_span(root, error.path(), &error.inner().to_string());
            diagnostics.push(Diagnostic::new("schema", error.to_string(), span));
            None
        }
    }
}

fn field_span(root: &Node, key: &str) -> Span {
    map_entry(root, key).map_or_else(|| root.span.clone(), |entry| entry.value.span.clone())
}

fn map_entry<'a>(node: &'a Node, key: &str) -> Option<&'a MapEntry> {
    match &node.kind {
        NodeKind::Map(entries) => entries.iter().find(|entry| entry.key == key),
        _ => None,
    }
}
