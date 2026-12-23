//! In-memory cache of resolved tenant configurations with their secrets decrypted.
//!
//! Entries are keyed by `(tenant, config sha)`. Configurations are content-addressed and
//! immutable, so an entry never goes stale; the caller still reads the deployment's
//! `config_sha` from the depot, which picks the key.

use std::collections::BTreeMap;
use std::sync::Arc;

use mttx_config_schema::{ConfigIssue, ResolvedConfig};
use mttx_domain::{DeploymentVersion, SecretRef, Sha256, TenantId, Timestamp};
use tokio::sync::Mutex;

use crate::access::CompiledAccess;
use crate::deployment_secrets::load_secret_map;
use crate::state::{ApiState, config_key};

const CAPACITY: usize = 256;

/// A resolved configuration, the decrypted secrets it references, and its
/// access rules once compiled.
pub struct CachedConfig {
    pub config: ResolvedConfig,
    pub secrets: BTreeMap<SecretRef, String>,
    access: Mutex<Option<Compiled>>,
}

/// Access rules compiled against one server provider identity. `until` is
/// the earliest `validUntil` of inline SAML metadata the rules depend on.
#[derive(Clone)]
struct Compiled {
    server: String,
    until: Option<Timestamp>,
    access: Arc<CompiledAccess>,
}

/// The output of compiling a configuration's access rules: the rules, and
/// when they stop being valid.
pub type CompileOutcome = Result<(CompiledAccess, Option<Timestamp>), Vec<ConfigIssue>>;

impl CachedConfig {
    pub fn new(config: ResolvedConfig, secrets: BTreeMap<SecretRef, String>) -> Self {
        Self {
            config,
            secrets,
            access: Mutex::new(None),
        }
    }

    /// The access rules compiled against `server` (the server provider's
    /// identity key). They are compiled on first use, and again when the
    /// server provider differs or `now` reaches the `validUntil` of inline
    /// SAML metadata they used. Failures are not kept.
    pub async fn access(
        &self,
        server: &str,
        now: Timestamp,
        compile: impl FnOnce() -> CompileOutcome,
    ) -> Result<Arc<CompiledAccess>, Vec<ConfigIssue>> {
        let mut slot = self.access.lock().await;
        if let Some(found) = slot.as_ref()
            && found.server == server
            && found.until.is_none_or(|until| now < until)
        {
            return Ok(Arc::clone(&found.access));
        }
        let (access, until) = compile()?;
        let access = Arc::new(access);
        *slot = Some(Compiled {
            server: server.to_owned(),
            until,
            access: Arc::clone(&access),
        });
        Ok(access)
    }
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
        let entry = Arc::new(CachedConfig::new(config, secrets));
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
    #![allow(clippy::unwrap_used)]

    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use mttx_config_schema::{ResolvedConfig, ServerProviderKind};
    use mttx_domain::Timestamp;

    use super::{CachedConfig, Lru};
    use crate::access::{CompiledAccess, ServerSignIn};

    fn server(identity: &str) -> ServerSignIn {
        ServerSignIn {
            kind: ServerProviderKind::Oidc {
                issuer: "https://idp.example.test".to_owned(),
                client_id: "client".to_owned(),
            },
            identity: identity.to_owned(),
            public_url: "https://mattrax.example.test".to_owned(),
            max_session_age: 3600,
            login_claim: None,
        }
    }

    fn config() -> CachedConfig {
        let config: ResolvedConfig = serde_json::from_value(serde_json::json!({
            "tenant": { "name": "Acme", "access": [] },
        }))
        .unwrap();
        CachedConfig::new(config, BTreeMap::new())
    }

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_unix_timestamp(1_800_000_000 + seconds).unwrap()
    }

    #[tokio::test]
    async fn compiled_access_is_reused_until_the_server_or_its_validity_changes() {
        let cached = config();
        let compiles = Cell::new(0);
        let compile = |identity: &'static str, until: Option<Timestamp>| {
            let compiles = &compiles;
            move || {
                compiles.set(compiles.get() + 1);
                Ok((CompiledAccess::empty(&server(identity)), until))
            }
        };

        let first = cached
            .access("oidc:a", at(0), compile("oidc:a", Some(at(100))))
            .await
            .unwrap();
        let again = cached
            .access("oidc:a", at(99), compile("oidc:a", Some(at(100))))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(compiles.get(), 1);

        cached
            .access("oidc:a", at(100), compile("oidc:a", None))
            .await
            .unwrap();
        assert_eq!(compiles.get(), 2, "recompiled at validUntil");

        cached
            .access("oidc:b", at(101), compile("oidc:b", None))
            .await
            .unwrap();
        assert_eq!(compiles.get(), 3, "recompiled for another server provider");

        cached
            .access("oidc:b", at(10_000), compile("oidc:b", None))
            .await
            .unwrap();
        assert_eq!(compiles.get(), 3);
    }

    #[tokio::test]
    async fn a_failed_compile_is_not_kept() {
        let cached = config();
        let failed = cached.access("oidc:a", at(0), || Err(Vec::new())).await;
        assert!(failed.is_err());
        let compiled = cached
            .access("oidc:a", at(0), || {
                Ok((CompiledAccess::empty(&server("oidc:a")), None))
            })
            .await;
        assert!(compiled.is_ok());
    }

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
