//! Definitions from every source, indexed for lookup.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use mttx_definitions::{Definition, DefinitionKind, Setting, Source};
use regex::Regex;

/// Every definition a configuration can use. A later source replaces an
/// earlier source's definition of the same kind and target, so a tenant's own
/// definitions can override `mattrax/configurations`.
///
/// Lookups by kind and target, by setting key and compiled patterns are
/// indexed here, so each check against the catalogue does no scanning or
/// compiling of its definitions.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    definitions: Vec<Definition>,
    index: BTreeMap<DefinitionKind, BTreeMap<String, usize>>,
    keys: Vec<OnceLock<BTreeMap<String, usize>>>,
    patterns: BTreeMap<String, OnceLock<Option<Regex>>>,
    windows_paths: OnceLock<Vec<String>>,
}

impl Catalog {
    pub fn new(sources: impl IntoIterator<Item = Source>) -> Self {
        let mut catalog = Self::default();
        for source in sources {
            for definition in source.definitions {
                let kind = definition.kind;
                let existing = catalog
                    .index
                    .get(&kind)
                    .and_then(|targets| targets.get(&definition.target))
                    .copied();
                match existing {
                    Some(position) => {
                        catalog.definitions[position] = definition;
                        catalog.keys[position] = OnceLock::new();
                    }
                    None => {
                        let position = catalog.definitions.len();
                        catalog
                            .index
                            .entry(kind)
                            .or_default()
                            .insert(definition.target.clone(), position);
                        catalog.definitions.push(definition);
                        catalog.keys.push(OnceLock::new());
                    }
                }
            }
        }
        for definition in &catalog.definitions {
            collect_patterns(&definition.settings, &mut catalog.patterns);
        }
        catalog
    }

    pub fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }

    pub fn len(&self) -> usize {
        self.definitions.len()
    }

    /// The definitions of any of `kinds`, in catalogue order.
    pub fn definitions_of<'a>(
        &'a self,
        kinds: &'a [DefinitionKind],
    ) -> impl Iterator<Item = &'a Definition> + 'a {
        self.definitions
            .iter()
            .filter(move |definition| kinds.contains(&definition.kind))
    }

    /// Every Windows CSP setting path, `target/key` in definition order.
    /// Built on first use.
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
        self.find(kind, target).map(Found::definition)
    }

    pub(crate) fn find(&self, kind: DefinitionKind, target: &str) -> Option<Found<'_>> {
        let position = *self.index.get(&kind)?.get(target)?;
        Some(Found {
            catalog: self,
            position,
        })
    }

    /// The compiled `pattern` of a setting in this catalogue, or `None` when it
    /// isn't a valid regular expression. Compiled on first use.
    pub(crate) fn pattern(&self, pattern: &str) -> Option<&Regex> {
        self.patterns
            .get(pattern)?
            .get_or_init(|| Regex::new(pattern).ok())
            .as_ref()
    }

    /// The Windows definition whose target is the longest prefix of a CSP
    /// path such as `Policy/Config/DeviceLock/MinDevicePasswordLength`, and the
    /// setting the rest of the path names.
    pub fn windows_setting(&self, path: &str) -> Option<(&Definition, Option<&Setting>)> {
        let mut prefix = path;
        loop {
            if let Some(found) = self.find(DefinitionKind::WindowsCsp, prefix) {
                let rest = path[prefix.len()..].trim_start_matches('/');
                return Some((found.definition(), found.setting(rest)));
            }
            prefix = &prefix[..prefix.rfind('/')?];
        }
    }
}

/// A definition in a catalogue, whose settings can be found by key.
#[derive(Clone, Copy)]
pub(crate) struct Found<'a> {
    catalog: &'a Catalog,
    position: usize,
}

impl<'a> Found<'a> {
    pub(crate) fn definition(self) -> &'a Definition {
        &self.catalog.definitions[self.position]
    }

    /// The first top-level setting with `key`.
    pub(crate) fn setting(self, key: &str) -> Option<&'a Setting> {
        let definition = self.definition();
        let positions = self.catalog.keys[self.position]
            .get_or_init(|| setting_positions(&definition.settings));
        positions
            .get(key)
            .map(|&position| &definition.settings[position])
    }
}

fn setting_positions(settings: &[Setting]) -> BTreeMap<String, usize> {
    let mut positions = BTreeMap::new();
    for (position, setting) in settings.iter().enumerate() {
        positions.entry(setting.key.clone()).or_insert(position);
    }
    positions
}

fn collect_patterns(
    settings: &[Setting],
    patterns: &mut BTreeMap<String, OnceLock<Option<Regex>>>,
) {
    for setting in settings {
        if let Some(pattern) = &setting.pattern {
            patterns.entry(pattern.clone()).or_default();
        }
        collect_patterns(&setting.settings, patterns);
        if let Some(item) = &setting.items {
            collect_patterns(std::slice::from_ref(item.as_ref()), patterns);
        }
    }
}

#[cfg(test)]
mod tests {
    use mttx_definitions::{DefinitionKind, Setting};
    use serde_json::{Value, json};

    use super::Catalog;

    #[tear_pbt::test]
    fn setting_lookup_is_the_first_setting_with_the_key(kinds: Vec<u8>, probe: u8) {
        let settings: Vec<Value> = kinds
            .iter()
            .map(|kind| json!({"key": format!("k{}", kind % 4), "type": if kind % 2 == 0 { "bool" } else { "int" }}))
            .collect();
        let definition = serde_json::from_value(json!({
            "id": "apple/test",
            "kind": "apple_payload",
            "target": "test",
            "title": "Test",
            "settings": settings,
        }))
        .expect("valid definition");
        let catalog = Catalog::new([mttx_definitions::Source {
            manifest: mttx_definitions::Manifest {
                format: 1,
                name: "test".to_owned(),
                version: "1.0.0".to_owned(),
                description: None,
            },
            definitions: vec![definition],
        }]);
        let key = format!("k{}", probe % 5);
        let found = catalog
            .find(DefinitionKind::ApplePayload, "test")
            .expect("the definition is in the catalogue");
        let linear: Option<&Setting> = found
            .definition()
            .settings
            .iter()
            .find(|setting| setting.key == key);
        assert_eq!(
            found
                .setting(&key)
                .map(serde_json::to_value)
                .transpose()
                .expect("serialises"),
            linear
                .map(serde_json::to_value)
                .transpose()
                .expect("serialises"),
        );
    }
}
