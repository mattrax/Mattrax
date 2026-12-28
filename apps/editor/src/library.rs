//! The definitions the open document can use, filtered by its search text and
//! grouped by the platform they are for.

use mttx_definitions::{Definition, DefinitionKind};
use mttx_policy::DocumentKind;

use crate::document::Kind;
use crate::state::State;

pub struct Entry {
    pub target: String,
    pub title: String,
}

pub struct Group {
    pub header: &'static str,
    pub entries: Vec<Entry>,
}

/// Shown at most, so a long search stays responsive.
const LIMIT: usize = 300;

/// The headers, in the order they are shown.
const PLATFORMS: &[&str] = &[
    "macOS", "iOS", "iPadOS", "tvOS", "visionOS", "watchOS", "Windows", "Android", "Mattrax",
    "Apple",
];

/// Apple definitions for the structure of a profile, not payloads that can be added.
const PSEUDO_TARGETS: &[&str] = &["Configuration", "CommonPayloadKeys", "TopLevel"];

pub fn groups(s: &State) -> Vec<Group> {
    let Some(kinds) = s.document_kind().and_then(kinds) else {
        return Vec::new();
    };
    let query = s.library_query.text.to_lowercase();
    let matching = s
        .catalog
        .definitions()
        .iter()
        .filter(|definition| kinds.contains(&definition.kind))
        .filter(|definition| !PSEUDO_TARGETS.contains(&definition.target.as_str()))
        .filter(|definition| {
            query.is_empty()
                || definition.title.to_lowercase().contains(&query)
                || definition.target.to_lowercase().contains(&query)
        })
        .take(LIMIT);
    let mut groups: Vec<Group> = PLATFORMS
        .iter()
        .map(|header| Group {
            header,
            entries: Vec::new(),
        })
        .collect();
    for definition in matching {
        let platform = platform(definition);
        if let Some(group) = groups.iter_mut().find(|group| group.header == platform) {
            group.entries.push(Entry {
                target: definition.target.clone(),
                title: definition.title.clone(),
            });
        }
    }
    groups.retain(|group| !group.entries.is_empty());
    for group in &mut groups {
        group.entries.sort_by(|a, b| a.title.cmp(&b.title));
    }
    groups
}

/// The first Apple platform the definition supports, or the platform of its kind.
fn platform(definition: &Definition) -> &'static str {
    let availability = &definition.availability;
    let apple = [
        ("macOS", &availability.macos),
        ("iOS", &availability.ios),
        ("iPadOS", &availability.ipados),
        ("tvOS", &availability.tvos),
        ("visionOS", &availability.visionos),
        ("watchOS", &availability.watchos),
    ];
    match definition.kind {
        DefinitionKind::WindowsCsp => "Windows",
        DefinitionKind::AndroidSetting | DefinitionKind::AndroidAppConfig => "Android",
        DefinitionKind::ApplePayload | DefinitionKind::AppleDeclaration => apple
            .iter()
            .find(|(_, support)| support.as_ref().is_some_and(|support| support.supported))
            .map_or("Apple", |(name, _)| name),
        DefinitionKind::MattraxConfig => "Mattrax",
    }
}

fn kinds(kind: Kind) -> Option<&'static [DefinitionKind]> {
    match kind {
        Kind::Config => None,
        Kind::Policy(DocumentKind::AppleYaml | DocumentKind::AppleProfile) => {
            Some(&[DefinitionKind::ApplePayload])
        }
        Kind::Policy(DocumentKind::AppleDeclaration) => Some(&[DefinitionKind::AppleDeclaration]),
        Kind::Policy(DocumentKind::WindowsPolicy) => Some(&[DefinitionKind::WindowsCsp]),
        Kind::Policy(DocumentKind::AndroidPolicy) => Some(&[
            DefinitionKind::AndroidSetting,
            DefinitionKind::AndroidAppConfig,
        ]),
    }
}
