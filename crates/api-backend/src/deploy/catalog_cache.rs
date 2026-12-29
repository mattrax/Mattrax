//! In-memory cache of parsed definition catalogues.
//!
//! Entries are keyed by the definition bundle shas, in the order the configuration lists them.
//! A catalogue is a pure function of those bytes, and bundles are content-addressed and
//! immutable, so an entry never goes stale and can serve every tenant. A tenant only reaches the
//! cache once every file its configuration references is in its own storage, which is checked
//! before the configuration is compiled.

use mttx_depot::ObjectKind;
use std::future::Future;
use std::sync::Arc;

use mttx_config_schema::ResolvedConfig;
use mttx_definitions::Source;
use mttx_domain::{Issue, Sha256, TenantId};
use mttx_policy::Catalog;
use mttx_storage::Storage;
use tokio::sync::Mutex;

use crate::deploy::keys::object_key;
use crate::lru::Lru;

const CAPACITY: usize = 4;

pub struct CatalogCache {
    entries: Mutex<Lru<Vec<Sha256>, Arc<Catalog>>>,
}

impl CatalogCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(Lru::new(CAPACITY)),
        }
    }

    /// The catalogue of every definition source a configuration uses, loaded from the tenant's
    /// storage and parsed on a miss. A bundle that is missing or doesn't load refuses the
    /// configuration.
    pub async fn catalog(
        &self,
        storage: &dyn Storage,
        tenant: &TenantId,
        config: &ResolvedConfig,
    ) -> Result<Arc<Catalog>, Vec<Issue>> {
        let shas = config
            .definitions
            .iter()
            .map(|definition| definition.bundle.file.sha256.clone())
            .collect();
        self.get_or_load(shas, || load_catalog(storage, tenant, config))
            .await
    }

    async fn get_or_load<Load, Loading>(
        &self,
        shas: Vec<Sha256>,
        load: Load,
    ) -> Result<Arc<Catalog>, Vec<Issue>>
    where
        Load: FnOnce() -> Loading,
        Loading: Future<Output = Result<Catalog, Vec<Issue>>>,
    {
        if let Some(found) = self.entries.lock().await.get(&shas) {
            return Ok(found);
        }
        let catalog = Arc::new(load().await?);
        self.entries.lock().await.insert(shas, Arc::clone(&catalog));
        Ok(catalog)
    }
}

impl Default for CatalogCache {
    fn default() -> Self {
        Self::new()
    }
}

async fn load_catalog(
    storage: &dyn Storage,
    tenant: &TenantId,
    config: &ResolvedConfig,
) -> Result<Catalog, Vec<Issue>> {
    let mut sources: Vec<Source> = Vec::with_capacity(config.definitions.len());
    for (index, definition) in config.definitions.iter().enumerate() {
        let pointer = format!("/definitions/{index}/bundle");
        let file = &definition.bundle.file;
        let bytes = storage
            .get(&object_key(tenant, ObjectKind::File, &file.sha256))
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
        sources.push(parse_bundle(&pointer, &bytes)?);
    }
    Ok(Catalog::new(sources))
}

fn parse_bundle(pointer: &str, bytes: &[u8]) -> Result<Source, Vec<Issue>> {
    mttx_definitions::load_bundle(bytes)
        .map_err(|message| vec![Issue::error("definition-bundle-invalid", pointer, message)])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use mttx_definitions::{DefinitionKind, Source, bundle, load};
    use mttx_domain::Sha256;
    use mttx_policy::Catalog;
    use mttx_source::SourceFile;

    use super::{CatalogCache, parse_bundle};

    const POOL: u8 = 5;
    const REQUESTS: usize = 40;
    const PICKS: usize = 3;
    const KINDS: [DefinitionKind; 6] = [
        DefinitionKind::ApplePayload,
        DefinitionKind::AppleDeclaration,
        DefinitionKind::WindowsCsp,
        DefinitionKind::AndroidSetting,
        DefinitionKind::AndroidAppConfig,
        DefinitionKind::MattraxConfig,
    ];

    fn bundle_bytes(variant: u8) -> Vec<u8> {
        let manifest = format!("format: 1\nname: pool\nversion: 1.0.{variant}\n");
        let definition = format!(
            "id: windows/policy-config-lock-{variant}\nkind: windows_csp\ntarget: Policy/Config/Lock{variant}\ntitle: Lock {variant}\navailability:\n  windows:\n    introduced: \"10.0.10240\"\n    editions: [pro]\n    scopes: [device]\nsettings:\n  - key: MinLength\n    type: int\n    title: Minimum length\n    min: 0\n    max: 16\n    default: 4\n    windows:\n      format: int\n      access: [add, get, replace, delete]\n"
        );
        let loaded = load(vec![
            SourceFile::new("definitions.yaml", manifest),
            SourceFile::new(format!("windows/lock-{variant}.yaml"), definition),
        ]);
        bundle(&loaded.source.expect("the pool bundle loads"))
    }

    fn fresh(bytes: &[Vec<u8>]) -> Catalog {
        let sources: Vec<Source> = bytes
            .iter()
            .map(|bytes| parse_bundle("", bytes).unwrap())
            .collect();
        Catalog::new(sources)
    }

    fn same(left: &Catalog, right: &Catalog) -> bool {
        left.definitions_of(&KINDS).eq(right.definitions_of(&KINDS))
            && left.windows_paths() == right.windows_paths()
    }

    #[tear_pbt::test]
    fn a_cached_catalogue_equals_one_loaded_fresh_from_the_same_bundles(requests: Vec<Vec<u8>>) {
        let pool: Vec<Vec<u8>> = (0..POOL).map(bundle_bytes).collect();
        let shas: Vec<Sha256> = pool.iter().map(|bytes| Sha256::from_bytes(bytes)).collect();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let cache = CatalogCache::new();
            for request in requests.iter().take(REQUESTS) {
                let picked: Vec<usize> = request
                    .iter()
                    .take(PICKS)
                    .map(|index| usize::from(*index % POOL))
                    .collect();
                let key: Vec<Sha256> = picked.iter().map(|index| shas[*index].clone()).collect();
                let bytes: Vec<Vec<u8>> = picked.iter().map(|index| pool[*index].clone()).collect();
                let cached = cache
                    .get_or_load(key, || async { Ok(fresh(&bytes)) })
                    .await
                    .unwrap();
                assert!(same(&cached, &fresh(&bytes)));
            }
        });
    }
}
