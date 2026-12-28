#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use mttx_definitions::{Loaded, load, load_bundle, read_dir};
use mttx_source::SourceFile;
use serde_json::json;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/valid")
}

fn lines(parts: &[&str]) -> String {
    let mut text = parts.join("\n");
    text.push('\n');
    text
}

fn manifest(format: u64) -> SourceFile {
    SourceFile::new(
        "definitions.yaml",
        lines(&[&format!("format: {format}"), "name: test", "version: 1.0.0"]),
    )
}

fn definition(path: &str, id: &str) -> SourceFile {
    SourceFile::new(
        path,
        lines(&[
            &format!("id: {id}"),
            "kind: mattrax_config",
            "target: test",
            "title: Test",
        ]),
    )
}

fn codes(loaded: &Loaded) -> Vec<String> {
    loaded
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.issue.code.to_string())
        .collect()
}

#[test]
fn valid_fixture_loads_without_diagnostics() {
    let loaded = load(read_dir(&fixture()).expect("fixture is readable"));
    assert!(
        loaded.diagnostics.is_empty(),
        "{}",
        loaded.diagnostics.render()
    );
    let source = loaded.source.expect("fixture builds a source");
    assert_eq!(source.manifest.name, "example");
    let ids: Vec<&str> = source
        .definitions
        .iter()
        .map(|definition| definition.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "android/com.android.chrome",
            "apple/com.apple.applicationaccess",
            "windows/policy-config-device-lock",
        ]
    );
}

#[test]
fn unknown_field_is_reported_at_its_key() {
    let loaded = load(vec![
        manifest(1),
        SourceFile::new(
            "definitions/a.yaml",
            lines(&[
                "id: test/a",
                "kind: mattrax_config",
                "target: test",
                "title: Test",
                "colour: red",
            ]),
        ),
    ]);
    assert!(loaded.source.is_none());
    assert_eq!(codes(&loaded), ["schema"]);
    assert_eq!(loaded.diagnostics.diagnostics()[0].primary.start.line, 5);
}

#[test]
fn nested_unknown_field_is_reported_at_its_key_not_a_parent_named_in_the_message() {
    let loaded = load(vec![
        manifest(1),
        SourceFile::new(
            "definitions/a.yaml",
            lines(&[
                "id: test/a",
                "kind: mattrax_config",
                "target: test",
                "title: Test",
                "settings:",
                "  - key: enabled",
                "    type: bool",
                "    colour: red",
            ]),
        ),
    ]);
    assert_eq!(codes(&loaded), ["schema"]);
    let primary = &loaded.diagnostics.diagnostics()[0].primary;
    assert_eq!((primary.start.line, primary.start.column), (8, 5));
}

#[test]
fn a_platform_marked_unsupported_on_its_own_is_valid() {
    let loaded = load(vec![
        manifest(1),
        SourceFile::new(
            "definitions/a.yaml",
            lines(&[
                "id: apple/a",
                "kind: apple_payload",
                "target: com.example.a",
                "title: A",
                "availability:",
                "  ios: { introduced: \"17.0\" }",
                "  tvos: { supported: false }",
            ]),
        ),
    ]);
    assert_eq!(codes(&loaded), Vec::<String>::new());
    assert!(loaded.source.is_some());
}

#[test]
fn constraint_that_does_not_fit_the_type_is_reported_at_its_key() {
    let loaded = load(vec![
        manifest(1),
        SourceFile::new(
            "definitions/a.yaml",
            lines(&[
                "id: test/constraints",
                "kind: mattrax_config",
                "target: test",
                "title: Test",
                "settings:",
                "  - key: enabled",
                "    type: bool",
                "    min: 1",
            ]),
        ),
    ]);
    assert!(loaded.source.is_none());
    assert_eq!(codes(&loaded), ["definition-constraint-type"]);
    assert_eq!(loaded.diagnostics.diagnostics()[0].primary.start.line, 8);
}

#[test]
fn duplicate_ids_are_reported_at_the_later_file() {
    let loaded = load(vec![
        manifest(1),
        definition("definitions/a.yaml", "test/same"),
        definition("definitions/b.yaml", "test/same"),
    ]);
    assert!(loaded.source.is_none());
    assert_eq!(codes(&loaded), ["definition-duplicate-id"]);
    let diagnostic = &loaded.diagnostics.diagnostics()[0];
    assert_eq!(diagnostic.primary.file, PathBuf::from("definitions/b.yaml"));
    assert_eq!(diagnostic.primary.start.line, 1);
}

#[test]
fn source_without_manifest_is_reported() {
    let loaded = load(vec![definition("definitions/a.yaml", "test/a")]);
    assert!(loaded.source.is_none());
    assert_eq!(codes(&loaded), ["definition-missing-manifest"]);
}

#[test]
fn newer_format_reports_only_the_format_line() {
    let loaded = load(vec![
        manifest(2),
        definition("definitions/a.yaml", "test/a"),
    ]);
    assert!(loaded.source.is_none());
    assert_eq!(codes(&loaded), ["definition-unsupported-format"]);
    assert_eq!(loaded.diagnostics.diagnostics()[0].primary.start.line, 1);
}

#[test]
fn bundle_from_a_newer_format_is_rejected() {
    let bytes = serde_json::to_vec(&json!({
        "manifest": { "format": 2, "name": "test", "version": "1.0.0" },
        "definitions": [],
    }))
    .unwrap();
    let error = load_bundle(&bytes).expect_err("format 2 is rejected");
    assert!(error.contains("format 2"), "{error}");
    assert!(error.contains("only understands format 1"), "{error}");
}
