#![allow(
    clippy::unwrap_used,
    clippy::disallowed_types,
    reason = "tests fail loudly when their setup is wrong; the server and its clock are the testkit's"
)]

mod support;

use std::path::PathBuf;
use std::sync::Arc;

use http::StatusCode;
use mttx_api::{GetAuditEventError, ListAuditEventsError};
use mttx_client::{CallError, Client, Context, StoredCredential, StoredKey};
use mttx_domain::{SystemClock, SystemEntropy};
use mttx_egress::ReqwestEgress;
use mttx_testkit::{TestServer, TestTenant};
use support::MemoryFiles;

const SECRET_EVENTS: &str = "kind:secret.version_created";

/// A client that presents the tenant's testkit session, the way a stored sign-in does.
#[allow(deprecated)]
fn session_client(server: &TestServer, tenant: &TestTenant) -> Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let context = Context {
        clock: Arc::new(SystemClock),
        entropy: Arc::new(SystemEntropy),
        egress: Arc::new(ReqwestEgress::new("mttx-test").unwrap()),
        files: Arc::new(MemoryFiles::new(Arc::new(SystemClock))),
        credentials_path: PathBuf::from("/virtual/mattrax/credentials.json"),
        oidc_token: None,
        github_oidc: None,
        services_url: None,
    };
    let stored = StoredCredential {
        email: Some(tenant.owner.to_string()),
        subject: "subject-1".to_owned(),
        token: tenant.token.secret.clone(),
        key: StoredKey::Software {
            private_key: tenant.token.key.private_scalar(),
        },
    };
    Client::with_credential(
        server.base_url(),
        context,
        Some((server.mattrax_identity().parse().unwrap(), stored)),
    )
}

fn kind(event: &mttx_domain::audit::AuditEvent) -> String {
    serde_json::to_value(event).unwrap()["kind"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn listing_pages_through_every_event_and_filters_them() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    server
        .create_secret_version(&tenant, "api-key", "one")
        .await;
    server
        .create_secret_version(&tenant, "api-key", "two")
        .await;
    let client = session_client(&server, &tenant);

    let full = client
        .audit_list(&tenant.id, None, None, Some(500))
        .await
        .unwrap();
    let mut paged = Vec::new();
    let mut cursor = None;
    loop {
        let page = client
            .audit_list(&tenant.id, None, cursor.take(), Some(1))
            .await
            .unwrap();
        assert!(page.items.len() <= 1);
        paged.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(paged, full.items);
    assert!(full.items.iter().all(|event| event.tenant == tenant.id));

    let secrets = client
        .audit_list(&tenant.id, Some(SECRET_EVENTS.to_owned()), None, None)
        .await
        .unwrap();
    assert_eq!(secrets.items.len(), 2);
    assert!(
        secrets
            .items
            .iter()
            .all(|event| kind(event) == "secret.version_created")
    );
}

#[tokio::test]
async fn an_event_is_read_by_id_and_another_tenants_is_not_found() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    let other = server.tenant_named("Other").await;
    let client = session_client(&server, &tenant);

    let listed = client
        .audit_list(&tenant.id, None, None, Some(1))
        .await
        .unwrap();
    let event = listed.items[0].clone();
    let read = client.audit_get(&tenant.id, &event.id).await.unwrap();
    assert_eq!(read, event);

    let other_client = session_client(&server, &other);
    let error = other_client
        .audit_get(&other.id, &event.id)
        .await
        .unwrap_err();
    let CallError::Api(failure) = error else {
        panic!("expected a typed error");
    };
    assert!(matches!(
        failure.error,
        GetAuditEventError::AuditEventNotFound { .. }
    ));
}

#[tokio::test]
async fn an_invalid_query_is_refused_with_where_it_stopped() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    let client = session_client(&server, &tenant);

    let error = client
        .audit_list(&tenant.id, Some("knd:x".to_owned()), None, None)
        .await
        .unwrap_err();
    let CallError::Api(failure) = error else {
        panic!("expected a typed error");
    };
    let ListAuditEventsError::InvalidAuditQuery { query, .. } = failure.error else {
        panic!("expected invalid-audit-query");
    };
    assert_eq!(query.position, 0);
    assert_eq!(query.suggestion.as_deref(), Some("kind"));
}

#[tokio::test]
async fn tail_delivers_an_event_committed_after_it_connects() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    let client = session_client(&server, &tenant);
    let mut stream = client.audit_stream(&tenant.id, Some(SECRET_EVENTS.to_owned()), None);

    let (event, ()) = tokio::join!(stream.next(), async {
        server.polls.parked().await;
        server
            .create_secret_version(&tenant, "api-key", "after")
            .await;
        server.polls.release().await;
    });

    let event = event.unwrap();
    assert_eq!(kind(&event), "secret.version_created");
    assert_eq!(event.tenant, tenant.id);
}

#[tokio::test]
async fn a_resumed_tail_starts_after_the_last_event_it_saw() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    let client = session_client(&server, &tenant);
    server
        .create_secret_version(&tenant, "api-key", "first")
        .await;
    let seen = client
        .audit_list(&tenant.id, Some(SECRET_EVENTS.to_owned()), None, Some(1))
        .await
        .unwrap()
        .items
        .remove(0);
    let mut stream = client.audit_stream(
        &tenant.id,
        Some(SECRET_EVENTS.to_owned()),
        Some(seen.id.clone()),
    );

    let (event, ()) = tokio::join!(stream.next(), async {
        server.polls.parked().await;
        server
            .create_secret_version(&tenant, "api-key", "second")
            .await;
        server.polls.release().await;
    });

    let event = event.unwrap();
    assert_ne!(event.id, seen.id);
    assert_eq!(kind(&event), "secret.version_created");
}

#[tokio::test]
async fn tail_ends_with_the_problem_once_its_session_is_revoked() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    let client = session_client(&server, &tenant);
    let mut stream = client.audit_stream(&tenant.id, None, None);

    let (result, ()) = tokio::join!(stream.next(), async {
        server.polls.parked().await;
        server
            .delete_as("/api/v1/auth/session", &tenant.token)
            .send()
            .await
            .assert_status(StatusCode::NO_CONTENT);
        server.polls.release().await;
    });

    let error = result.unwrap_err();
    assert!(error.to_string().contains("session-revoked"), "{error}");
}
