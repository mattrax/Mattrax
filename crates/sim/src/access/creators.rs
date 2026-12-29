//! Who may create tenants (`MATTRAX_TENANT_CREATORS`), and what `POST /tenants`
//! carries to prove it: the operator's setup secret as `mttx init` presents
//! it, a wrong secret the server must refuse, or a Cloud Services grant from
//! the services fake.

use mttx_api_backend::identity::creation::SecretHash;
use serde::{Deserialize, Serialize};

use crate::access::people::Actor;

/// How a world's server uses Cloud Services, chosen from the seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServicesMode {
    /// `MATTRAX_SERVICES=off`.
    Off,
    /// A self-hosted server connected to Cloud Services.
    SelfHosted,
    /// Mattrax Cloud: Cloud Services lists the server's key as hosted.
    Cloud,
}

/// The operator's setup secret.
pub(crate) const OPERATOR_SECRET: &str = "sim-operator-setup-secret";

/// A setup secret no server in the world lists.
pub(crate) const WRONG_SECRET: &str = "sim-wrong-setup-secret";

/// What a creation carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Creator {
    /// The operator's setup secret.
    #[default]
    Secret,
    /// A services grant Cloud Services issues to the actor's Mattrax account.
    Services,
    /// A setup secret the server doesn't list.
    WrongSecret,
}

impl Creator {
    /// Whether this is the operator's secret, which a trace leaves unsaid.
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde passes fields by reference"
    )]
    pub(crate) fn is_secret(&self) -> bool {
        *self == Self::Secret
    }
}

/// The subject the server records for the operator's setup secret: its hash.
pub(crate) fn operator_subject() -> String {
    SecretHash::of(OPERATOR_SECRET).to_hex()
}

/// Whether a world's server lists the operator's setup secret.
pub(crate) fn trusts_secret(services: ServicesMode) -> bool {
    services != ServicesMode::Cloud
}

/// Whether a world's server lets Cloud Services grant creation at all.
pub(crate) fn trusts_services(services: ServicesMode) -> bool {
    services != ServicesMode::Off
}

/// `MATTRAX_TENANT_CREATORS` for a world's replica. The setting is never unset: Mattrax Cloud
/// names `services` with Cloud Services on and `none` with it off; a self-hosted server
/// names the operator's setup secret, and with Cloud Services on, the Mattrax account Alice.
pub(crate) fn creators_setting(services: ServicesMode, replica_services: bool) -> String {
    let key = format!("secret:{}", operator_subject());
    match (services, replica_services) {
        (ServicesMode::Off, _) | (ServicesMode::SelfHosted, false) => key,
        (ServicesMode::SelfHosted, true) => {
            format!("{key},mattrax:email={}", Actor::Alice.email())
        }
        (ServicesMode::Cloud, true) => "services".to_owned(),
        (ServicesMode::Cloud, false) => "none".to_owned(),
    }
}
