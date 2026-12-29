//! The system properties, one module per owning part (plan 13). A failure
//! names its property. `World::check` runs them after every step, once the
//! step's background work has drained; the request wrapper (`World::finish`)
//! judges every response as it arrives; liveness runs once after healing.

pub(crate) mod access;

pub(crate) mod ci;
pub(crate) mod creators;
pub(crate) mod devices;
pub(crate) mod drafts;
pub(crate) mod liveness;
pub(crate) mod quiet;
pub(crate) mod saml;
pub(crate) mod services;
pub(crate) mod sessions;
pub(crate) mod stored;

use crate::base::failure::Failure;
use crate::world::World;

impl World {
    /// The properties checked after every step. They read the world through the
    /// same request path as any client, so the answers are the server's.
    pub async fn check(&mut self) -> Result<(), Failure> {
        let unknown = self.env.net().take_unknown();
        if !unknown.is_empty() {
            return Err(Failure::new(
                "known-hosts",
                format!("the server called hosts the world doesn't have: {unknown:?}"),
            ));
        }
        self.env.load_refresh_claims().await?;
        sessions::check_sessions(&mut self.env, &mut self.services).await?;
        ci::check_ci(&mut self.env, &mut self.services, &mut self.ci).await?;
        saml::check_saml(&mut self.env, &mut self.services, &mut self.saml).await?;
        stored::check_core(&mut self.env).await?;
        drafts::check_committed_objects(&self.env).await?;
        drafts::check_drafts(&mut self.env, &mut self.services).await?;
        creators::check_creators(&self.env).await?;
        self.services.check_services(&mut self.env).await?;
        let replica = self.env.steps() % self.env.replica_count();
        devices::check_devices(&mut self.env, &mut self.services, &mut self.apple, replica).await?;
        self.audit.check_audit(&mut self.env).await?;
        access::check_access(&mut self.env, &mut self.services).await?;
        sessions::check_signed_out(&self.env, &self.services).await
    }
}
