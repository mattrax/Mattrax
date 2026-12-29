#![allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]

//! The configuration `mttx init` renders from the server's export.

use mttx_client::init;
use mttx_domain::TenantId;

const EXPORT: &str = "tenant:\n  name: Acme\npolicies:\n  - kind: apple\n";

fn tenant() -> TenantId {
    TenantId::parse("tnt_01J0000000000000000000000Z").unwrap()
}

#[test]
fn the_exported_configuration_gains_the_tenant_id_and_server_after_its_tenant_block() {
    let text = init::render_config(EXPORT, &tenant(), Some("https://mdm.example")).unwrap();

    assert_eq!(
        text,
        "# yaml-language-server: $schema=https://mattrax.app/schema/mattrax.json\ntenant:\n  id: tnt_01J0000000000000000000000Z\n  server: \"https://mdm.example\"\n  name: Acme\npolicies:\n  - kind: apple\ndefinitions:\n  - github: mattrax/configurations@1.0.0-beta.1\n"
    );
}

#[test]
fn mattrax_cloud_configurations_omit_the_server() {
    let text = init::render_config(EXPORT, &tenant(), None).unwrap();
    assert!(
        text.starts_with(
            "# yaml-language-server: $schema=https://mattrax.app/schema/mattrax.json\ntenant:\n  id: tnt_01J0000000000000000000000Z\n  name: Acme\n"
        ),
        "{text}"
    );
    assert!(!text.contains("\n  server:"));
}

#[test]
fn an_export_that_already_sets_the_id_is_refused_rather_than_duplicated() {
    let export = "tenant:\n  id: tnt_01J0000000000000000000000Z\n  name: Acme\n";
    assert!(init::render_config(export, &tenant(), None).is_err());
}

#[test]
fn an_export_without_a_tenant_block_is_refused() {
    assert!(init::render_config("policies: []\n", &tenant(), None).is_err());
}
