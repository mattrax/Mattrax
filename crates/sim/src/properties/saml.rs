//! SAML sign-in (02): single-use assertions and session lifetime.

use crate::base::failure::Failure;
use crate::saml::Expected;
use crate::state::grants::SamlAge;
use crate::world::{SESSION_COOKIE, World};
use http::Method;
use serde_json::Value;
use std::collections::BTreeSet;

impl World {
    /// Probes every SAML session the model holds: each tenant's deployments,
    /// and the tenant list, against the active configurations. Only the SAML
    /// provider's entries count, in tenants declaring the same identity, each
    /// within its own `max_session_age`.
    pub(crate) async fn check_saml(&mut self) -> Result<(), Failure> {
        if !self.saml.has_sessions() {
            return Ok(());
        }
        let replica = self.env.steps() % self.env.replica_count();
        let mut deleted = Vec::new();
        for tenant in 0..self.env.tenant_count() {
            deleted.push(self.env.tenant_deleted(tenant).await?);
        }
        let sessions = self.saml.sessions();
        let mut ended = Vec::new();
        for (position, session) in sessions.iter().enumerate() {
            let cookie = [("cookie", format!("{SESSION_COOKIE}={}", session.secret))];
            let mut listed_expected = BTreeSet::new();
            let mut alive = false;
            for tenant in 0..self.env.tenant_count() {
                let expected = self
                    .saml
                    .saml_expected(&mut self.env, session, tenant, &deleted);
                let id = self.env.tenant(tenant).id.clone();
                let reply = self
                    .env
                    .browser(
                        &self.services.fake,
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
                            self.env.now_unix() - session.signed_in_at,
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
                            self.env.cover("saml-session-allowed");
                        }
                        if tenant != session.origin {
                            self.env.cover("saml-session-other-tenant");
                        }
                    }
                    Expected::Expired => {
                        self.env.cover("saml-session-expired");
                    }
                    Expected::NotFound => {}
                }
            }
            let list = self
                .env
                .browser(
                    &self.services.fake,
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
                self.env.cover("saml-tenant-list");
            } else if self.env.now_unix() - session.signed_in_at > SamlAge::Day.seconds() {
                ended.push(position);
            }
        }
        for position in ended.into_iter().rev() {
            self.saml.forget_session(position);
        }
        Ok(())
    }
}
