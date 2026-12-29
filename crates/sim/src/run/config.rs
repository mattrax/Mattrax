//! The environment a world starts with, and the configuration and identity constants every module shares.

use std::collections::BTreeMap;

use android_dm_policy::ManagementMode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::access::people::{Actor, Role};

/// The public URL the replicas answer for. DPoP proofs name it.
pub const PUBLIC_URL: &str = "http://mattrax.test";

pub(crate) const PUBLIC_HOST: &str = "mattrax.test";

pub(crate) const TENANT_NAME: &str = "Acme";

/// Cloud Services' base URL in every world.
pub const SERVICES_URL: &str = "https://services.test";

/// Cloud Services' host.
pub const SERVICES_HOST: &str = "services.test";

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

/// The provider the people sign in through. There is no server-level
/// provider: a tenant's own OIDC provider, or the built-in `mattrax`, which
/// needs Cloud Services.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// Each tenant's own OIDC provider, `sso`, on the world's IdP. Every
    /// tenant names the same identity, so one session serves them all.
    Tenant,
    /// Mattrax SSO, the built-in `mattrax` provider on Cloud Services.
    Mattrax,
}

/// The environment a world starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldConfig {
    pub services: ServicesMode,
    pub provider: Provider,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            services: ServicesMode::Off,
            provider: Provider::Tenant,
        }
    }
}

impl WorldConfig {
    /// Most seeds keep Cloud Services off, which exercises the most flows; the
    /// rest cover a self-hosted server, Mattrax SSO and Mattrax Cloud.
    pub fn from_seed(seed: u64) -> Self {
        match crate::seams::source::splitmix(seed ^ 0x5EED_C0DE) % 8 {
            0..=3 => Self::default(),
            4 | 5 => Self {
                services: ServicesMode::SelfHosted,
                provider: Provider::Tenant,
            },
            6 => Self {
                services: ServicesMode::SelfHosted,
                provider: Provider::Mattrax,
            },
            _ => Self {
                services: ServicesMode::Cloud,
                provider: Provider::Mattrax,
            },
        }
    }
}

/// The tenants' own OIDC provider, a public client on the world's IdP.
pub(crate) fn sso_provider() -> Value {
    json!({
        "id": PROVIDER_ID,
        "name": "Acme SSO",
        "oidc": { "issuer": ISSUER, "client_id": CLIENT_ID },
    })
}

/// A configuration whose access grants `access` through the people's provider.
pub(crate) fn config_json(
    provider: Provider,
    tenant: &str,
    access: &BTreeMap<Actor, Role>,
    max_devices: Option<u32>,
    android: bool,
) -> Value {
    let id = match provider {
        Provider::Tenant => PROVIDER_ID,
        Provider::Mattrax => mttx_config_schema::MATTRAX_PROVIDER,
    };
    let entries: Vec<Value> = access
        .iter()
        .map(|(actor, role)| json!({ "provider": id, "email": actor.email(), "role": role.name() }))
        .collect();
    let mut config = json!({ "tenant": { "id": tenant, "name": TENANT_NAME, "access": entries } });
    if provider == Provider::Tenant {
        config["tenant"]["providers"] = json!([sso_provider()]);
    }
    if let Some(max_devices) = max_devices {
        config["tenant"]["max_devices"] = json!(max_devices);
    }
    if android {
        config["tenant"]["android"] =
            json!({ "enrollment": { "mode": ManagementMode::DeviceOwner.as_str() } });
    }
    config
}

/// Replicas per world. Two are enough to race approvals; a third adds a cache
/// that restarts independently.
pub const REPLICAS: usize = 3;

/// The issuer of the tenants' own OIDC provider, `sso`.
pub const ISSUER: &str = "https://sso.example.test";

/// The client ID the tenants' `sso` provider is configured with.
pub const CLIENT_ID: &str = "mattrax";

/// The ID of the tenants' own OIDC provider in every generated configuration.
pub const PROVIDER_ID: &str = "sso";

/// The domain the tenants claim.
pub(crate) const DOMAIN: &str = "example.test";

pub(crate) const RESTORE_WINDOW: i64 = 30 * 24 * 3600;

pub(crate) const SESSION_COOKIE: &str = "__Host-mattrax_session";
pub(crate) const EVIL_ORIGIN: &str = "https://evil.example";
/// The longest single clock advance: two days, past every session lifetime.
pub const MAX_ADVANCE: u64 = 2 * 24 * 3600;
