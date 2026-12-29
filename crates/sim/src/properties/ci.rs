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
        let replica = self.env.steps() % self.env.replica_count();
        for tenant in 0..self.env.tenant_count() {
            for grant in active_grants(self.env.tenant_slice(), tenant) {
                let CiSubject::Person(actor) = grant.subject else {
                    continue;
                };
                if !grant
                    .role
                    .permissions()
                    .contains(&Permission::DeploymentsRead)
                    || self.env.role_of(actor, tenant) == Some(Role::Administrator)
                {
                    continue;
                }
                let Some(credential) = self.env.first_credential(actor) else {
                    continue;
                };
                let reply = self
                    .env
                    .call(
                        &self.services.fake,
                        replica,
                        Method::GET,
                        &format!("/api/v1/tenants/{}/deployments", self.env.tenant(tenant).id),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                if reply.status == 404 && self.env.tenant_deleted(tenant).await? {
                    continue;
                }
                expect_denied(&reply, "no-cross-kind-identity")?;
                self.env.cover("ci-session-not-token");
            }
        }
        Ok(())
    }
}
