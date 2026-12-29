//! SAML sign-in (02): single-use assertions and session lifetime.

use crate::access::SamlAge;
use crate::domains::saml::Expected;
use crate::domains::saml::SamlWorld;
use crate::domains::services::ServicesWorld;
use crate::reply::Failure;
use crate::run::config::SESSION_COOKIE;
use crate::state::Env;
use http::Method;
use serde_json::Value;
use std::collections::BTreeSet;

/// Probes every SAML session the model holds: each tenant's deployments,
/// and the tenant list, against the active configurations. Only the SAML
/// provider's entries count, in tenants declaring the same identity, each
/// within its own `max_session_age`.
pub(crate) async fn check_saml(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
) -> Result<(), Failure> {
    if !saml.has_sessions() {
        return Ok(());
    }
    let replica = env.schedule.steps() % env.replicas.count();
    let mut deleted = Vec::new();
    for tenant in 0..env.tenants.count() {
        deleted.push(
            env.shared
                .tenant_deleted(&env.tenants.at(tenant).id)
                .await?,
        );
    }
    let sessions = saml.sessions();
    let mut ended = Vec::new();
    for (position, session) in sessions.iter().enumerate() {
        let cookie = [("cookie", format!("{SESSION_COOKIE}={}", session.secret))];
        let mut listed_expected = BTreeSet::new();
        let mut alive = false;
        for tenant in 0..env.tenants.count() {
            let expected = saml.saml_expected(env, session, tenant, &deleted);
            let id = env.tenants.at(tenant).id.clone();
            let reply = env
                .requests()
                .browser(
                    &services.fake_handle(),
                    replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{id}/deployments"),
                    &cookie,
                    None,
                )
                .await?;
            if !expected.matches(&reply) {
                return Err(Failure::new(
                    "effective-access",
                    format!(
                        "a SAML session of {:?} (origin {}, key {}, {}s old) got {} {} from tenant {tenant}, expected {expected:?}",
                        session.actor,
                        session.origin,
                        session.key,
                        env.shared.now_unix() - session.signed_in_at,
                        reply.status,
                        reply.body
                    ),
                ));
            }
            match expected {
                Expected::Allowed | Expected::Insufficient | Expected::NoAccess => {
                    alive = true;
                    if expected != Expected::NoAccess {
                        listed_expected.insert(id.to_string());
                    }
                    if expected == Expected::Allowed {
                        env.observe.cover("saml-session-allowed");
                    }
                    if tenant != session.origin {
                        env.observe.cover("saml-session-other-tenant");
                    }
                }
                Expected::Expired => {
                    env.observe.cover("saml-session-expired");
                }
                Expected::NotFound => {}
            }
        }
        let list = env
            .requests()
            .browser(
                &services.fake_handle(),
                replica,
                Method::GET,
                "/api/v1/tenants",
                &cookie,
                None,
            )
            .await?;
        if alive {
            let listed: BTreeSet<String> = list
                .body
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|item| item.pointer("/id").and_then(Value::as_str))
                .map(str::to_owned)
                .collect();
            if list.status != 200 || listed != listed_expected {
                return Err(Failure::new(
                    "tenant-list",
                    format!(
                        "a SAML session of {:?} lists {} {listed:?}, the active configurations grant {listed_expected:?}",
                        session.actor, list.status
                    ),
                ));
            }
            env.observe.cover("saml-tenant-list");
        } else if env.shared.now_unix() - session.signed_in_at > SamlAge::Day.seconds() {
            ended.push(position);
        }
    }
    for position in ended.into_iter().rev() {
        saml.forget_session(position);
    }
    Ok(())
}
