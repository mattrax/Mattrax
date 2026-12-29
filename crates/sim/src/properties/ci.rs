//! No cross-kind identity (03): token providers and CI callers.

use crate::access::Role;
use crate::access::{CiIssuer, CiSubject, Permission};
use crate::domains::ci::CiWorld;
use crate::domains::services::ServicesWorld;
use crate::reply::{Auth, Failure, expect_denied};
use crate::state::Env;
use http::Method;

/// Properties after every step: the unknown issuer is never fetched, and a
/// person's session never holds a role a token provider entry grants to a
/// token whose subject is their email.
pub(crate) async fn check_ci(
    env: &mut Env,
    services: &mut ServicesWorld,
    ci: &mut CiWorld,
) -> Result<(), Failure> {
    let fetched = ci.fetches(CiIssuer::Unknown);
    if fetched > 0 {
        return Err(Failure::new(
            "no-cross-kind-identity",
            format!("the server fetched an issuer no tenant names {fetched} times"),
        ));
    }
    let replica = env.schedule.steps() % env.replicas.count();
    for tenant in 0..env.tenants.count() {
        for grant in crate::domains::ci::ci_grants(env, tenant) {
            let CiSubject::Person(actor) = grant.subject else {
                continue;
            };
            if !grant
                .role
                .permissions()
                .contains(&Permission::DeploymentsRead)
                || env.role_of(actor, tenant) == Some(Role::Administrator)
            {
                continue;
            }
            let Some(credential) = env.credentials(actor).into_iter().next() else {
                continue;
            };
            let reply = env
                .requests()
                .call(
                    &services.fake_handle(),
                    replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{}/deployments", env.tenants.at(tenant).id),
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            if reply.status == 404
                && env
                    .shared
                    .tenant_deleted(&env.tenants.at(tenant).id)
                    .await?
            {
                continue;
            }
            expect_denied(&reply, "no-cross-kind-identity")?;
            env.observe.cover("ci-session-not-token");
        }
    }
    Ok(())
}
