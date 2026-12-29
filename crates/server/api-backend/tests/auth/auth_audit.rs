#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use http::StatusCode;
use mttx_api_backend::identity::sessions;
use mttx_api_backend::identity::sign_in;
use mttx_api_backend::identity::sign_in::Origin;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::audit::{
    AuditActor, AuditEvent, AuditFilter, AuditKind, Credential as AuditCredential, Outcome,
};
use mttx_domain::{Email, TenantId};
use mttx_testkit::{Credential, DpopKey, TestResponseExt, TestServer, unique_email};
use serde_json::json;

fn config(tenant: &TenantId, owner: &Email, alice: &Email) -> ResolvedConfig {
    serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "providers": [{ "id": "entra", "name": "Acme Entra", "oidc": { "issuer": "https://login.acme.test", "client_id": "acme-app" } }],
            "roles": { "helpdesk": ["devices:read"] },
            "access": [
                { "provider": "mattrax", "email": owner.as_str(), "role": "administrator" },
                { "provider": "entra", "email": alice.as_str(), "role": "helpdesk" },
            ],
        },
    }))
    .expect("configuration")
}

fn entra_identity(config: &ResolvedConfig) -> String {
    config.tenant.providers[0]
        .identity_key(Some(mttx_testkit::PUBLIC_URL))
        .expect("provider identity")
}

async fn session_through(
    server: &TestServer,
    provider: &str,
    origin: &Origin,
    email: &Email,
) -> Credential {
    let key = DpopKey::generate();
    let claims = json!({ "sub": email.as_str(), "email": email.as_str(), "email_verified": true });
    let identity = sign_in::identity_from_claims(provider, email.as_str(), &claims);
    let secret = sessions::create(
        &server.state.env(),
        &sign_in::SignIn {
            identity,
            origin: origin.clone(),
            idp_refresh_token: None,
        },
        Some(key.thumbprint()),
    )
    .await
    .expect("session");
    Credential { secret, key }
}

async fn events(server: &TestServer, tenant: &TenantId, kind: AuditKind) -> Vec<AuditEvent> {
    server
        .depot()
        .audit_list(tenant, &AuditFilter::All, None, 500)
        .await
        .expect("audit list")
        .items
        .into_iter()
        .filter(|event| event.data.kind() == kind)
        .collect()
}

fn subject(event: &AuditEvent) -> Option<&str> {
    match &event.actor {
        AuditActor::Identity { subject, .. } => Some(subject.as_str()),
        AuditActor::Device { .. } | AuditActor::System { .. } => None,
    }
}

/// A tenant with an owner, a helpdesk member who signs in through `entra`, and a
/// stranger with no entry. Returns the helpdesk member's session and the stranger's.
async fn tenant_with_sessions(server: &TestServer) -> (TenantId, Email, Credential, Credential) {
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let mallory = unique_email("mallory");
    let config = config(&tenant.id, &tenant.owner, &alice);
    server.activate_config(&tenant.id, &config).await;
    let origin = Origin::Tenant(tenant.id.clone(), "entra".to_owned());
    let provider = entra_identity(&config);
    let alice_session = session_through(server, &provider, &origin, &alice).await;
    let mallory_session = session_through(server, &provider, &origin, &mallory).await;
    (tenant.id, alice, alice_session, mallory_session)
}

#[tokio::test]
async fn a_refused_caller_is_recorded_in_the_tenant_and_an_unauthenticated_one_is_not() {
    let server = TestServer::builder().build().await;
    let (tenant, alice, alice_session, mallory_session) = tenant_with_sessions(&server).await;
    let secrets = format!("/api/v1/tenants/{tenant}/secrets");

    server
        .get_as(secrets.clone(), &alice_session)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .get_as(secrets.clone(), &mallory_session)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
    server
        .get(secrets.clone())
        .send()
        .await
        .assert_status(StatusCode::UNAUTHORIZED);

    let denied = events(&server, &tenant, AuditKind::AuthAccessDenied).await;
    assert_eq!(denied.len(), 2, "one event per authenticated refusal");
    let subjects: Vec<&str> = denied.iter().filter_map(subject).collect();
    assert!(subjects.contains(&alice.as_str()));
    for event in &denied {
        assert!(matches!(event.outcome, Outcome::Denied { .. }));
        assert!(matches!(
            &event.data,
            mttx_domain::audit::AuditData::AuthAccessDenied { permission, path }
                if permission.as_deref() == Some("secrets:read") && *path == secrets
        ));
    }
}

#[tokio::test]
async fn a_session_is_recorded_once_when_it_is_first_used_in_a_tenant() {
    let server = TestServer::builder().build().await;
    let (tenant, alice, alice_session, mallory_session) = tenant_with_sessions(&server).await;
    let devices = format!("/api/v1/tenants/{tenant}/devices");

    for _ in 0..2 {
        server
            .get_as(devices.clone(), &alice_session)
            .send()
            .await
            .assert_status(StatusCode::OK);
    }
    server
        .get_as(devices.clone(), &mallory_session)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");

    let used = events(&server, &tenant, AuditKind::AuthSessionUsed).await;
    assert_eq!(used.len(), 1, "a refused request is not a use");
    assert_eq!(subject(&used[0]), Some(alice.as_str()));
    assert!(matches!(
        &used[0].actor,
        AuditActor::Identity {
            session: Some(_),
            ..
        }
    ));
}

#[tokio::test]
async fn ending_a_tenant_session_records_its_revocation_once() {
    let server = TestServer::builder().build().await;
    let (tenant, alice, alice_session, _) = tenant_with_sessions(&server).await;

    server
        .delete_as("/api/v1/auth/session", &alice_session)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);

    let revoked = events(&server, &tenant, AuditKind::AuthSessionRevoked).await;
    assert_eq!(revoked.len(), 1);
    assert_eq!(subject(&revoked[0]), Some(alice.as_str()));
    assert!(matches!(
        &revoked[0].actor,
        AuditActor::Identity {
            credential: AuditCredential::Dpop,
            ..
        }
    ));

    server
        .delete_as("/api/v1/auth/session", &alice_session)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-revoked");
    assert_eq!(
        events(&server, &tenant, AuditKind::AuthSessionRevoked)
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn ending_a_mattrax_sign_in_is_only_traced() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let session = session_through(
        &server,
        &server.mattrax_identity(),
        &Origin::Mattrax,
        &tenant.owner,
    )
    .await;

    server
        .delete_as("/api/v1/auth/session", &session)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);

    assert!(
        events(&server, &tenant.id, AuditKind::AuthSessionRevoked)
            .await
            .is_empty()
    );
}
