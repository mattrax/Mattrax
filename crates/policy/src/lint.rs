//! Checking a policy against definitions.

mod compat;
mod value;

use mttx_definitions::{Availability, Definition, DefinitionKind, Setting};
use mttx_source::{MapEntry, Node, NodeKind};
use serde_json::Value;

use crate::catalog::{Catalog, Found};
use crate::document::DocumentKind;
use crate::target::Target;

/// One problem a definition points out. Never blocks saving or deploying.
#[derive(Clone, Debug, PartialEq)]
pub struct Lint {
    /// Stable code starting with `lint-`, such as `lint-unknown-key`.
    pub code: &'static str,
    /// JSON pointer into the policy document.
    pub pointer: String,
    pub message: String,
    pub fix: Option<Fix>,
}

/// A suggested change that resolves a lint.
#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    /// What the fix does, such as "Rename to `allowCamera`".
    pub title: String,
    pub edit: Edit,
}

/// A change to a policy document, located by JSON pointer.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Replace the value at `pointer`.
    Replace { pointer: String, value: Value },
    /// Rename the map key at `pointer` to `key`.
    RenameKey { pointer: String, key: String },
    /// Add `key` with `value` to the map at `pointer`.
    Insert {
        pointer: String,
        key: String,
        value: Value,
    },
    /// Remove the entry at `pointer`.
    Remove { pointer: String },
    /// Append `value` to the list at `pointer`.
    Push { pointer: String, value: Value },
}

/// Keys every Apple payload carries that aren't settings.
const PAYLOAD_KEYS: &[&str] = &[
    "PayloadType",
    "PayloadVersion",
    "PayloadIdentifier",
    "PayloadUUID",
    "PayloadDisplayName",
    "PayloadDescription",
    "PayloadOrganization",
    "PayloadEnabled",
];

/// Keys a configuration profile carries besides its payloads.
const PROFILE_KEYS: &[&str] = &[
    "PayloadType",
    "PayloadVersion",
    "PayloadIdentifier",
    "PayloadUUID",
    "PayloadDisplayName",
    "PayloadDescription",
    "PayloadOrganization",
    "PayloadEnabled",
    "PayloadContent",
    "PayloadRemovalDisallowed",
    "PayloadScope",
    "PayloadExpirationDate",
];

/// Lints a parsed policy document.
pub fn lint(kind: DocumentKind, document: &Node, catalog: &Catalog, target: &Target) -> Vec<Lint> {
    if catalog.is_empty() {
        return Vec::new();
    }
    let mut linter = Linter {
        catalog,
        target,
        lints: Vec::new(),
    };
    match kind {
        DocumentKind::AppleProfile => linter.apple_profile(document),
        DocumentKind::AppleYaml => linter.apple_yaml(document),
        DocumentKind::AppleDeclaration => linter.apple_declaration(document),
        DocumentKind::WindowsPolicy => linter.windows(document),
        DocumentKind::AndroidPolicy => {}
    }
    linter.lints
}

struct Linter<'a> {
    catalog: &'a Catalog,
    target: &'a Target,
    lints: Vec<Lint>,
}

