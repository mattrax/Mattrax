//! `mttx definitions ...`: validate, bundle and print the schemas of
//! definition sources.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use lexopt::prelude::*;
use mttx_definitions::{
    Loaded, Source, bundle, definition_schema, load, load_bundle, manifest_schema, read_dir,
};
use mttx_domain::Severity;
use mttx_source::Diagnostics;

use super::{Kind, Node, positionals, print_help};
use crate::error::{Error, Reported, Usage};

pub const COMMAND: Node = Node {
    name: "definitions",
    about: "Validate, bundle and inspect policy definition sources",
    usage: "mttx definitions <action>",
    kind: Kind::Group {
        children: &[VALIDATE, BUNDLE, SCHEMA],
        default: None,
    },
};

const VALIDATE: Node = Node {
    name: "validate",
    about: "Validate a definition directory or processed bundle",
    usage: "mttx definitions validate <path>",
    kind: Kind::Leaf(validate),
};

const BUNDLE: Node = Node {
    name: "bundle",
    about: "Bundle a definition directory into one JSON file",
    usage: "mttx definitions bundle <dir> [--output <file>]",
    kind: Kind::Leaf(bundle_dir),
};

const SCHEMA: Node = Node {
    name: "schema",
    about: "Print the JSON Schema for definitions or the manifest",
    usage: "mttx definitions schema [--manifest]",
    kind: Kind::Leaf(schema),
};

fn validate(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some(arguments) = positionals(parser, action, 1)? else {
        return Ok(());
    };
    let path = arguments
        .into_iter()
        .next()
        .map(PathBuf::from)
        .ok_or_else(|| Usage::new("a definition path is required"))?;

    let source = if path.is_dir() {
        load_dir(&path)?
    } else {
        let bytes = crate::host::read_file(&path)?;
        load_bundle(&bytes).map_err(Reported)?
    };
    println!(
        "{} {}: {} definitions are valid",
        source.manifest.name,
        source.manifest.version,
        source.definitions.len()
    );
    Ok(())
}

fn bundle_dir(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut dir = None;
    let mut output = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Long("output") => output = Some(PathBuf::from(parser.value()?)),
            Value(value) => {
                if dir.is_some() {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                dir = Some(PathBuf::from(value));
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let dir = dir.ok_or_else(|| Usage::new("a definition directory is required"))?;
    let source = load_dir(&dir)?;
    let bytes = bundle(&source);
    match output {
        Some(file) => crate::host::write_file(&file, &bytes)?,
        None => io::stdout()
            .write_all(&bytes)
            .map_err(|error| format!("could not write to stdout: {error}"))?,
    }
    Ok(())
}

fn schema(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut manifest = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Long("manifest") => manifest = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let schema = if manifest {
        manifest_schema()
    } else {
        definition_schema()
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&schema)
            .map_err(|error| format!("could not render the schema: {error}"))?
    );
    Ok(())
}

/// Reads and checks a definition directory. Errors fail the command; warnings
/// are printed to stderr.
fn load_dir(path: &Path) -> Result<Source, Error> {
    let files =
        read_dir(path).map_err(|error| format!("could not read '{}': {error}", path.display()))?;
    let Loaded {
        source,
        diagnostics,
    } = load(files);
    let failed = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.issue.severity == Severity::Error);
    match source {
        Some(source) if !failed => {
            if !diagnostics.is_empty() {
                eprintln!("{}", diagnostics.render());
            }
            Ok(source)
        }
        _ => Err(Reported(render_or_fallback(&diagnostics, path)).into()),
    }
}

fn render_or_fallback(diagnostics: &Diagnostics, path: &Path) -> String {
    if diagnostics.is_empty() {
        format!("'{}' has no valid definitions", path.display())
    } else {
        diagnostics.render()
    }
}
