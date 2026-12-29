//! Loading definition sources from files and bundles.

use std::collections::BTreeMap;
use std::io;
use std::num::NonZero;
use std::path::{Path, PathBuf};

use mttx_source::{
    Diagnostic, Diagnostics, MapEntry, Node, NodeKind, SourceFile, Span, parse_document,
    pointer_span, serde_error_span,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::check::{Problem, check_definition, check_source};
use crate::model::{Definition, FORMAT, MANIFEST_FILE, Manifest, Source};

/// The result of loading a source: the source when it could be built, and
/// every diagnostic found along the way.
#[derive(Debug)]
pub struct Loaded {
    pub source: Option<Source>,
    pub diagnostics: Diagnostics,
}

/// Sources with at least this many files are read and parsed on several threads.
const PARALLEL_MIN_FILES: usize = 16;

/// Reads every definition file and the manifest under `root`, in path order.
pub fn read_dir(root: &Path) -> io::Result<Vec<SourceFile>> {
    definition_paths(root)?
        .iter()
        .map(|path| read_file(path))
        .collect()
}

/// Reads and loads the definition source under `root`. Files are read and parsed on up to
/// `available_parallelism()` threads; the result equals `load(read_dir(root)?)`.
pub fn load_dir(root: &Path) -> io::Result<Loaded> {
    let paths = definition_paths(root)?;
    let roles = classify(paths.iter().map(PathBuf::as_path));
    let mut files = Vec::with_capacity(paths.len());
    let mut analyses = Vec::with_capacity(paths.len());
    for read in fan_out(&paths, |index, path| read_and_analyse(path, roles[index])) {
        let (file, analysis) = read?;
        files.push(file);
        analyses.push(analysis);
    }
    Ok(assemble(files, &roles, analyses))
}

/// Builds a source from its files and checks it.
pub fn load(files: Vec<SourceFile>) -> Loaded {
    let roles = classify(files.iter().map(|file| file.path.as_path()));
    let analyses = files
        .iter()
        .zip(&roles)
        .map(|(file, role)| analyse(file, *role))
        .collect();
    assemble(files, &roles, analyses)
}

fn definition_paths(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    collect_files(root, &mut paths)?;
    paths.sort();
    Ok(paths)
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

#[expect(
    clippy::disallowed_methods,
    reason = "definition sources are read from the checkout once, when they are loaded"
)]
fn read_file(path: &Path) -> io::Result<SourceFile> {
    Ok(SourceFile::new(
        path.to_path_buf(),
        std::fs::read_to_string(path)?,
    ))
}

fn read_and_analyse(path: &Path, role: Role) -> io::Result<(SourceFile, Analysis)> {
    let file = read_file(path)?;
    let analysis = analyse(&file, role);
    Ok((file, analysis))
}

/// Maps `work` over `items` in order. Large inputs are split into contiguous chunks, one per
/// thread, and the chunks are joined in order, so the output never depends on scheduling.
fn fan_out<T: Sync, R: Send>(items: &[T], work: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism().map_or(1, NonZero::get);
    if workers < 2 || items.len() < PARALLEL_MIN_FILES {
        return items
            .iter()
            .enumerate()
            .map(|(index, item)| work(index, item))
            .collect();
    }
    let chunk = items.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .enumerate()
            .map(|(number, part)| {
                let first = number * chunk;
                let work = &work;
                scope.spawn(move || {
                    part.iter()
                        .enumerate()
                        .map(|(offset, item)| work(first + offset, item))
                        .collect::<Vec<R>>()
                })
            })
            .collect();
        let mut results = Vec::with_capacity(items.len());
        for handle in handles {
            match handle.join() {
                Ok(part) => results.extend(part),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        results
    })
}

/// How a file takes part in a load, decided from the paths alone.
#[derive(Clone, Copy)]
enum Role {
    Manifest,
    Definition,
    DuplicateManifest,
}

fn classify<'a>(paths: impl Iterator<Item = &'a Path>) -> Vec<Role> {
    let mut manifest_seen = false;
    paths
        .map(|path| {
            if !is_manifest(path) {
                Role::Definition
            } else if manifest_seen {
                Role::DuplicateManifest
            } else {
                manifest_seen = true;
                Role::Manifest
            }
        })
        .collect()
}

/// What one file contributes, computed from that file alone.
struct Analysis {
    parse: Vec<Diagnostic>,
    schema: Vec<Diagnostic>,
    body: Body,
}

