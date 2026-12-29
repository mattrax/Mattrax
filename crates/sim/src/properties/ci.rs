//! No cross-kind identity (03): token providers and CI callers.

use crate::base::failure::{Auth, Failure, expect_denied};
use crate::base::people::Role;
use crate::ci::active_grants;
use crate::state::grants::{CiIssuer, CiSubject, Permission};
use crate::world::World;
use http::Method;

impl World {
    /// Properties after every step: the unknown issuer is never fetched, and a
    /// person's session never holds a role a token provider entry grants to a
    /// token whose subject is their email.
    pub(crate) async fn check_ci(&mut self) -> Result<(), Failure> {
        let fetched = self.ci.fetches(CiIssuer::Unknown);
        if fetched > 0 {
            return Err(Failure::new(
                "no-cross-kind-identity",
                format!("the server fetched an issuer no tenant names {fetched} times"),
            ));
        }
        let replica = self.env.steps % self.env.replicas.len();
        for tenant in 0..self.env.tenants.len() {
            for grant in active_grants(&self.env.tenants, tenant) {
                let CiSubject::Person(actor) = grant.subject else {
                    continue;
                };
                if !grant
                    .role
                    .permissions()
                    .contains(&Permission::DeploymentsRead)
                    || self.role_of(actor, tenant) == Some(Role::Administrator)
                {
                    continue;
                }
                let Some(credential) = self.first_credential(actor) else {
                    continue;
                };
                let reply = self
                    .call(
                        replica,
                        Method::GET,
                        &format!(
                            "/api/v1/tenants/{}/deployments",
                            self.env.tenants[tenant].id
                        ),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                if reply.status == 404 && self.tenant_deleted(tenant).await? {
                    continue;
                }
                expect_denied(&reply, "no-cross-kind-identity")?;
                self.env.coverage.insert("ci-session-not-token");
            }
        }
        Ok(())
    }
}