impl Linter<'_> {
    fn push(&mut self, code: &'static str, pointer: String, message: String, fix: Option<Fix>) {
        self.lints.push(Lint {
            code,
            pointer,
            message,
            fix,
        });
    }

    fn apple_profile(&mut self, root: &Node) {
        let catalog = self.catalog;
        let Some(entries) = as_map(root) else {
            return;
        };
        if let Some(definition) = catalog.find(DefinitionKind::ApplePayload, "Configuration") {
            self.apple_payload(definition, "", "", Some(entries), PROFILE_KEYS);
        }
        let Some(payloads) = field(entries, "PayloadContent").and_then(as_seq) else {
            return;
        };
        for (index, payload) in payloads.iter().enumerate() {
            let pointer = format!("/PayloadContent/{index}");
            let Some(payload_entries) = as_map(payload) else {
                continue;
            };
            let Some(ty) = field(payload_entries, "PayloadType").and_then(Node::as_string) else {
                continue;
            };
            match catalog.find(DefinitionKind::ApplePayload, ty) {
                Some(definition) => self.apple_payload(
                    definition,
                    &pointer,
                    &pointer,
                    Some(payload_entries),
                    PAYLOAD_KEYS,
                ),
                None => self.unknown_definition(
                    child_pointer(&pointer, "PayloadType"),
                    ty,
                    DefinitionKind::ApplePayload,
                    "Apple payload type",
                ),
            }
        }
    }

    fn apple_yaml(&mut self, root: &Node) {
        let catalog = self.catalog;
        let Some(payloads) = as_map(root)
            .and_then(|entries| field(entries, "payloads"))
            .and_then(as_seq)
        else {
            return;
        };
        for (index, payload) in payloads.iter().enumerate() {
            let pointer = format!("/payloads/{index}");
            let Some(entries) = as_map(payload) else {
                continue;
            };
            let Some(ty) = field(entries, "type").and_then(Node::as_string) else {
                continue;
            };
            match catalog.find(DefinitionKind::ApplePayload, ty) {
                Some(definition) => {
                    let settings_pointer = child_pointer(&pointer, "settings");
                    let settings = field(entries, "settings").and_then(as_map);
                    self.apple_payload(definition, &pointer, &settings_pointer, settings, &[]);
                }
                None => self.unknown_definition(
                    child_pointer(&pointer, "type"),
                    ty,
                    DefinitionKind::ApplePayload,
                    "Apple payload type",
                ),
            }
        }
    }

    fn apple_declaration(&mut self, root: &Node) {
        let catalog = self.catalog;
        let Some(entries) = as_map(root) else {
            return;
        };
        let Some(ty) = field(entries, "Type").and_then(Node::as_string) else {
            return;
        };
        match catalog.find(DefinitionKind::AppleDeclaration, ty) {
            Some(definition) => self.apple_payload(
                definition,
                "",
                "/Payload",
                field(entries, "Payload").and_then(as_map),
                &[],
            ),
            None => self.unknown_definition(
                "/Type".to_owned(),
                ty,
                DefinitionKind::AppleDeclaration,
                "Apple declaration type",
            ),
        }
    }

    fn apple_payload(
        &mut self,
        found: Found<'_>,
        pointer: &str,
        entries_pointer: &str,
        entries: Option<&[MapEntry]>,
        ignored: &[&str],
    ) {
        let definition = found.definition();
        self.check_availability(
            pointer,
            &quoted(&definition.title),
            &definition.availability,
            None,
        );
        self.settings_map(
            Settings::Of(found),
            entries,
            entries_pointer,
            Owner::Payload(definition),
            ignored,
            &definition.availability,
        );
    }

    fn windows(&mut self, root: &Node) {
        let catalog = self.catalog;
        let Some(settings) = as_map(root)
            .and_then(|entries| field(entries, "settings"))
            .and_then(as_map)
        else {
            return;
        };
        let candidates = catalog.windows_paths();
        for entry in settings {
            let pointer = child_pointer("/settings", &entry.key);
            match catalog.windows_setting(&entry.key) {
                None => {
                    let fix =
                        closest(&entry.key, candidates.iter().map(String::as_str)).map(|path| {
                            Fix {
                                title: format!("Rename to `{path}`"),
                                edit: Edit::RenameKey {
                                    pointer: pointer.clone(),
                                    key: path.to_owned(),
                                },
                            }
                        });
                    self.push(
                        "lint-unknown-definition",
                        pointer,
                        format!("`{}` isn't a known Windows setting", entry.key),
                        fix,
                    );
                }
                Some((definition, None)) => {
                    self.windows_unknown_key(definition, &entry.key, pointer);
                }
                Some((definition, Some(setting))) => {
                    self.check_availability(
                        &pointer,
                        &quoted(&entry.key),
                        &definition.availability,
                        Some(&setting.availability),
                    );
                    self.value(
                        setting,
                        &entry.value,
                        &pointer,
                        &entry.key,
                        &definition.availability,
                    );
                }
            }
        }
    }

    fn windows_unknown_key(&mut self, definition: &Definition, path: &str, pointer: String) {
        if definition.settings.is_empty() {
            return;
        }
        let rest = path[definition.target.len()..].trim_start_matches('/');
        let fix = closest(
            rest,
            definition
                .settings
                .iter()
                .map(|setting| setting.key.as_str()),
        )
        .map(|key| Fix {
            title: format!("Rename to `{key}`"),
            edit: Edit::RenameKey {
                pointer: pointer.clone(),
                key: format!("{}/{key}", definition.target),
            },
        });
        self.push(
            "lint-unknown-key",
            pointer,
            format!("`{path}` isn't a setting of {}", owner(definition)),
            fix,
        );
    }

    fn unknown_definition(&mut self, pointer: String, ty: &str, kind: DefinitionKind, label: &str) {
        let fix = closest(
            ty,
            self.catalog
                .definitions()
                .iter()
                .filter(|definition| definition.kind == kind)
                .map(|definition| definition.target.as_str()),
        )
        .map(|target| Fix {
            title: format!("Use `{target}`"),
            edit: Edit::Replace {
                pointer: pointer.clone(),
                value: Value::String(target.to_owned()),
            },
        });
        self.push(
            "lint-unknown-definition",
            pointer,
            format!("`{ty}` isn't a known {label}"),
            fix,
        );
    }

    fn settings_map(
        &mut self,
        settings: Settings<'_>,
        entries: Option<&[MapEntry]>,
        pointer: &str,
        owner: Owner<'_>,
        ignored: &[&str],
        inherited: &Availability,
    ) {
        let list = settings.list();
        if list.is_empty() {
            return;
        }
        for setting in list.iter().filter(|setting| setting.required) {
            if entries.is_some_and(|entries| entries.iter().any(|entry| entry.key == setting.key)) {
                continue;
            }
            let fix = entries.and(setting.default.as_ref()).map(|default| Fix {
                title: format!("Add `{}`", setting.key),
                edit: Edit::Insert {
                    pointer: pointer.to_owned(),
                    key: setting.key.clone(),
                    value: default.clone(),
                },
            });
            self.push(
                "lint-required",
                pointer.to_owned(),
                format!("`{}` is required in {}", setting.key, owner.describe()),
                fix,
            );
        }
        let Some(entries) = entries else {
            return;
        };
        for entry in entries {
            let child = child_pointer(pointer, &entry.key);
            match settings.find(&entry.key) {
                Some(setting) => {
                    if !setting.availability.is_empty() {
                        self.check_availability(
                            &child,
                            &quoted(&entry.key),
                            inherited,
                            Some(&setting.availability),
                        );
                    }
                    self.value(setting, &entry.value, &child, &entry.key, inherited);
                }
                None if ignored.contains(&entry.key.as_str()) => {}
                None => {
                    let fix = closest(
                        &entry.key,
                        list.iter()
                            .map(|setting| setting.key.as_str())
                            .filter(|key| !key.is_empty()),
                    )
                    .map(|key| Fix {
                        title: format!("Rename to `{key}`"),
                        edit: Edit::RenameKey {
                            pointer: child.clone(),
                            key: key.to_owned(),
                        },
                    });
                    self.push(
                        "lint-unknown-key",
                        child,
                        format!("`{}` isn't a setting of {}", entry.key, owner.describe()),
                        fix,
                    );
                }
            }
        }
    }
}