enum Body {
    Skipped,
    Manifest {
        unsupported: Option<Diagnostic>,
        manifest: Option<Manifest>,
    },
    Definition(Option<Definition>),
}

fn analyse(file: &SourceFile, role: Role) -> Analysis {
    let mut parse = Vec::new();
    let mut schema = Vec::new();
    let body = match role {
        Role::DuplicateManifest => Body::Skipped,
        Role::Manifest => analyse_manifest(file, &mut parse, &mut schema),
        Role::Definition => Body::Definition(
            parse_file(file, &mut parse).and_then(|root| decode_definition(&root, &mut schema)),
        ),
    };
    Analysis {
        parse,
        schema,
        body,
    }
}

fn analyse_manifest(
    file: &SourceFile,
    parse: &mut Vec<Diagnostic>,
    schema: &mut Vec<Diagnostic>,
) -> Body {
    let nothing = Body::Manifest {
        unsupported: None,
        manifest: None,
    };
    let Some(root) = parse_file(file, parse) else {
        return nothing;
    };
    let Some(value) = root.to_json(schema) else {
        return nothing;
    };
    match unsupported_format(value.get("format")) {
        Some(format) => Body::Manifest {
            unsupported: Some(
                Diagnostic::new(
                    "definition-unsupported-format",
                    unsupported_format_message(format),
                    field_span(&root, "format"),
                )
                .with_help("upgrade mttx to use this source"),
            ),
            manifest: None,
        },
        None => Body::Manifest {
            unsupported: None,
            manifest: deserialize(&root, value, schema),
        },
    }
}

/// Puts every file's analysis together in file order. The manifest's schema diagnostics come
/// before the definitions', as they always have.
fn assemble(files: Vec<SourceFile>, roles: &[Role], analyses: Vec<Analysis>) -> Loaded {
    let mut head = Vec::new();
    let mut manifest_index = None;
    for (index, (file, role)) in files.iter().zip(roles).enumerate() {
        match role {
            Role::Manifest => manifest_index = Some(index),
            Role::DuplicateManifest => head.push(Diagnostic::new(
                "definition-duplicate-manifest",
                format!("more than one `{MANIFEST_FILE}` in this source"),
                Span::at_file_start(file.path.as_path()),
            )),
            Role::Definition => {}
        }
    }
    if manifest_index.is_none() {
        head.push(Diagnostic::new(
            "definition-missing-manifest",
            format!("no `{MANIFEST_FILE}` in this source"),
            Span::at_file_start(Path::new(MANIFEST_FILE)),
        ));
    }

    let mut parsed = Vec::new();
    let mut manifest_schema = Vec::new();
    let mut definition_schema = Vec::new();
    let mut manifest = None;
    let mut unsupported = None;
    let mut definitions = Vec::new();
    let mut owners = Vec::new();
    for (index, analysis) in analyses.into_iter().enumerate() {
        let Analysis {
            parse,
            schema,
            body,
        } = analysis;
        parsed.extend(parse);
        match body {
            Body::Skipped => {}
            Body::Manifest {
                unsupported: found,
                manifest: decoded,
            } => {
                manifest_schema = schema;
                unsupported = found;
                manifest = decoded;
            }
            Body::Definition(definition) => {
                definition_schema.extend(schema);
                if let Some(definition) = definition {
                    definitions.push(definition);
                    owners.push(index);
                }
            }
        }
    }

    if let Some(diagnostic) = unsupported {
        let diagnostics = head.into_iter().chain(parsed).chain([diagnostic]).collect();
        return Loaded {
            source: None,
            diagnostics: Diagnostics::from_parts(diagnostics, files),
        };
    }

    let mut problems = Vec::new();
    for (position, definition) in definitions.iter().enumerate() {
        for problem in check_definition(definition) {
            problems.push((owners[position], problem));
        }
    }
    if let (Some(manifest), Some(index)) = (&manifest, manifest_index) {
        for (owner, problem) in check_source(manifest, &definitions) {
            problems.push((owner.map_or(index, |position| owners[position]), problem));
        }
    }

    let mut diagnostics = head;
    diagnostics.extend(parsed);
    diagnostics.extend(manifest_schema);
    diagnostics.extend(definition_schema);
    diagnostics.extend(locate(&files, problems));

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

/// Finds each problem's span by re-parsing only the files that have problems.
fn locate(files: &[SourceFile], problems: Vec<(usize, Problem)>) -> Vec<Diagnostic> {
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
    located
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
