#![allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]

mod support;

use std::path::Path;
use std::sync::Arc;

use mttx_client::config::{find, read_metadata};
use mttx_client::{Files, Mode};
use mttx_domain::TenantId;
use support::{MemoryFiles, clock_at};

const TENANT: &str = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";

fn files_with(entries: &[(&str, &str)]) -> Arc<MemoryFiles> {
    let files = Arc::new(MemoryFiles::new(clock_at(0)));
    for (path, text) in entries {
        files
            .write(Path::new(path), text.as_bytes(), Mode::Shared)
            .unwrap();
    }
    files
}

#[test]
fn metadata_follows_extends_relative_to_the_extending_file() {
    let files = files_with(&[
        (
            "/project/shared/base.yaml",
            &format!("tenant:\n  id: {TENANT}\n  server: https://mdm.example.com/\n"),
        ),
        (
            "/project/mattrax.yaml",
            "extends: shared/base.yaml\ntenant:\n  name: Acme\n  domain: !Secret domain@1\n",
        ),
    ]);

    let metadata = read_metadata(files.as_ref(), Path::new("/project/mattrax.yaml")).unwrap();
    assert_eq!(metadata.server_url(), "https://mdm.example.com");
    assert_eq!(
        metadata.tenant_id().unwrap(),
        TenantId::parse(TENANT).unwrap()
    );
    assert_eq!(metadata.tenant_name.as_deref(), Some("Acme"));
}

#[test]
fn find_walks_up_from_the_start_directory() {
    let files = files_with(&[("/project/mattrax.json", "{}")]);
    assert_eq!(
        find(files.as_ref(), Path::new("/project/deploy/nested")),
        Some("/project/mattrax.json".into())
    );
}

#[test]
fn invalid_yaml_is_reported_with_its_path() {
    let files = files_with(&[("/project/bad.yaml", "tenant: [unclosed")]);
    let error = read_metadata(files.as_ref(), Path::new("/project/bad.yaml")).unwrap_err();
    assert!(error.contains("/project/bad.yaml"), "{error}");
}

#[test]
fn an_extends_cycle_is_rejected() {
    let files = files_with(&[
        ("/project/a.yaml", "extends: b.yaml\n"),
        ("/project/b.yaml", "extends: a.yaml\n"),
    ]);
    assert!(read_metadata(files.as_ref(), Path::new("/project/a.yaml")).is_err());
}
