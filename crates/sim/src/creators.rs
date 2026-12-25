//! Who may create tenants (`MATTRAX_TENANT_CREATORS`), and the creation grants
//! `POST /tenants` carries. The operator's creator key signs key grants as
//! `mttx init` does; a rogue key no server trusts signs grants that must be
//! refused. Cloud Services' grants come from the services fake.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_api_backend::creation::key_id;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::actions::Actor;
use crate::world::ServicesMode;

/// A key grant's lifetime, as `mttx` signs it.
const KEY_GRANT_LIFETIME: i64 = 300;

/// Which grant a creation carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Creator {
    /// A key grant signed by the operator's creator key.
    #[default]
    Key,
    /// A services grant Cloud Services issues to the actor's Mattrax account.
    Services,
    /// A key grant signed by a key the server doesn't trust.
    RogueKey,
    /// A key grant signed by the operator's key that has expired.
    ExpiredKey,
}

impl Creator {
    /// Whether this is the operator's key, which a trace leaves unsaid.
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde passes fields by reference"
    )]
    pub(crate) fn is_key(&self) -> bool {
        *self == Self::Key
    }
}

/// Who a tenant's creation recorded as its creator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreatedBy {
    /// The operator's creator key.
    Key,
    /// The actor's Mattrax account.
    Account(Actor),
}

/// A P-256 creator key.
pub(crate) struct CreatorKey {
    key: p256::ecdsa::SigningKey,
}

impl CreatorKey {
    fn from_byte(byte: u8) -> Self {
        Self {
            key: p256::ecdsa::SigningKey::from_slice(&[byte; 32])
                .unwrap_or_else(|_| unreachable!("a repeated small byte is a valid P-256 scalar")),
        }
    }

    /// The operator's key, which the world's server trusts when it allows keys.
    pub(crate) fn operator() -> Self {
        Self::from_byte(0x21)
    }

    /// A key no server in the world trusts.
    pub(crate) fn rogue() -> Self {
        Self::from_byte(0x37)
    }

    fn sec1(&self) -> Vec<u8> {
        self.key
            .verifying_key()
            .to_sec1_point(false)
            .as_bytes()
            .to_vec()
    }

    /// The key ID the server records as the creator's subject.
    pub(crate) fn id(&self) -> String {
        key_id(&self.sec1())
    }

    /// This key's `MATTRAX_TENANT_CREATORS` entry.
    pub(crate) fn creators_value(&self) -> String {
        format!("p256:{}", URL_SAFE_NO_PAD.encode(self.sec1()))
    }

    /// A key grant for `tenant` on the server at `audience`, issued at `now`,
    /// or one that expired a minute ago.
    pub(crate) fn grant(&self, audience: &str, tenant: &str, now: i64, expired: bool) -> String {
        let issued = if expired {
            now - KEY_GRANT_LIFETIME - 60
        } else {
            now
        };
        mttx_testkit::sign_es256(
            &self.key,
            &json!({ "alg": "ES256", "typ": mttx_testkit::GRANT_TYPE, "kid": self.id() }),
            &json!({
                "iss": format!("key:{}", self.id()),
                "aud": audience,
                "tenant_id": tenant,
                "iat": issued,
                "exp": issued + KEY_GRANT_LIFETIME,
            }),
        )
    }
}

/// Whether a world's server trusts the operator's key.
pub(crate) fn trusts_key(services: ServicesMode) -> bool {
    services != ServicesMode::Cloud
}

/// Whether a world's server lets Cloud Services grant creation at all.
pub(crate) fn trusts_services(services: ServicesMode) -> bool {
    services != ServicesMode::Off
}

/// `MATTRAX_TENANT_CREATORS` for a world's replica. The setting is never unset: Mattrax Cloud
/// names `services` with Cloud Services on and `none` with it off; a self-hosted server
/// names the operator's key, and with Cloud Services on, the Mattrax account Alice.
pub(crate) fn creators_setting(services: ServicesMode, replica_services: bool) -> String {
    let key = CreatorKey::operator().creators_value();
    match (services, replica_services) {
        (ServicesMode::Off, _) | (ServicesMode::SelfHosted, false) => key,
        (ServicesMode::SelfHosted, true) => {
            format!("{key},mattrax:email={}", Actor::Alice.email())
        }
        (ServicesMode::Cloud, true) => "services".to_owned(),
        (ServicesMode::Cloud, false) => "none".to_owned(),
    }
}
