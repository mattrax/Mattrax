//! JSON Schema documents published for editors at https://mattrax.app/schema/.

use std::collections::BTreeMap;

use android_dm_policy::registry::{SettingKind, SettingSpec};
use serde_json::{Map, Value, json};

use crate::SourceConfig;

const SCHEMA_DRAFT: &str = "https://json-schema.org/draft/2020-12/schema";
const SCHEMA_BASE_URL: &str = "https://mattrax.app/schema";

/// Every published schema with the file name it is served under.
pub fn published_schemas() -> Vec<(&'static str, Value)> {
    vec![
        ("mattrax.json", source_config_schema()),
        ("policy-android.json", android_policy_schema()),
        ("policy-apple.json", apple_yaml_policy_schema()),
        ("policy-windows.json", windows_policy_schema()),
        ("apple-declaration.json", apple_declaration_schema()),
        ("definition.json", definition_schema()),
        ("definitions-manifest.json", definitions_manifest_schema()),
    ]
}

/// The JSON Schema for the Mattrax configuration file, including `extends`.
pub fn source_config_schema() -> Value {
    let schema = schemars::schema_for!(SourceConfig).to_value();
    with_meta(
        schema,
        "mattrax.json",
        "Mattrax configuration",
        "The root configuration of a Mattrax tenant. Unknown keys are errors.",
    )
}

/// The JSON Schema for Android policy files (`*.yaml`, `*.yml`, `*.json`).
pub fn android_policy_schema() -> Value {
    let mut properties = Map::new();
    let mut groups: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for spec in android_dm_policy::registry() {
        let schema = setting_schema(spec);
        properties.insert(spec.key.to_owned(), schema.clone());
        if let Some((area, key)) = spec.key.split_once('.') {
            groups
                .entry(area.to_owned())
                .or_default()
                .insert(key.to_owned(), schema);
        }
    }
    for (area, settings) in groups {
        properties.entry(area).or_insert_with(|| {
            json!({
                "type": "object",
                "description": "Settings in this area, written as one object instead of dotted keys.",
                "properties": settings,
                "additionalProperties": true,
            })
        });
    }
    with_meta(
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "type": {
                    "type": "string",
                    "const": "android",
                    "description": "The management platform this policy targets."
                },
                "id": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 128,
                    "description": "A stable identity for this policy when its file is renamed or moved. Defaults to the path relative to mattrax.yaml."
                },
                "conditions": {
                    "type": "object",
                    "description": "Which devices this policy applies to. Every condition must match.",
                    "additionalProperties": true,
                    "properties": {
                        "os_version": {
                            "description": "The Android version, such as >= 13, < 14, 11-13 or >= 12, < 15.",
                            "anyOf": [
                                { "type": "string" },
                                { "type": "number" }
                            ]
                        },
                        "sdk_int": {
                            "description": "The Android API level, with the same comparisons.",
                            "anyOf": [
                                { "type": "string" },
                                { "type": "integer" }
                            ]
                        },
                        "management_mode": {
                            "description": "device_owner, work_profile, or a list of both.",
                            "anyOf": [
                                { "type": "string", "enum": ["device_owner", "work_profile"] },
                                {
                                    "type": "array",
                                    "items": { "type": "string", "enum": ["device_owner", "work_profile"] }
                                }
                            ]
                        },
                        "capabilities": {
                            "description": "Features the device must have, such as play_services, play_store, strongbox or package_installer.",
                            "anyOf": [
                                { "type": "string" },
                                { "type": "array", "items": { "type": "string" } }
                            ]
                        }
                    }
                },
                "payload": {
                    "type": "object",
                    "description": "The settings this policy declares. A grouped setting can be nested or written as one dotted key.",
                    "properties": properties,
                    "additionalProperties": true
                }
            },
            "required": ["type", "payload"]
        }),
        "policy-android.json",
        "Android policy",
        "An Android policy for Mattrax.",
    )
}

/// The JSON Schema for an Apple YAML profile (`*.apple.yaml`).
pub fn apple_yaml_policy_schema() -> Value {
    with_meta(
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "name": {
                    "type": "string",
                    "description": "The profile's display name. Defaults to the file's path."
                },
                "description": { "type": "string" },
                "organization": { "type": "string" },
                "scope": {
                    "type": "string",
                    "enum": ["device", "user"],
                    "description": "Whether the profile applies to the device or each user."
                },
                "payloads": {
                    "type": "array",
                    "minItems": 1,
                    "description": "One or more Apple payloads in this profile.",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "type": {
                                "type": "string",
                                "description": "The Apple payload type, such as com.apple.applicationaccess."
                            },
                            "name": { "type": "string" },
                            "settings": {
                                "type": "object",
                                "description": "The settings for this payload, using the keys Apple documents for its type.",
                                "additionalProperties": true
                            }
                        },
                        "required": ["type"]
                    }
                }
            },
            "required": ["payloads"]
        }),
        "policy-apple.json",
        "Apple YAML profile",
        "An Apple configuration profile written as YAML for Mattrax.",
    )
}

