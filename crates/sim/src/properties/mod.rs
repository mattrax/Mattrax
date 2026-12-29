//! The system properties, one module per owning part (plan 13). A failure
//! names its property. `World::check` runs them after every step, once the
//! step's background work has drained; the request wrapper (`World::finish`)
//! judges every response as it arrives; liveness runs once after healing.

use crate::apple::AppleWorld;
use crate::audit::AuditLedger;
use crate::ci::CiWorld;
use crate::env::Env;
use crate::failure::Failure;
use crate::saml::SamlWorld;
use crate::services::ServicesWorld;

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

/// Runs every property, in the order the world checks them after a step.
pub(crate) async fn check_all(
    env: &mut Env,
    services: &mut ServicesWorld,
    apple: &mut AppleWorld,
    ci: &mut CiWorld,
    saml: &mut SamlWorld,
    audit: &mut AuditLedger,
) -> Result<(), Failure> {
    let unknown = env.net().take_unknown();
    if !unknown.is_empty() {
        return Err(Failure::new(
            "known-hosts",
            format!("the server called hosts the world doesn't have: {unknown:?}"),
        ));
    }
    env.load_refresh_claims().await?;
    sessions::check_sessions(env, services).await?;
    ci::check_ci(env, services, ci).await?;
    saml::check_saml(env, services, saml).await?;
    stored::check_core(env).await?;
    drafts::check_committed_objects(env).await?;
    drafts::check_drafts(env, services).await?;
    creators::check_creators(env).await?;
    services.check_services(env).await?;
    let replica = env.steps() % env.replica_count();
    devices::check_devices(env, services, apple, replica).await?;
    audit.check_audit(env).await?;
    access::check_access(env, services).await?;
    sessions::check_signed_out(env, services).await
}
