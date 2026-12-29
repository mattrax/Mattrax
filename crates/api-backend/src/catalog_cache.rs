//! In-memory cache of parsed definition catalogues.
//!
//! Entries are keyed by `(tenant, definition bundle shas)`, in the order the configuration lists
//! them. Bundles are content-addressed and immutable, so an entry never goes stale. The tenant is
//! part of the key, so a catalogue is only served to a tenant that stored its bundles.

use std::sync::Arc;

use mttx_config_schema::ResolvedConfig;
use mttx_definitions::Source;
use mttx_domain::{Issue, Sha256, TenantId};
use mttx_policy::Catalog;
use tokio::sync::Mutex;

use crate::lru::Lru;
use crate::state::{ApiState, file_key};

const CAPACITY: usize = 4;

type Key = (TenantId, Vec<Sha256>);

pub struct CatalogCache {
    entries: Mutex<Lru<Key, Arc<Catalog>>>,
}

impl CatalogCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(Lru::new(CAPACITY)),
        }
    }

    /// The catalogue of every definition source a configuration uses, loaded from storage and
    /// parsed on a miss. A bundle that is missing or doesn't load refuses the configuration.
    pub async fn catalog(
        &self,
        state: &ApiState,
        tenant: &TenantId,
        config: &ResolvedConfig,
    ) -> Result<Arc<Catalog>, Vec<Issue>> {
        let shas = config
            .definitions
            .iter()
            .map(|definition| definition.bundle.file.sha256.clone())
            .collect();
        let key = (tenant.clone(), shas);
        if let Some(found) = self.entries.lock().await.get(&key) {
            return Ok(found);
        }
        let catalog = Arc::new(load_catalog(state, tenant, config).await?);
        self.entries.lock().await.insert(key, Arc::clone(&catalog));
        Ok(catalog)
    }
}

impl Default for CatalogCache {
    fn default() -> Self {
        Self::new()
    }
}

async fn load_catalog(
    state: &ApiState,
    tenant: &TenantId,
    config: &ResolvedConfig,
) -> Result<Catalog, Vec<Issue>> {
    let mut sources: Vec<Source> = Vec::with_capacity(config.definitions.len());
    for (index, definition) in config.definitions.iter().enumerate() {
        let pointer = format!("/definitions/{index}/bundle");
        let file = &definition.bundle.file;
        let bytes = state
            .storage
            .get(&file_key(tenant, &file.sha256))
            .await
            .map_err(|error| {
                vec![Issue::error(
                    "internal-error",
                    pointer.clone(),
                    format!("read definitions {}: {error}", file.sha256),
                )]
            })?
            .ok_or_else(|| {
                vec![Issue::error(
                    "missing-file",
                    pointer.clone(),
                    format!("definitions bundle {} is missing from storage", file.sha256),
                )]
            })?;
        let source = mttx_definitions::load_bundle(&bytes)
            .map_err(|message| vec![Issue::error("definition-bundle-invalid", pointer, message)])?;
        sources.push(source);
    }
    Ok(Catalog::new(sources))
}
