//! Apple YAML profiles compiled into XML configuration profiles.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mttx_definitions::{DefinitionKind, Scope, Setting, ValueType};
use mttx_source::{MapEntry, Node, NodeKind};
use plist::{Date, Dictionary, Value};

use super::{Invalid, child, field, index, invalid, map_entries, text, unknown_keys, uuid};
use crate::catalog::Catalog;

const TOP_LEVEL_KEYS: &[&str] = &["name", "description", "organization", "scope", "payloads"];
const PAYLOAD_KEYS: &[&str] = &["type", "name", "settings"];

pub(super) fn compile(
    document: &Node,
    catalog: &Catalog,
    identifier: &str,
) -> Result<Vec<u8>, Vec<Invalid>> {
    let mut errors = Vec::new();
    let Some(entries) = map_entries(document, "", &mut errors) else {
        return Err(errors);
    };
    unknown_keys(entries, "", TOP_LEVEL_KEYS, &mut errors);

    let name = optional_text(entries, "name", &mut errors);
    let description = optional_text(entries, "description", &mut errors);
    let organization = optional_text(entries, "organization", &mut errors);
    let scope = field(entries, "scope").and_then(|entry| {
        let pointer = child("", "scope");
        match text(&entry.value, &pointer, &mut errors)? {
            "device" => Some(Scope::Device),
            "user" => Some(Scope::User),
            _ => {
                errors.push(invalid(&pointer, "scope must be `device` or `user`"));
                None
            }
        }
    });

    let payloads = match field(entries, "payloads") {
        None => {
            errors.push(invalid("", "`payloads` is required"));
            None
        }
        Some(entry) => match &entry.value.kind {
            NodeKind::Seq(items) if !items.is_empty() => Some(items),
            _ => {
                errors.push(invalid(
                    &child("", "payloads"),
                    "payloads must be a non-empty list",
                ));
                None
            }
        },
    };

    let mut content = Vec::new();
    let mut counts = BTreeMap::new();
    for (position, node) in payloads.into_iter().flatten().enumerate() {
        let pointer = index(&child("", "payloads"), position);
        if let Some(dictionary) = payload(
            node,
            &pointer,
            catalog,
            identifier,
            &mut counts,
            &mut errors,
        ) {
            content.push(Value::Dictionary(dictionary));
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let mut root = Dictionary::new();
    root.insert("PayloadContent".to_owned(), Value::Array(content));
    if let Some(description) = description {
        root.insert("PayloadDescription".to_owned(), Value::String(description));
    }
    root.insert(
        "PayloadDisplayName".to_owned(),
        Value::String(name.unwrap_or_else(|| identifier.to_owned())),
    );
    root.insert(
        "PayloadIdentifier".to_owned(),
        Value::String(identifier.to_owned()),
    );
    if let Some(organization) = organization {
        root.insert(
            "PayloadOrganization".to_owned(),
            Value::String(organization),
        );
    }
    if let Some(scope) = scope {
        let scope = match scope {
            Scope::Device => "System",
            Scope::User => "User",
        };
        root.insert("PayloadScope".to_owned(), Value::String(scope.to_owned()));
    }
    root.insert(
        "PayloadType".to_owned(),
        Value::String("Configuration".to_owned()),
    );
    root.insert("PayloadUUID".to_owned(), Value::String(uuid(identifier)));
    root.insert("PayloadVersion".to_owned(), Value::Integer(1_i64.into()));

    let mut bytes = Vec::new();
    plist::to_writer_xml(&mut bytes, &Value::Dictionary(root))
        .map_err(|error| vec![invalid("", error.to_string())])?;
    Ok(bytes)
}

fn optional_text(entries: &[MapEntry], key: &str, errors: &mut Vec<Invalid>) -> Option<String> {
    let entry = field(entries, key)?;
    text(&entry.value, &child("", key), errors).map(str::to_owned)
}

fn payload(
    node: &Node,
    pointer: &str,
    catalog: &Catalog,
    identifier: &str,
    counts: &mut BTreeMap<String, usize>,
    errors: &mut Vec<Invalid>,
) -> Option<Dictionary> {
    let entries = map_entries(node, pointer, errors)?;
    unknown_keys(entries, pointer, PAYLOAD_KEYS, errors);

    let payload_type = match field(entries, "type") {
        Some(entry) => text(&entry.value, &child(pointer, "type"), errors)?.to_owned(),
        None => {
            errors.push(invalid(pointer, "`type` is required"));
            return None;
        }
    };
    let name = match field(entries, "name") {
        Some(entry) => Some(text(&entry.value, &child(pointer, "name"), errors)?.to_owned()),
        None => None,
    };
    let settings_pointer = child(pointer, "settings");
    let settings: &[MapEntry] = match field(entries, "settings") {
        Some(entry) => map_entries(&entry.value, &settings_pointer, errors).unwrap_or_default(),
        None => &[],
    };

    let count = counts.entry(payload_type.clone()).or_insert(0);
    *count += 1;
    let suffix = if *count == 1 {
        String::new()
    } else {
        format!(".{count}")
    };
    let payload_identifier = format!("{identifier}.{payload_type}{suffix}");

    let mut dictionary = Dictionary::new();
    dictionary.insert(
        "PayloadType".to_owned(),
        Value::String(payload_type.clone()),
    );
    dictionary.insert("PayloadVersion".to_owned(), Value::Integer(1_i64.into()));
    dictionary.insert(
        "PayloadIdentifier".to_owned(),
        Value::String(payload_identifier.clone()),
    );
    dictionary.insert(
        "PayloadUUID".to_owned(),
        Value::String(uuid(&payload_identifier)),
    );
    if let Some(name) = name {
        dictionary.insert("PayloadDisplayName".to_owned(), Value::String(name));
    }

    let definition = catalog.definition(DefinitionKind::ApplePayload, &payload_type);
    for entry in settings {
        let setting = definition.and_then(|definition| {
            definition
                .settings
                .iter()
                .find(|setting| setting.key == entry.key)
        });
        let value_pointer = child(&settings_pointer, &entry.key);
        if let Some(value) = value(&entry.value, setting, &value_pointer, errors) {
            dictionary.insert(entry.key.clone(), value);
        }
    }
    Some(dictionary)
}

/// Converts a YAML value to a plist value of the setting's type when it fits,
/// and to the value's own YAML type otherwise. Only structure is an error.
fn value(
    node: &Node,
    setting: Option<&Setting>,
    pointer: &str,
    errors: &mut Vec<Invalid>,
) -> Option<Value> {
    let value_type = setting.map(|setting| setting.value_type);
    match &node.kind {
        NodeKind::Null => {
            errors.push(invalid(pointer, "null values are not allowed"));
            None
        }
        NodeKind::Tagged { tag, value } => tagged(tag, value, pointer, errors),
        NodeKind::Bool(value) => Some(Value::Boolean(*value)),
        NodeKind::Int(value) => Some(match value_type {
            Some(ValueType::Real) => Value::Real(*value as f64),
            _ => Value::Integer((*value).into()),
        }),
        NodeKind::Float(value) => {
            if value.is_finite() {
                Some(Value::Real(*value))
            } else {
                errors.push(invalid(pointer, "numbers must be finite"));
                None
            }
        }
        NodeKind::String(value) => Some(match value_type {
            Some(ValueType::Data) => STANDARD
                .decode(value)
                .map_or_else(|_| Value::String(value.clone()), Value::Data),
            Some(ValueType::Date) => Date::from_xml_format(value)
                .map_or_else(|_| Value::String(value.clone()), Value::Date),
            _ => Value::String(value.clone()),
        }),
        NodeKind::Seq(items) => {
            let item_setting = setting
                .filter(|setting| setting.value_type == ValueType::Array)
                .and_then(|setting| setting.items.as_deref());
            let mut values = Vec::with_capacity(items.len());
            for (position, item) in items.iter().enumerate() {
                if let Some(converted) =
                    value(item, item_setting, &index(pointer, position), errors)
                {
                    values.push(converted);
                }
            }
            Some(Value::Array(values))
        }
        NodeKind::Map(entries) => {
            let dictionary_setting =
                setting.filter(|setting| setting.value_type == ValueType::Dict);
            let mut dictionary = Dictionary::new();
            for entry in entries {
                let entry_setting = dictionary_setting.and_then(|setting| {
                    setting
                        .settings
                        .iter()
                        .find(|candidate| candidate.key == entry.key)
                });
                let entry_pointer = child(pointer, &entry.key);
                if let Some(converted) = value(&entry.value, entry_setting, &entry_pointer, errors)
                {
                    dictionary.insert(entry.key.clone(), converted);
                }
            }
            Some(Value::Dictionary(dictionary))
        }
    }
}

fn tagged(tag: &str, node: &Node, pointer: &str, errors: &mut Vec<Invalid>) -> Option<Value> {
    let Some(string) = node.as_string() else {
        errors.push(invalid(pointer, format!("`{tag}` must be a string")));
        return None;
    };
    match tag {
        "!data" => match STANDARD.decode(string) {
            Ok(bytes) => Some(Value::Data(bytes)),
            Err(_) => {
                errors.push(invalid(pointer, "`!data` must be base64"));
                None
            }
        },
        "!date" => match Date::from_xml_format(string) {
            Ok(date) => Some(Value::Date(date)),
            Err(_) => {
                errors.push(invalid(pointer, "`!date` must be an RFC 3339 date"));
                None
            }
        },
        _ => {
            errors.push(invalid(pointer, format!("unknown tag `{tag}`")));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;
    use crate::compile_apple_yaml;

    const TYPES: [&str; 3] = [
        "com.apple.applicationaccess",
        "com.apple.wifi.managed",
        "com.example.unknown",
    ];
    const KEYS: [&str; 4] = ["allowCamera", "maxDistance", "dates", "blob"];
    const VALUES: [&str; 8] = [
        "false",
        "5",
        "8.5",
        "text",
        "!date 2026-01-01T00:00:00Z",
        "!data aGk=",
        "[1, 2]",
        "{a: 1}",
    ];

    fn catalog() -> Catalog {
        let source = serde_json::from_value(serde_json::json!({
            "manifest": {"format": 1, "name": "test", "version": "1.0.0"},
            "definitions": [{
                "id": "apple/com.apple.applicationaccess",
                "kind": "apple_payload",
                "target": "com.apple.applicationaccess",
                "title": "Restrictions",
                "settings": [
                    {"key": "allowCamera", "type": "bool"},
                    {"key": "maxDistance", "type": "real"},
                    {"key": "dates", "type": "array", "items": {"type": "date"}},
                    {"key": "blob", "type": "data"}
                ]
            }]
        }))
        .unwrap();
        Catalog::new([source])
    }

    fn parse(yaml: &str) -> Node {
        let mut diagnostics = Vec::new();
        mttx_source::parse_document(Path::new("policy.yaml"), yaml, &mut diagnostics).unwrap()
    }

    fn policy_yaml(bytes: &[u8]) -> (String, usize) {
        let count = bytes.len().clamp(1, 6);
        let mut yaml = String::from("name: Test\nscope: user\npayloads:\n");
        for position in 0..count {
            let byte = bytes.get(position).copied().unwrap_or(0);
            let next = bytes.get(position + 1).copied().unwrap_or(0);
            let payload_type = TYPES[usize::from(byte) % TYPES.len()];
            let key = KEYS[usize::from(next) % KEYS.len()];
            let value = VALUES[usize::from(byte ^ next) % VALUES.len()];
            yaml.push_str(&format!(
                "  - type: {payload_type}\n    settings:\n      {key}: {value}\n"
            ));
        }
        (yaml, count)
    }

    #[tear_pbt::test]
    fn compiling_twice_gives_identical_bytes(bytes: Vec<u8>) {
        let (yaml, _) = policy_yaml(&bytes);
        let document = parse(&yaml);
        let first = compile_apple_yaml(&document, &catalog(), "com.example.profile");
        let second = compile_apple_yaml(&document, &catalog(), "com.example.profile");
        assert_eq!(first, second);
        assert!(first.is_ok());
    }

    #[tear_pbt::test]
    fn output_has_one_payload_per_entry_with_unique_uuids(bytes: Vec<u8>) {
        let (yaml, count) = policy_yaml(&bytes);
        let document = parse(&yaml);
        let output =
            compile_apple_yaml(&document, &catalog(), "com.example.profile").expect("valid");
        let profile = Value::from_reader_xml(output.as_slice()).expect("plist");
        let root = profile.as_dictionary().unwrap();
        let content = root.get("PayloadContent").unwrap().as_array().unwrap();
        assert_eq!(content.len(), count);
        let uuids: BTreeSet<&str> = content
            .iter()
            .map(|payload| {
                payload
                    .as_dictionary()
                    .unwrap()
                    .get("PayloadUUID")
                    .unwrap()
                    .as_string()
                    .unwrap()
            })
            .collect();
        assert_eq!(uuids.len(), count);
    }

    #[test]
    fn an_integer_becomes_real_when_the_definition_says_real() {
        let document = parse(
            "payloads:\n  - type: com.apple.applicationaccess\n    settings:\n      maxDistance: 5\n",
        );
        let output =
            compile_apple_yaml(&document, &catalog(), "com.example.profile").expect("valid");
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("<real>5</real>"));
    }

    #[test]
    fn repeated_payload_types_get_numbered_identifiers() {
        let document = parse(
            "payloads:\n  - type: com.apple.wifi.managed\n  - type: com.apple.wifi.managed\n",
        );
        let output =
            compile_apple_yaml(&document, &catalog(), "com.example.profile").expect("valid");
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("<string>com.example.profile.com.apple.wifi.managed</string>"));
        assert!(text.contains("<string>com.example.profile.com.apple.wifi.managed.2</string>"));
    }

    #[test]
    fn structural_problems_are_all_reported() {
        let document = parse("scope: nowhere\nextra: 1\npayloads: []\n");
        let errors = compile_apple_yaml(&document, &catalog(), "com.example.profile").unwrap_err();
        let pointers: Vec<&str> = errors.iter().map(|error| error.pointer.as_str()).collect();
        assert!(pointers.contains(&"/scope"));
        assert!(pointers.contains(&"/extra"));
        assert!(pointers.contains(&"/payloads"));
    }
}
