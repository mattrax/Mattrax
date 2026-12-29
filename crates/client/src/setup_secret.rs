//! Setup secrets: an operator lists a secret's SHA-256 in a server's
//! `MATTRAX_TENANT_CREATORS`, and `mttx init` presents the secret to create a
//! tenant there.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_domain::Entropy;
use sha2::{Digest as _, Sha256};

/// The environment variable `mttx init` reads a setup secret from.
pub const SETUP_SECRET_ENV: &str = "MATTRAX_SETUP_SECRET";

/// A setup secret. Its `Debug` never shows the value.
#[derive(Clone, PartialEq, Eq)]
pub struct SetupSecret(String);

impl SetupSecret {
    /// A secret someone entered, trimmed; `None` when empty.
    pub fn new(value: &str) -> Option<Self> {
        let value = value.trim();
        (!value.is_empty()).then(|| Self(value.to_owned()))
    }

    /// A new random secret: 32 bytes, base64url without padding.
    pub fn generate(entropy: &dyn Entropy) -> Self {
        let mut bytes = [0u8; 32];
        entropy.fill_bytes(&mut bytes);
        Self(URL_SAFE_NO_PAD.encode(bytes))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The `MATTRAX_TENANT_CREATORS` entry that lets this secret create tenants.
    pub fn creators_entry(&self) -> String {
        let hash: String = Sha256::digest(self.0.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("secret:{hash}")
    }
}

impl std::fmt::Debug for SetupSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SetupSecret(..)")
    }
}

#[cfg(test)]
mod tests {
    use mttx_api_backend::identity::creation::TenantCreators;

    use super::*;

    struct Seeded(u8);

    impl Entropy for Seeded {
        fn fill_bytes(&self, dst: &mut [u8]) {
            let mut counter = self.0;
            for byte in dst {
                counter = counter.wrapping_mul(31).wrapping_add(7);
                *byte = counter;
            }
        }
    }

    #[tear_pbt::test]
    fn a_generated_secret_creates_tenants_exactly_on_a_server_that_lists_its_entry(
        listed: u8,
        presented: u8,
    ) {
        let listed = SetupSecret::generate(&Seeded(listed));
        let presented = SetupSecret::generate(&Seeded(presented));
        let creators = TenantCreators::resolve(Some(&listed.creators_entry()), false)
            .unwrap_or_else(|error| unreachable!("{error}"));
        assert_eq!(
            creators.secret_matching(presented.expose()).is_some(),
            listed == presented
        );
        assert!(!format!("{presented:?}").contains(presented.expose()));
    }
}
