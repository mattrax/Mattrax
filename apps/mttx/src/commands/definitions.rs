//! `mttx definitions ...`: validate, bundle and print the schemas of
//! definition sources.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use lexopt::prelude::*;
use mttx_config::DefinitionSourceSpec;
use mttx_definitions::{
    FORMAT, Loaded, Source, bundle, definition_schema, load, load_bundle, manifest_schema, read_dir,
};
use mttx_domain::Severity;
use mttx_source::Diagnostics;
use semver::Version;

use super::{Kind, Node, block_on, no_args, positionals, print_help, selected_config};
use crate::error::{Error, Reported, Usage};

pub const COMMAND: Node = Node {
    name: "definitions",
    about: "Validate, bundle and inspect policy definition sources",
    usage: "mttx definitions <action>",
    kind: Kind::Group {
        children: &[VALIDATE, BUNDLE, SCHEMA, UPDATE],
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

const UPDATE: Node = Node {
    name: "update",
    about: "Move the configuration's GitHub definition sources to their newest release",
    usage: "mttx definitions update [--config <path>]",
    kind: Kind::Leaf(update),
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

/// Rewrites each GitHub definition source in the configuration file to the highest release of
/// its major version in the definition format this mttx understands. Releases of a newer major
/// version are reported, since this mttx can't use them.
fn update(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    let (path, resolved) = selected_config()?;
    let context = crate::host::context()?;
    let mut text = String::from_utf8(crate::host::read_file(&path)?)
        .map_err(|_| format!("'{}' is not valid UTF-8", path.display()))?;
    let mut sources: Vec<String> = Vec::new();
    for site in &resolved.definition_specs {
        if let DefinitionSourceSpec::Github { github } = &site.spec
            && !sources.contains(github)
        {
            sources.push(github.clone());
        }
    }
    if sources.is_empty() {
        println!("{} has no GitHub definition sources", path.display());
        return Ok(());
    }

    for github in sources {
        let current = mttx_config::parse_github(&github).map_err(Error::from)?;
        let releases = block_on(async {
            mttx_client::definitions::releases(&context, &current.owner, &current.repo)
                .await
                .map_err(crate::error::client)
        })?;
        let plan = plan_update(&current, &releases);
        let repository = format!("{}/{}", current.owner, current.repo);
        if let Some(newer) = &plan.newer {
            println!("{repository} {newer} needs a newer mttx; upgrade mttx to use it");
        }
        let Some(newest) = &plan.update else {
            println!("{repository} {} is up to date", current.version);
            continue;
        };
        let target = update_spec(&current, newest);
        match replace_spec(&text, &github, &target) {
            Some(updated) => {
                println!("{repository} {} -> {newest}", current.version);
                text = updated;
            }
            None => println!(
                "{repository} {newest} is available, but {github} is written in an extended file; update that file"
            ),
        }
    }
    crate::host::write_file(&path, text.as_bytes())?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UpdatePlan {
    newer: Option<Version>,
    update: Option<Version>,
}

fn plan_update(
    current: &mttx_config::GithubSource,
    releases: &[mttx_client::definitions::Release],
) -> UpdatePlan {
    let mut versions: Vec<Version> = releases
        .iter()
        .filter(|release| !release.draft && !release.prerelease)
        .filter_map(|release| release.tag_name.strip_prefix('v'))
        .filter_map(|tag| Version::parse(tag).ok())
        .filter(|version| version.pre.is_empty())
        .collect();
    versions.sort();
    UpdatePlan {
        newer: versions
            .iter()
            .rev()
            .find(|version| version.major > FORMAT)
            .cloned(),
        update: versions
            .iter()
            .rev()
            .find(|version| version.major == FORMAT && **version > current.version)
            .cloned(),
    }
}

fn update_spec(current: &mttx_config::GithubSource, version: &Version) -> String {
    format!("{}/{}@{version}", current.owner, current.repo)
}

/// Replaces each whole occurrence of `old` in `text`: one that no version character follows.
/// `None` when nothing was replaced.
fn replace_spec(text: &str, old: &str, new: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut replaced = false;
    while let Some(at) = rest.find(old) {
        let after = &rest[at + old.len()..];
        out.push_str(&rest[..at]);
        if after.starts_with(|character: char| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+' | '_')
        }) {
            out.push_str(old);
        } else {
            out.push_str(new);
            replaced = true;
        }
        rest = after;
    }
    out.push_str(rest);
    replaced.then_some(out)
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

#[cfg(test)]
mod tests {
    use mttx_client::definitions::Release;

    use super::*;

    fn release(tag: &str, draft: bool, prerelease: bool) -> Release {
        Release {
            tag_name: tag.to_owned(),
            draft,
            prerelease,
        }
    }

    #[test]
    fn update_plans_the_newest_stable_release_of_the_supported_major() {
        let current = mttx_config::parse_github("acme/rules@1.0.0").expect("a valid source");
        let plan = plan_update(
            &current,
            &[
                release("v2.0.0", false, false),
                release("v1.2.0", false, false),
                release("v1.3.0-rc.1", false, true),
                release("v1.9.0", true, false),
                release("v1.1.0", false, false),
            ],
        );
        assert_eq!(
            plan,
            UpdatePlan {
                newer: Some(Version::new(2, 0, 0)),
                update: Some(Version::new(1, 2, 0)),
            }
        );
        assert_eq!(
            update_spec(&current, &Version::new(1, 2, 0)),
            "acme/rules@1.2.0"
        );
    }

    #[test]
    fn update_plans_nothing_when_the_current_version_is_newest() {
        let current = mttx_config::parse_github("acme/rules@1.2.0").expect("a valid source");
        assert_eq!(
            plan_update(&current, &[release("v1.2.0", false, false)]),
            UpdatePlan {
                newer: None,
                update: None,
            }
        );
    }

    #[test]
    fn replace_spec_only_replaces_whole_versions() {
        assert_eq!(
            replace_spec(
                "a: acme/rules@1.0.0",
                "acme/rules@1.0.0",
                "acme/rules@1.2.0"
            ),
            Some("a: acme/rules@1.2.0".to_owned())
        );
        assert_eq!(
            replace_spec(
                "acme/rules@1.0.0\nacme/rules@1.0.0.1",
                "acme/rules@1.0.0",
                "acme/rules@1.2.0"
            ),
            Some("acme/rules@1.2.0\nacme/rules@1.0.0.1".to_owned())
        );
        assert_eq!(
            replace_spec("acme/rules@1.0.0.1", "acme/rules@1.0.0", "acme/rules@1.2.0"),
            None
        );
    }
}
