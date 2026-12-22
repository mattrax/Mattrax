//! Server management key for Android application-layer encryption.
//!
//! The key is a P-256 ECDH key pair generated once under a depot lease. The
//! private key is encrypted with the server master key and stored in depot
//! state; the public key is published in discovery and enrollment responses.

use std::sync::Arc;
use std::time::Duration;

use android_dm_protocol::envelope;
use base64::Engine as _;
use mttx_depot::{Depot, PkiStateRecord};
use mttx_domain::{Clock, Entropy, EntropyRng, Timestamp};
use p256::SecretKey;
use serde::{Deserialize, Serialize};

use crate::crypto::SecretCrypto;
use crate::lease;

const CURRENT_KEY: &str = "android:management-key:current";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagementKeyInfo {
    pub key_id: String,
    pub public_key_spki_b64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredKey {
    key_id: String,
    public_key_spki_b64: String,
    private_key_encrypted: String,
    created_at: Timestamp,
}

impl StoredKey {
    fn info(&self) -> ManagementKeyInfo {
        ManagementKeyInfo {
            key_id: self.key_id.clone(),
            public_key_spki_b64: self.public_key_spki_b64.clone(),
        }
    }
}

#[derive(Clone)]
pub struct ManagementKey {
    depot: Arc<dyn Depot>,
    crypto: SecretCrypto,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
}

fn key_state_key(key_id: &str) -> String {
    format!("android:management-key:{key_id}")
}

impl ManagementKey {
    pub fn new(
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
    ) -> Self {
        Self {
            depot,
            crypto,
            clock,
            entropy,
        }
    }

    async fn state_get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self
            .depot
            .pki_state_get(key)
            .await
            .map_err(|error| error.to_string())?
            .map(|record: PkiStateRecord| record.value))
    }

    async fn state_put(&self, key: &str, value: &str) -> Result<(), String> {
        self.depot
            .pki_state_put(key, value, self.clock.now())
            .await
            .map_err(|error| error.to_string())
    }

    async fn load_stored(&self, key: &str) -> Result<Option<StoredKey>, String> {
        match self.state_get(key).await? {
            Some(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|error| format!("invalid management key state: {error}")),
            None => Ok(None),
        }
    }

    async fn current(&self) -> Result<Option<StoredKey>, String> {
        let Some(key_id) = self.state_get(CURRENT_KEY).await? else {
            return Ok(None);
        };
        self.load_stored(&key_state_key(key_id.trim())).await
    }

    async fn ensure_stored(&self) -> Result<StoredKey, String> {
        if let Some(state) = self.current().await? {
            return Ok(state);
        }
        let acquired = lease::try_acquire(
            self.depot.as_ref(),
            self.clock.as_ref(),
            self.entropy.as_ref(),
            "mk",
            "android:management-key",
            60,
        )
        .await
        .map_err(|error| error.to_string())?;
        if !acquired {
            return lease::poll_until(Duration::from_secs(60), || self.current())
                .await?
                .ok_or_else(|| {
                    "timed out waiting for another replica to generate the management key"
                        .to_owned()
                });
        }
        if let Some(state) = self.current().await? {
            return Ok(state);
        }
        let key_id = format!(
            "mk_{}",
            mttx_domain::new_ulid(self.clock.as_ref(), self.entropy.as_ref())
        );
        let (key_id, public_key_spki_b64, private_der) =
            envelope::generate_server_key(&mut EntropyRng::new(self.entropy.as_ref()), &key_id)
                .map_err(|error| error.to_string())?;
        let purpose = format!("mattrax android management key {key_id}");
        let private_key_encrypted = self
            .crypto
            .encrypt_bytes(&purpose, &private_der)
            .map_err(|error| error.to_string())?;
        let stored = StoredKey {
            key_id: key_id.clone(),
            public_key_spki_b64,
            private_key_encrypted,
            created_at: self.clock.now(),
        };
        let text = serde_json::to_string(&stored)
            .map_err(|error| format!("could not encode management key state: {error}"))?;
        self.state_put(&key_state_key(&key_id), &text).await?;
        self.state_put(CURRENT_KEY, &key_id).await?;
        Ok(stored)
    }

    /// The current server management key public info.
    pub async fn info(&self) -> Result<ManagementKeyInfo, String> {
        Ok(self.ensure_stored().await?.info())
    }

    /// Load a private key by its key id. Old keys remain usable if present.
    pub async fn secret(&self, key_id: &str) -> Result<SecretKey, String> {
        let stored = self
            .load_stored(&key_state_key(key_id))
            .await?
            .ok_or_else(|| format!("unknown management key '{key_id}'"))?;
        let purpose = format!("mattrax android management key {}", stored.key_id);
        let der = self
            .crypto
            .decrypt_bytes(&purpose, &stored.private_key_encrypted)
            .map_err(|error| error.to_string())?;
        envelope::decode_server_private_key(&der).map_err(|error| error.to_string())
    }

    pub async fn public_key_spki_b64(&self, key_id: &str) -> Result<Option<String>, String> {
        Ok(self
            .load_stored(&key_state_key(key_id))
            .await?
            .map(|state| state.public_key_spki_b64))
    }
}

/// Base64url SHA-256 pin of a server management public key.
pub fn pin(public_key_spki_b64: &str) -> Result<String, String> {
    let der = base64::engine::general_purpose::STANDARD
        .decode(public_key_spki_b64)
        .map_err(|error| format!("invalid management public key: {error}"))?;
    Ok(envelope::spki_pin(&der))
}