/// Where a setting list belongs: a definition, or the setting that holds a map.
#[derive(Clone, Copy)]
enum Owner<'a> {
    Payload(&'a Definition),
    Setting(&'a str),
}

impl Owner<'_> {
    fn describe(self) -> String {
        match self {
            Self::Payload(definition) => owner(definition),
            Self::Setting(name) => quoted(name),
        }
    }
}

/// The settings a map is checked against: a definition's, found by key, or
/// the sub-settings of a setting.
#[derive(Clone, Copy)]
enum Settings<'a> {
    Of(Found<'a>),
    Nested(&'a [Setting]),
}

impl<'a> Settings<'a> {
    fn list(self) -> &'a [Setting] {
        match self {
            Self::Of(found) => &found.definition().settings,
            Self::Nested(settings) => settings,
        }
    }

    fn find(self, key: &str) -> Option<&'a Setting> {
        match self {
            Self::Of(found) => found.setting(key),
            Self::Nested(settings) => settings.iter().find(|setting| setting.key == key),
        }
    }
}

fn owner(definition: &Definition) -> String {
    format!("{} ({})", definition.title, definition.target)
}

fn quoted(text: &str) -> String {
    format!("`{text}`")
}

fn child_pointer(parent: &str, key: &str) -> String {
    format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn field<'a>(entries: &'a [MapEntry], key: &str) -> Option<&'a Node> {
    entries
        .iter()
        .find(|entry| entry.key == key)
        .map(|entry| &entry.value)
}

