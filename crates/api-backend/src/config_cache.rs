//! In-memory cache of resolved tenant configurations with their secrets decrypted.
//!
//! Entries are keyed by `(tenant, config sha)`. Configurations are content-addressed and
//! immutable, so an entry never goes stale; the caller still reads the deployment's
//! `config_sha` from the depot, which picks the key.

use std::collections::BTreeMap;
use std::sync::Arc;

use mttx_config_schema::ResolvedConfig;
use mttx_domain::{DeploymentVersion, SecretRef, Sha256, TenantId};
use tokio::sync::Mutex;

use crate::deployment_secrets::load_secret_map;
use crate::state::{ApiState, config_key};

const CAPACITY: usize = 256;

/// A resolved configuration and the decrypted secrets it references.
pub struct CachedConfig {
    pub config: ResolvedConfig,
    pub secrets: BTreeMap<SecretRef, String>,
}

/// A bounded least-recently-used cache of resolved configurations.
pub struct ConfigCache {
    entries: Mutex<Lru<(TenantId, Sha256), Arc<CachedConfig>>>,
}

impl ConfigCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(Lru::new(CAPACITY)),
        }
    }

    /// The resolved configuration of `version`, loaded from storage and decrypted on a
    /// miss. `None` when the deployment or its stored configuration does not exist.
    pub async fn resolved(
        &self,
        state: &ApiState,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Arc<CachedConfig>>, String> {
        let Some(sha) = state
            .depot
            .deployment_config(tenant, version)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let key = (tenant.clone(), sha);
        let cached = self.entries.lock().await.get(&key);
        if let Some(entry) = cached {
            return Ok(Some(entry));
        }
        let bytes = state
            .storage
            .get(&config_key(tenant, &key.1))
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| {
                format!("the stored configuration of deployment {version} is missing")
            })?;
        let config = serde_json::from_slice(&bytes)
            .map_err(|error| format!("stored config is invalid JSON: {error}"))?;
        let secrets = load_secret_map(state, tenant, version).await?;
        let entry = Arc::new(CachedConfig { config, secrets });
        self.entries.lock().await.insert(key, Arc::clone(&entry));
        Ok(Some(entry))
    }
}

impl Default for ConfigCache {
    fn default() -> Self {
        Self::new()
    }
}

struct Lru<K, V> {
    capacity: usize,
    clock: u64,
    entries: BTreeMap<K, (u64, V)>,
    order: BTreeMap<u64, K>,
}

impl<K: Ord + Clone, V: Clone> Lru<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            clock: 0,
            entries: BTreeMap::new(),
            order: BTreeMap::new(),
        }
    }

    fn get(&mut self, key: &K) -> Option<V> {
        let (used, value) = self.entries.get_mut(key)?;
        self.order.remove(used);
        self.clock += 1;
        *used = self.clock;
        self.order.insert(self.clock, key.clone());
        Some(value.clone())
    }

    fn insert(&mut self, key: K, value: V) {
        if let Some((used, _)) = self.entries.remove(&key) {
            self.order.remove(&used);
        }
        if self.entries.len() >= self.capacity
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.entries.remove(&oldest);
        }
        self.clock += 1;
        self.order.insert(self.clock, key.clone());
        self.entries.insert(key, (self.clock, value));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::Lru;

    #[test]
    fn lru_tracks_recency_within_capacity() {
        const CAPACITY: usize = 4;
        let mut lru = Lru::new(CAPACITY);
        let mut model: Vec<u8> = Vec::new();
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for step in 0..2_000_u32 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let key = u8::try_from(seed % 9).unwrap_or_default();
            if seed.is_multiple_of(3) {
                let value = Arc::new(step);
                lru.insert(key, Arc::clone(&value));
                model.retain(|k| *k != key);
                if model.len() == CAPACITY {
                    model.remove(0);
                }
                model.push(key);
                let got = lru.get(&key).expect("a key just inserted is present");
                assert!(Arc::ptr_eq(&got, &value));
                model.retain(|k| *k != key);
                model.push(key);
            } else {
                let expected = model.contains(&key);
                assert_eq!(lru.get(&key).is_some(), expected);
                if expected {
                    model.retain(|k| *k != key);
                    model.push(key);
                }
            }
            assert!(lru.entries.len() <= CAPACITY);
            assert_eq!(lru.entries.len(), model.len());
        }
    }
}
