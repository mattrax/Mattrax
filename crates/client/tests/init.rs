#![allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]

//! The state \`mttx init\` keeps on disk: the pending file's place and contents,
//! and the configuration rendered from the server's export.

mod support;

use std::path::Path;
use std::sync::Arc;

use mttx_client::Context;
use mttx_client::init::{
    self, Genesis, GenesisAdministrator, GenesisProvider, PendingCreator, PendingInit,
};
use mttx_domain::{Clock, TenantId};
use support::{FixedEntropy, MemoryFiles, clock_at};

const EXPORT: &str = "tenant:\n  name: Acme\npolicies:\n  - kind: apple\n";

fn tenant() -> TenantId {
    TenantId::parse("tnt_01J0000000000000000000000Z").unwrap()
}

fn context(clock: Arc<dyn Clock>) -> (Context, Arc<MemoryFiles>) {
    let files = Arc::new(MemoryFiles::new(clock.clone()));
    let context = Context {
        clock,
        entropy: Arc::new(FixedEntropy(3)),
        egress: Arc::new(NoEgress),
        files: files.clone(),
        credentials_path: "/virtual/credentials.json".into(),
        oidc_token: None,
        github_oidc: None,
        services_url: None,
    };
    (context, files)
}

struct NoEgress;

impl mttx_egress::Egress for NoEgress {
    fn send(
        &self,
        _policy: mttx_egress::Policy,
        _request: mttx_egress::Request,
    ) -> mttx_egress::SendFuture<'_> {
        Box::pin(async { Err(mttx_egress::Error::new("no network in this test")) })
    }
}

#[test]
fn the_pending_file_sits_beside_the_configuration() {
    assert_eq!(
        init::pending_path(Path::new("/repo/mattrax.yaml")),
        Path::new("/repo/mattrax.yaml.pending")
    );
    assert_eq!(
        init::pending_path(Path::new("staging.yaml")),
        Path::new("staging.yaml.pending")
    );
}

#[test]
fn a_pending_tenant_survives_a_round_trip_through_the_file() {
    let (context, _) = context(clock_at(1_000_000));
    let path = Path::new("/repo/mattrax.yaml.pending");
    let pending = PendingInit {
        server: "https://mdm.example".to_owned(),
        name: "Acme".to_owned(),
        tenant_id: tenant(),
        creator: PendingCreator::Key {
            id: "key-1".to_owned(),
        },
        genesis: Some(Genesis {
            provider: GenesisProvider::Oidc {
                issuer: "https://idp.example".to_owned(),
                client_id: "mdm".to_owned(),
            },
            administrator: GenesisAdministrator::Subject {
                subject: "00u1ada".to_owned(),
            },
        }),
    };

    init::write_pending(&context, path, &pending).unwrap();

    assert_eq!(init::read_pending(&context, path).unwrap(), Some(pending));
    init::remove_pending(&context, path).unwrap();
    assert_eq!(init::read_pending(&context, path).unwrap(), None);
}

#[test]
fn the_exported_configuration_gains_the_tenant_id_and_server_after_its_tenant_block() {
    let text = init::render_config(EXPORT, &tenant(), Some("https://mdm.example")).unwrap();

    assert_eq!(
        text,
        "tenant:\n  id: tnt_01J0000000000000000000000Z\n  server: \"https://mdm.example\"\n  name: Acme\npolicies:\n  - kind: apple\n"
    );
}

#[test]
fn mattrax_cloud_configurations_omit_the_server() {
    let text = init::render_config(EXPORT, &tenant(), None).unwrap();
    assert!(
        text.starts_with("tenant:\n  id: tnt_01J0000000000000000000000Z\n  name: Acme\n"),
        "{text}"
    );
    assert!(!text.contains("server:"));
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