fn as_map(node: &Node) -> Option<&[MapEntry]> {
    match &node.kind {
        NodeKind::Map(entries) => Some(entries),
        _ => None,
    }
}

fn as_seq(node: &Node) -> Option<&[Node]> {
    match &node.kind {
        NodeKind::Seq(items) => Some(items),
        _ => None,
    }
}

/// The candidate closest to `name`: a case-insensitive match, otherwise the
/// smallest edit distance within `max(2, len / 3)`.
fn closest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (name.chars().count() / 3).max(2);
    let mut rows = Rows::default();
    let mut best: Option<(usize, &'a str)> = None;
    for candidate in candidates {
        if candidate.eq_ignore_ascii_case(name) {
            return Some(candidate);
        }
        if let Some(distance) = rows.distance_within(name, candidate, limit) {
            let pair = (distance, candidate);
            best = Some(best.map_or(pair, |current| current.min(pair)));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// Reusable rows for the edit distance, so comparing against many candidates
/// allocates two rows in total.
#[derive(Default)]
struct Rows {
    previous: Vec<usize>,
    current: Vec<usize>,
}

impl Rows {
    /// The Levenshtein distance between `left` and `right` when it is at most
    /// `limit`. Stops as soon as every cell of a row exceeds `limit`, since
    /// no later row can come back under it.
    fn distance_within(&mut self, left: &str, right: &str, limit: usize) -> Option<usize> {
        let left_len = left.chars().count();
        let right_len = right.chars().count();
        if left_len.abs_diff(right_len) > limit {
            return None;
        }
        self.previous.clear();
        self.previous.extend(0..=right_len);
        for (row, left_char) in left.chars().enumerate() {
            self.current.clear();
            self.current.push(row + 1);
            let mut diagonal = self.previous[0];
            for (column, right_char) in right.chars().enumerate() {
                let cost = usize::from(left_char != right_char);
                let cell = (diagonal + cost)
                    .min(self.previous[column + 1] + 1)
                    .min(self.current[column] + 1);
                diagonal = self.previous[column + 1];
                self.current.push(cell);
            }
            if self
                .current
                .iter()
                .copied()
                .min()
                .is_some_and(|least| least > limit)
            {
                return None;
            }
            std::mem::swap(&mut self.previous, &mut self.current);
        }
        let distance = self.previous[right_len];
        (distance <= limit).then_some(distance)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use apple_dm_policy::VersionConstraint;
    use mttx_definitions::{
        AppleSupport, Availability, Definition, DefinitionKind, Manifest, Setting, Source,
        ValueType,
    };
    use mttx_source::{Node, parse_document};

    use super::{Edit, Fix, Rows, closest, lint};
    use crate::catalog::Catalog;
    use crate::document::DocumentKind;
    use crate::target::{Platform, Target};

    fn yaml(text: &str) -> Node {
        parse_document(Path::new("policy.apple.yaml"), text, &mut Vec::new()).expect("valid YAML")
    }

    fn setting(key: &str, value_type: ValueType) -> Setting {
        Setting {
            key: key.to_owned(),
            value_type,
            title: None,
            description: None,
            required: false,
            default: None,
            min: None,
            max: None,
            min_length: None,
            max_length: None,
            pattern: None,
            values: Vec::new(),
            items: None,
            settings: Vec::new(),
            windows: None,
            availability: Availability::default(),
        }
    }

    fn payload(target: &str, settings: Vec<Setting>) -> Definition {
        Definition {
            id: format!("apple/{target}"),
            kind: DefinitionKind::ApplePayload,
            target: target.to_owned(),
            title: "Test payload".to_owned(),
            description: None,
            documentation: None,
            availability: Availability::default(),
            settings,
        }
    }

    fn catalog(definitions: Vec<Definition>) -> Catalog {
        Catalog::new([Source {
            manifest: Manifest {
                format: 1,
                name: "test".to_owned(),
                version: "1.0.0".to_owned(),
                description: None,
            },
            definitions,
        }])
    }

    fn payload_yaml(target: &str, lines: &[String]) -> String {
        format!(
            "payloads:\n  - type: {target}\n    settings:\n{}\n",
            lines.join("\n")
        )
    }

    #[tear_pbt::test]
    fn documents_built_from_their_definition_have_no_lints(bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let mut settings = Vec::new();
        let mut lines = Vec::new();
        for (index, byte) in bytes.iter().take(6).enumerate() {
            let key = format!("option{}", char::from(b'a' + index as u8));
            let required = byte % 2 == 0;
            let (definition, value) = match byte % 3 {
                0 => (
                    Setting {
                        required,
                        ..setting(&key, ValueType::Bool)
                    },
                    "true".to_owned(),
                ),
                1 => (
                    Setting {
                        required,
                        min: Some(0.0),
                        max: Some(100.0),
                        ..setting(&key, ValueType::Int)
                    },
                    (u32::from(*byte) % 101).to_string(),
                ),
                _ => (
                    Setting {
                        required,
                        min_length: Some(0),
                        max_length: Some(8),
                        pattern: Some("^[a-z]*$".to_owned()),
                        ..setting(&key, ValueType::String)
                    },
                    "abc".to_owned(),
                ),
            };
            settings.push(definition);
            lines.push(format!("      {key}: {value}"));
        }
        let document = yaml(&payload_yaml("com.apple.test", &lines));
        let catalog = catalog(vec![payload("com.apple.test", settings)]);
        assert!(
            lint(
                DocumentKind::AppleYaml,
                &document,
                &catalog,
                &Target::default()
            )
            .is_empty()
        );
    }

    #[tear_pbt::test]
    fn near_miss_key_is_renamed_back(bytes: Vec<u8>) {
        if bytes.len() < 2 {
            return;
        }
        let count = usize::from(bytes[0] % 5) + 1;
        let index = usize::from(bytes[1]) % count;
        let names: Vec<String> = (0..count)
            .map(|position| format!("option{}", char::from(b'a' + position as u8)))
            .collect();
        let renamed = names[index][1..].to_owned();
        let settings: Vec<Setting> = names
            .iter()
            .map(|name| setting(name, ValueType::Bool))
            .collect();
        let lines: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(position, name)| {
                let key = if position == index { &renamed } else { name };
                format!("      {key}: true")
            })
            .collect();
        let document = yaml(&payload_yaml("com.apple.test", &lines));
        let catalog = catalog(vec![payload("com.apple.test", settings)]);
        let lints = lint(
            DocumentKind::AppleYaml,
            &document,
            &catalog,
            &Target::default(),
        );
        let [only] = lints.as_slice() else {
            panic!("expected one lint, found {lints:?}");
        };
        assert_eq!(only.code, "lint-unknown-key");
        assert_eq!(only.pointer, format!("/payloads/0/settings/{renamed}"));
        assert_eq!(
            only.fix,
            Some(Fix {
                title: format!("Rename to `{}`", names[index]),
                edit: Edit::RenameKey {
                    pointer: only.pointer.clone(),
                    key: names[index].clone(),
                },
            })
        );
    }

    #[tear_pbt::test]
    fn empty_catalog_never_lints(bytes: Vec<u8>) {
        let word: String = bytes
            .iter()
            .filter(|byte| byte.is_ascii_alphanumeric())
            .map(|byte| char::from(*byte))
            .collect();
        if word.is_empty() {
            return;
        }
        let document = yaml(&payload_yaml(&word, &[format!("      {word}: {word}")]));
        assert!(
            lint(
                DocumentKind::AppleYaml,
                &document,
                &Catalog::default(),
                &Target::default()
            )
            .is_empty()
        );
        let windows = yaml(&format!("settings:\n  {word}: {word}\n"));
        assert!(
            lint(
                DocumentKind::WindowsPolicy,
                &windows,
                &Catalog::default(),
                &Target::default()
            )
            .is_empty()
        );
    }

    fn letters(text: &str) -> String {
        const LETTERS: [char; 8] = ['a', 'b', 'c', 'd', 'A', 'B', 'C', 'D'];
        text.chars()
            .take(10)
            .map(|character| LETTERS[u32::from(character) as usize % LETTERS.len()])
            .collect()
    }

    fn reference_levenshtein(left: &str, right: &str) -> usize {
        let right: Vec<char> = right.chars().collect();
        let mut previous: Vec<usize> = (0..=right.len()).collect();
        for (row, left_char) in left.chars().enumerate() {
            let mut current = vec![row + 1];
            for (column, right_char) in right.iter().enumerate() {
                let cost = usize::from(left_char != *right_char);
                current.push(
                    (previous[column] + cost)
                        .min(previous[column + 1] + 1)
                        .min(current[column] + 1),
                );
            }
            previous = current;
        }
        previous[right.len()]
    }

    fn reference_closest<'a>(name: &str, candidates: &[&'a str]) -> Option<&'a str> {
        if let Some(exact) = candidates
            .iter()
            .find(|candidate| candidate.eq_ignore_ascii_case(name))
        {
            return Some(*exact);
        }
        let limit = (name.chars().count() / 3).max(2);
        candidates
            .iter()
            .map(|candidate| (reference_levenshtein(name, candidate), *candidate))
            .filter(|(distance, _)| *distance <= limit)
            .min()
            .map(|(_, candidate)| candidate)
    }

    #[tear_pbt::test]
    fn bounded_distance_is_the_reference_distance_within_the_limit(
        left: String,
        right: String,
        limit: u8,
    ) {
        let (left, right) = (letters(&left), letters(&right));
        let limit = usize::from(limit % 6);
        let expected =
            Some(reference_levenshtein(&left, &right)).filter(|distance| *distance <= limit);
        assert_eq!(
            Rows::default().distance_within(&left, &right, limit),
            expected
        );
    }

    #[tear_pbt::test]
    fn closest_is_the_reference_closest(name: String, candidates: Vec<String>) {
        let name = letters(&name);
        let candidates: Vec<String> = candidates
            .iter()
            .map(|candidate| letters(candidate))
            .collect();
        let candidates: Vec<&str> = candidates.iter().map(String::as_str).collect();
        assert_eq!(
            closest(&name, candidates.iter().copied()),
            reference_closest(&name, &candidates)
        );
    }

    #[test]
    fn compatibility_uses_the_target_os_version() {
        let mut definition = payload(
            "com.apple.applicationaccess",
            vec![setting("allowCamera", ValueType::Bool)],
        );
        definition.availability = Availability {
            ios: Some(Box::new(AppleSupport {
                introduced: Some("17".to_owned()),
                ..AppleSupport::default()
            })),
            ..Availability::default()
        };
        let catalog = catalog(vec![definition]);
        let document = yaml(&payload_yaml(
            "com.apple.applicationaccess",
            &["      allowCamera: true".to_owned()],
        ));
        let target = |constraint: &str| Target {
            platform: Some(Platform::Ios),
            os_version: Some(VersionConstraint::parse(constraint).expect("valid constraint")),
            ..Target::default()
        };
        let older = lint(
            DocumentKind::AppleYaml,
            &document,
            &catalog,
            &target(">= 16"),
        );
        assert_eq!(
            older.iter().map(|lint| lint.code).collect::<Vec<_>>(),
            ["lint-os-version"]
        );
        assert!(
            lint(
                DocumentKind::AppleYaml,
                &document,
                &catalog,
                &target(">= 17")
            )
            .is_empty()
        );
    }
}
