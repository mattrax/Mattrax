#![allow(clippy::unwrap_used)]

use std::fs;

use mttx_client::config::read_metadata;
use mttx_domain::TenantId;
use mttx_testkit::TestDir;

const TENANT: &str = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";

#[test]
fn metadata_follows_extends_relative_to_the_extending_file() {
    let dir = TestDir::new("metadata");
    fs::create_dir_all(dir.join("shared")).unwrap();
    fs::write(
        dir.join("shared/base.yaml"),
        format!("tenant:\n  id: {TENANT}\n  server: https://mdm.example.com/\n"),
    )
    .unwrap();
    fs::write(
        dir.join("mattrax.yaml"),
        "extends: shared/base.yaml\ntenant:\n  name: Acme\n  domain: !Secret domain@1\n",
    )
    .unwrap();

    let metadata = read_metadata(&dir.join("mattrax.yaml")).unwrap();
    assert_eq!(metadata.tenant_id, Some(TenantId::parse(TENANT).unwrap()));
    assert_eq!(metadata.server_url(), "https://mdm.example.com");
    assert_eq!(metadata.tenant_name.as_deref(), Some("Acme"));
}

#[test]
fn metadata_defaults_to_mattrax_cloud_and_explains_a_missing_tenant_id() {
    let dir = TestDir::new("metadata");
    fs::write(dir.join("mattrax.json"), r#"{"tenant": {"name": "Acme"}}"#).unwrap();

    let metadata = read_metadata(&dir.join("mattrax.json")).unwrap();
    assert_eq!(metadata.server_url(), mttx_client::CLOUD_URL);
    assert!(metadata.tenant_id().unwrap_err().contains("tenant.id"));
}

#[test]
fn metadata_rejects_an_invalid_tenant_id_and_extends_cycles() {
    let dir = TestDir::new("metadata");
    fs::write(dir.join("bad.yaml"), "tenant:\n  id: tnt_nope\n").unwrap();
    assert!(read_metadata(&dir.join("bad.yaml")).is_err());

    fs::write(dir.join("a.yaml"), "extends: b.yaml\n").unwrap();
    fs::write(dir.join("b.yaml"), "extends: a.yaml\n").unwrap();
    assert!(read_metadata(&dir.join("a.yaml")).is_err());
}
