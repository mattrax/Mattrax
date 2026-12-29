//! Definitions from every source, indexed for lookup.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use mttx_definitions::{Definition, DefinitionKind, Setting, Source};

/// Every definition a configuration can use. A later source replaces an
/// earlier source's definition of the same kind and target, so a tenant's own
/// definitions can override `mattrax/configurations`.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    definitions: Vec<Definition>,
    index: BTreeMap<(DefinitionKind, String), usize>,
    windows_paths: OnceLock<Vec<String>>,
}

impl Catalog {
    pub fn new(sources: impl IntoIterator<Item = Source>) -> Self {
        let mut catalog = Self::default();
        for source in sources {
            for definition in source.definitions {
                let key = (definition.kind, definition.target.clone());
                match catalog.index.get(&key) {
                    Some(&position) => catalog.definitions[position] = definition,
                    None => {
                        catalog.index.insert(key, catalog.definitions.len());
                        catalog.definitions.push(definition);
                    }
                }
            }
        }
        catalog
    }

    pub fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }

    pub fn definitions(&self) -> &[Definition] {
        &self.definitions
    }

    /// Every Windows CSP setting path, `target/key`, in definition order. Built on first use.
    pub fn windows_paths(&self) -> &[String] {
        self.windows_paths.get_or_init(|| {
            self.definitions
                .iter()
                .filter(|definition| definition.kind == DefinitionKind::WindowsCsp)
                .flat_map(|definition| {
                    definition
                        .settings
                        .iter()
                        .map(move |setting| format!("{}/{}", definition.target, setting.key))
                })
                .collect()
        })
    }

    pub fn definition(&self, kind: DefinitionKind, target: &str) -> Option<&Definition> {
        self.index
            .get(&(kind, target.to_owned()))
            .map(|&position| &self.definitions[position])
    }

    /// The Windows definition whose target is the longest prefix of a CSP
    /// path such as `Policy/Config/DeviceLock/MinDevicePasswordLength`, and the
    /// setting the rest of the path names.
    pub fn windows_setting(&self, path: &str) -> Option<(&Definition, Option<&Setting>)> {
        let mut prefix = path;
        loop {
            if let Some(definition) = self.definition(DefinitionKind::WindowsCsp, prefix) {
                let rest = path[prefix.len()..].trim_start_matches('/');
                let setting = definition
                    .settings
                    .iter()
                    .find(|setting| setting.key == rest);
                return Some((definition, setting));
            }
            prefix = &prefix[..prefix.rfind('/')?];
        }
    }
}
