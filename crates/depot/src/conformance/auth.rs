//! Conformance tests for sessions and the tenant access index.

use super::*;
use crate::SessionClaimsUpdate;

pub async fn run(depot: &dyn Depot) {
    session_is_found_only_by_its_own_secret(depot).await;
    session_claims_refresh_is_compare_and_swap(depot).await;
    revoked_sessions_do_not_refresh_and_revoke_is_idempotent(depot).await;
    session_purge_removes_revoked_and_stale_sessions(depot).await;
    tenant_grants_lookup_returns_exactly_the_matching_tenants(depot).await;
    tenant_grants_are_replaced_on_activation(depot).await;
}

fn new_session(secret: [u8; 32], subject: &str, checked_at: Timestamp) -> NewSession {
    NewSession {
        id: new_id::<SessionId>(),
        secret_sha256: secret,
        jkt: None,
        provider: "oidc:https://idp.example.test#client".to_owned(),
        origin: "mattrax".to_owned(),
        subject: subject.to_owned(),
        email: Some(email(subject)),
        claims: "{}".to_owned(),
        claims_checked_at: checked_at,
        idp_refresh_token: None,
        created_at: checked_at,
    }
}

async fn create(depot: &dyn Depot, session: NewSession) -> SessionId {
    let id = session.id.clone();
    ok(depot.session_create(session).await);
    id
}

async fn session_is_found_only_by_its_own_secret(depot: &dyn Depot) {
    let now = test_now();
    let secret = unique_bytes();
    let other = unique_bytes();
    let id = create(depot, new_session(secret, "finder", now)).await;

    let found = some(
        ok(depot.session_by_secret(&secret).await),
        "session by secret",
    );
    assert_eq!(found.id, id);
    assert_eq!(found.subject, "finder");
    assert_eq!(ok(depot.session_by_secret(&other).await), None);
}

async fn session_claims_refresh_is_compare_and_swap(depot: &dyn Depot) {
    let now = test_now();
    let id = create(depot, new_session(unique_bytes(), "refresh", now)).await;
    let update = |at: Timestamp| SessionClaimsUpdate {
        claims: "{\"refreshed\":true}".to_owned(),
        email: Email::parse("refreshed@example.test").ok(),
        claims_checked_at: at,
        idp_refresh_token: Some(vec![1, 2, 3]),
    };

    let later = now.add_minutes(5);
    assert!(ok(depot
        .session_refresh_claims(&id, now, update(later))
        .await));
    // A second refresh that read the old checkpoint loses the race.
    assert!(!ok(depot
        .session_refresh_claims(&id, now, update(later.add_minutes(5)))
        .await));

    let stored = some(ok(depot.session_get(&id).await), "session");
    assert_eq!(stored.claims_checked_at, later);
    assert_eq!(stored.claims, "{\"refreshed\":true}");
    assert_eq!(
        stored.email.as_ref().map(Email::as_str),
        Some("refreshed@example.test")
    );
    assert_eq!(stored.idp_refresh_token, Some(vec![1, 2, 3]));
}

async fn revoked_sessions_do_not_refresh_and_revoke_is_idempotent(depot: &dyn Depot) {
    let now = test_now();
    let id = create(depot, new_session(unique_bytes(), "revoked", now)).await;
    assert!(ok(depot.session_revoke(&id, now).await));
    assert!(!ok(depot.session_revoke(&id, now).await));
    let update = SessionClaimsUpdate {
        claims: "{}".to_owned(),
        email: None,
        claims_checked_at: now.add_minutes(1),
        idp_refresh_token: None,
    };
    assert!(!ok(depot.session_refresh_claims(&id, now, update).await));
    let stored = some(ok(depot.session_get(&id).await), "session");
    assert_eq!(stored.revoked_at, Some(now));
}

async fn session_purge_removes_revoked_and_stale_sessions(depot: &dyn Depot) {
    let now = test_now();
    let fresh = create(
        depot,
        new_session(unique_bytes(), "fresh-purge", now.add_days(10)),
    )
    .await;
    let stale = create(depot, new_session(unique_bytes(), "stale-purge", now)).await;
    let revoked = create(
        depot,
        new_session(unique_bytes(), "revoked-purge", now.add_days(10)),
    )
    .await;
    ok(depot.session_revoke(&revoked, now.add_days(10)).await);

    let purged = ok(depot.session_purge(now.add_days(1)).await);
    assert!(purged >= 2, "purged {purged} sessions");
    assert!(ok(depot.session_get(&fresh).await).is_some());
    assert_eq!(ok(depot.session_get(&stale).await), None);
    assert_eq!(ok(depot.session_get(&revoked).await), None);
}

async fn tenant_grants_lookup_returns_exactly_the_matching_tenants(depot: &dyn Depot) {
    let owner = email("grants-owner");
    let first = new_id::<TenantId>();
    let second = new_id::<TenantId>();
    let shared = unique_bytes();
    let only_second = unique_bytes();
    create_tenant(depot, &first, "Grants first", &owner, &[shared]).await;
    create_tenant(
        depot,
        &second,
        "Grants second",
        &owner,
        &[shared, only_second],
    )
    .await;

    let mut both = ok(depot.tenant_grants_lookup(&[shared]).await);
    both.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let mut expected = vec![first.clone(), second.clone()];
    expected.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    assert_eq!(both, expected);
    assert_eq!(
        ok(depot.tenant_grants_lookup(&[only_second]).await),
        vec![second]
    );
    assert_eq!(
        ok(depot.tenant_grants_lookup(&[unique_bytes()]).await),
        Vec::<TenantId>::new()
    );
}

async fn tenant_grants_are_replaced_on_activation(depot: &dyn Depot) {
    let owner = email("grants-replace-owner");
    let tenant = new_id::<TenantId>();
    let old = unique_bytes();
    let new = unique_bytes();
    create_tenant(depot, &tenant, "Grants replace", &owner, &[old]).await;
    assert_eq!(
        ok(depot.tenant_grants_lookup(&[old]).await),
        vec![tenant.clone()]
    );
    let created = match ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                config: sha("grants-replace-config"),
                message: None,
                secrets: Vec::new(),
                files: Vec::new(),
                warnings: Vec::new(),
            },
            &actor_for(owner.clone()),
        )
        .await)
    {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected create outcome: {other:?}"),
    };
    ok(depot
        .deployment_approve(
            &tenant,
            created.version,
            &actor_for(owner),
            ActivationPlan {
                force: false,
                grants: vec![new],
                domain: None,
                management_host: None,
                warnings: Vec::new(),
            },
        )
        .await);
    assert_eq!(
        ok(depot.tenant_grants_lookup(&[old]).await),
        Vec::<TenantId>::new()
    );
    assert_eq!(ok(depot.tenant_grants_lookup(&[new]).await), vec![tenant]);
}
