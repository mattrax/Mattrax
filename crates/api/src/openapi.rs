//! Document-level cleanup of the OpenAPI schemas for the tenant configuration and the typed errors.
//!
//! The configuration is one type graph, and `specta-serde` documents each of its types twice when
//! the request and response shapes differ: `<Name>_Deserialize` for what clients send and
//! `<Name>_Serialize` for what the server returns. The two describe the same configuration, so
//! this transform collapses each pair into one `<Name>` component and points every reference at it.
//! An error enum is documented as a wrapper that holds one of the two twins; the wrapper is replaced
//! by the collapsed union, so each error response references the variants themselves.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

const SCHEMA_REF: &str = "#/components/schemas/";

/// The components whose phase twins make up the tenant configuration, and every type reachable from them.
const CONFIG_ROOTS: [&str; 2] = ["ResolvedConfig_Serialize", "ResolvedConfig_Deserialize"];

/// Collapses the phase twins of the tenant configuration and of the typed errors into one component per type.
///
/// Every type reachable from `ResolvedConfig` or an error enum gets a component named after the type,
/// taken from its `_Deserialize` shape (or its `_Serialize` shape when only that exists). Optional fields
/// lose their explicit `null` alternative and keep their place in `required`, and every `$ref` in the
/// document points at the plain names. Other twins are left as generated.
///
/// Registered as an `OpenAPI::Transform` on the router, so it runs on the finished document.
pub fn collapse_config_twins(document: &mut Value) {
    let Some(components) = document
        .pointer_mut("/components/schemas")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let bases = config_bases(components);
    let renames: BTreeMap<String, String> = bases
        .iter()
        .flat_map(|base| {
            [
                (format!("{base}_Serialize"), base.clone()),
                (format!("{base}_Deserialize"), base.clone()),
            ]
        })
        .collect();
    let canonical: Vec<(String, Value)> = bases
        .iter()
        .filter_map(|base| {
            let twin = components
                .get(&format!("{base}_Deserialize"))
                .or_else(|| components.get(&format!("{base}_Serialize")))?;
            let mut schema = twin.clone();
            drop_nullable_alternatives(&mut schema);
            rename_refs(&mut schema, &renames);
            if let Some(object) = schema.as_object_mut() {
                object.insert("title".into(), json!(base));
                if let Some(description) = components
                    .get(base)
                    .and_then(|wrapper| wrapper.get("description"))
                {
                    object.insert("description".into(), description.clone());
                }
            }
            Some((base.clone(), schema))
        })
        .collect();
    components.retain(|name, _| !renames.contains_key(name));
    components.extend(canonical);
    rename_refs(document, &renames);
}

/// The base names of every phase twin reachable from the configuration roots.
fn config_bases(components: &Map<String, Value>) -> BTreeSet<String> {
    let mut bases = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut pending: Vec<String> = CONFIG_ROOTS.iter().map(|root| (*root).to_owned()).collect();
    pending.extend(twin_wrappers(components));
    while let Some(name) = pending.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        if let Some(base) = twin_base(&name) {
            bases.insert(base.to_owned());
        }
        if let Some(schema) = components.get(&name) {
            let mut referenced = BTreeSet::new();
            collect_refs(schema, &mut referenced);
            pending.extend(referenced);
        }
    }
    bases
}

/// The components that wrap a pair of phase twins as a choice between them, as error enums are documented.
fn twin_wrappers(components: &Map<String, Value>) -> Vec<String> {
    components
        .iter()
        .filter(|(_, schema)| {
            let Some(choices) = schema.get("oneOf").and_then(Value::as_array) else {
                return false;
            };
            choices.len() == 2
                && choices.iter().all(|choice| {
                    choice
                        .get("properties")
                        .and_then(Value::as_object)
                        .is_some_and(|properties| {
                            properties.len() == 1
                                && (properties.contains_key("Serialize")
                                    || properties.contains_key("Deserialize"))
                        })
                })
        })
        .map(|(name, _)| name.clone())
        .collect()
}

fn twin_base(name: &str) -> Option<&str> {
    name.strip_suffix("_Serialize")
        .or_else(|| name.strip_suffix("_Deserialize"))
}

fn collect_refs(value: &Value, referenced: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(name) = map
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|reference| reference.strip_prefix(SCHEMA_REF))
            {
                referenced.insert(name.to_owned());
            }
            for child in map.values() {
                collect_refs(child, referenced);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_refs(item, referenced);
            }
        }
        _ => {}
    }
}

fn rename_refs(value: &mut Value, renames: &BTreeMap<String, String>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get_mut("$ref") {
                let renamed = reference
                    .strip_prefix(SCHEMA_REF)
                    .and_then(|name| renames.get(name));
                if let Some(base) = renamed {
                    *reference = format!("{SCHEMA_REF}{base}");
                }
            }
            for child in map.values_mut() {
                rename_refs(child, renames);
            }
        }
        Value::Array(items) => {
            for item in items {
                rename_refs(item, renames);
            }
        }
        _ => {}
    }
}

/// Replaces every `anyOf: [X, {"type": "null"}]` with `X`, keeping the sibling keywords such as `description`.
fn drop_nullable_alternatives(value: &mut Value) {
    if let Value::Object(map) = value
        && let Some(inner) = nullable_alternative(map)
    {
        map.remove("anyOf");
        if let Value::Object(inner) = inner {
            for (key, child) in inner {
                map.entry(key).or_insert(child);
            }
        }
    }
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                drop_nullable_alternatives(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                drop_nullable_alternatives(item);
            }
        }
        _ => {}
    }
}

fn nullable_alternative(map: &Map<String, Value>) -> Option<Value> {
    let [first, second] = map.get("anyOf")?.as_array()?.as_slice() else {
        return None;
    };
    let null = json!({ "type": "null" });
    match (first == &null, second == &null) {
        (false, true) => Some(first.clone()),
        (true, false) => Some(second.clone()),
        _ => None,
    }
}