/// The JSON Schema for a Windows policy (`*.windows.yaml`).
pub fn windows_policy_schema() -> Value {
    with_meta(
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "scope": {
                    "type": "string",
                    "enum": ["device", "user"],
                    "description": "Whether the settings apply to the device or each user. Defaults to device."
                },
                "settings": {
                    "type": "object",
                    "description": "Settings keyed by their CSP path, without ./Device/Vendor/MSFT or ./User/Vendor/MSFT.",
                    "additionalProperties": {
                        "anyOf": [
                            { "type": "boolean" },
                            { "type": "number" },
                            { "type": "string" }
                        ]
                    }
                },
                "declared": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "scenario": { "type": "string" }
                    },
                    "required": ["scenario"],
                    "description": "Send the settings as a declared configuration instead of individual commands."
                }
            },
            "required": ["settings"]
        }),
        "policy-windows.json",
        "Windows policy",
        "A Windows policy for Mattrax.",
    )
}

/// The JSON Schema for an Apple declaration.
pub fn apple_declaration_schema() -> Value {
    with_meta(
        json!({
            "type": "object",
            "properties": {
                "Type": {
                    "type": "string",
                    "description": "The Apple declaration type, such as com.apple.configuration.passcode.settings."
                },
                "Payload": {
                    "description": "The declaration's payload, using the keys Apple documents for its type."
                },
                "type": { "type": "string", "description": "The lowercase spelling of Type." },
                "payload": { "description": "The lowercase spelling of Payload." }
            },
            "anyOf": [
                { "required": ["Type", "Payload"] },
                { "required": ["type", "payload"] }
            ]
        }),
        "apple-declaration.json",
        "Apple declaration",
        "An Apple declarative device management declaration for Mattrax.",
    )
}

fn definition_schema() -> Value {
    with_meta(
        mttx_definitions::definition_schema(),
        "definition.json",
        "Mattrax definition",
        "One definition in a definition source: an Apple payload or declaration, Windows CSP, Android setting or app configuration, or Mattrax configuration setting.",
    )
}

fn definitions_manifest_schema() -> Value {
    with_meta(
        mttx_definitions::manifest_schema(),
        "definitions-manifest.json",
        "Mattrax definitions manifest",
        "The definitions.yaml manifest at the root of a definition source.",
    )
}

fn with_meta(mut schema: Value, file: &str, title: &str, description: &str) -> Value {
    let Some(object) = schema.as_object_mut() else {
        return schema;
    };
    object.insert("$schema".to_owned(), json!(SCHEMA_DRAFT));
    object.insert("$id".to_owned(), json!(format!("{SCHEMA_BASE_URL}/{file}")));
    object.insert("title".to_owned(), json!(title));
    object.insert("description".to_owned(), json!(description));
    schema
}

fn setting_schema(spec: &SettingSpec) -> Value {
    let mut schema = match spec.kind {
        SettingKind::Bool => json!({ "type": "boolean" }),
        SettingKind::Enum => json!({ "type": "string", "enum": spec.values }),
        SettingKind::UInt => match spec.range {
            Some((min, max)) => {
                json!({ "type": "integer", "minimum": min, "maximum": max })
            }
            None => json!({ "type": "integer", "minimum": 0 }),
        },
        SettingKind::Strings => json!({
            "type": "array",
            "items": { "type": "string" }
        }),
        SettingKind::Networks | SettingKind::Grants => json!({ "type": "array" }),
        SettingKind::Map => json!({ "type": "object" }),
        SettingKind::Json => json!({}),
    };
    if let Some(object) = schema.as_object_mut() {
        object.insert("description".to_owned(), json!(spec.description));
    }
    schema
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "the test reads and, when updating, writes checked-in schema files"
    )]

    use std::path::PathBuf;

    use super::published_schemas;

    #[test]
    fn published_schemas_match_the_files_on_the_landing_site() {
        let directory =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../apps/landing/public/schema");
        let update = std::env::var_os("MATTRAX_UPDATE_SCHEMAS").is_some();
        if update {
            std::fs::create_dir_all(&directory).expect("create schema directory");
        }
        let schemas = published_schemas();
        for (name, schema) in &schemas {
            let mut rendered = serde_json::to_string_pretty(schema).expect("render schema");
            rendered.push('\n');
            let path = directory.join(name);
            if update {
                std::fs::write(&path, &rendered).expect("write schema");
            } else {
                let committed = std::fs::read_to_string(&path).unwrap_or_default();
                assert_eq!(
                    committed,
                    rendered,
                    "{} is out of date; run MATTRAX_UPDATE_SCHEMAS=1 cargo test -p mttx-config-schema --features schema published_schemas_match_the_files_on_the_landing_site",
                    path.display()
                );
            }
        }
        let mut files: Vec<String> = std::fs::read_dir(&directory)
            .expect("schema directory")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        files.sort();
        let mut expected: Vec<String> =
            schemas.iter().map(|(name, _)| (*name).to_owned()).collect();
        expected.sort();
        assert_eq!(files, expected);
    }
}
