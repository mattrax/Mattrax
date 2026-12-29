//! The system properties, one module per owning part (plan 13). A failure
//! names its property. `World::check` runs them after every step, once the
//! step's background work has drained; the request wrapper (`World::finish`)
//! judges every response as it arrives; liveness runs once after healing.

mod access;
mod apple;
mod audit;

pub(crate) use apple::judge_unrecorded_checkin;
mod ci;
mod creators;
mod devices;
mod drafts;
mod liveness;
mod quiet;
mod saml;
mod services;
mod sessions;
pub(crate) mod stored;

pub(crate) use services::AllowanceCheck;

use crate::base::failure::Failure;
use crate::world::World;

impl World {
    /// The properties checked after every step. They read the world through the
    /// same request path as any client, so the answers are the server's.
    pub async fn check(&mut self) -> Result<(), Failure> {
        let unknown = self.shared.net.take_unknown();
        if !unknown.is_empty() {
            return Err(Failure::new(
                "known-hosts",
                format!("the server called hosts the world doesn't have: {unknown:?}"),
            ));
        }
        self.load_refresh_claims().await?;
        self.check_sessions().await?;
        self.check_ci().await?;
        self.check_saml().await?;
        self.check_core().await?;
        self.check_committed_objects().await?;
        self.check_drafts().await?;
        self.check_creators().await?;
        self.check_services().await?;
        self.check_devices(self.steps % self.replicas.len()).await?;
        self.check_audit().await?;
        self.check_access().await?;
        self.check_signed_out().await
    }
}
