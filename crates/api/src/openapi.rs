//! Document-level cleanup of the generated OpenAPI schemas.
//!
//! `specta-serde` documents a type twice when its request and response shapes differ: `<Name>_Deserialize`
//! for what clients send and `<Name>_Serialize` for what the server returns. The two describe the same type,
//! so this transform collapses each pair into one `<Name>` component and points every reference at it.
//! An error enum is documented as a wrapper that holds one of the two twins; the error transform replaces the
//! wrapper with the collapsed union, so each error response references the variants themselves.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

const SCHEMA_REF: &str = "#/components/schemas/";

/// Collapses every phase twin in the document into one component per type.
///
/// Each `<Name>_Deserialize` and `<Name>_Serialize` pair becomes a `<Name>` component taken from its
/// `_Deserialize` shape (or its `_Serialize` shape when only that exists). Nullable alternatives are dropped,
/// so optional fields keep their place in `required` and read as their plain type, and every `$ref` in the
/// document points at the plain names. Components that are not phase twins are left as generated.
///
/// Registered as an `OpenAPI::Transform` on the router, so it runs on the finished document.
pub fn collapse_phase_twins(document: &mut Value) {
    let Some(components) = document
        .pointer_mut("/components/schemas")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let bases = twin_bases(components);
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

/// The base name of every phase twin among the components.
fn twin_bases(components: &Map<String, Value>) -> BTreeSet<String> {
    components
        .keys()
        .filter_map(|name| twin_base(name))
        .map(str::to_owned)
        .collect()
}

fn twin_base(name: &str) -> Option<&str> {
    name.strip_suffix("_Serialize")
        .or_else(|| name.strip_suffix("_Deserialize"))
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
