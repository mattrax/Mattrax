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

const TAG_ORDER: [&str; 11] = [
    "Tenants",
    "Deployments",
    "Secrets",
    "Domains",
    "Devices",
    "Audit",
    "Apple",
    "Auth",
    "OAuth",
    "Protocol",
    "Internal",
];

/// Puts the document's tags in the order of [`TAG_ORDER`], so the API's sidebar lists its groups the same way every time.
/// A tag that `TAG_ORDER` doesn't name goes after the ones it does.
///
/// Registered as an `OpenAPI::Transform` on the router, so it runs on the finished document.
pub fn order_tags(document: &mut Value) {
    let Some(tags) = document.get_mut("tags").and_then(Value::as_array_mut) else {
        return;
    };
    tags.sort_by_key(|tag| {
        tag.get("name")
            .and_then(Value::as_str)
            .and_then(|name| TAG_ORDER.iter().position(|ordered| *ordered == name))
            .unwrap_or(TAG_ORDER.len())
    });
}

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

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Leaves the operations marked `x-mattrax-internal` out of a document, then the path items, tags and schemas the rest
/// of it no longer uses. The public API document is the full document with this applied.
///
/// Registered as an `OpenAPI::Transform` on the router that generates the public document.
pub fn hide_internal(document: &mut Value) {
    let Some(root) = document.as_object_mut() else {
        return;
    };
    if let Some(paths) = root.get_mut("paths").and_then(Value::as_object_mut) {
        for item in paths.values_mut().filter_map(Value::as_object_mut) {
            item.retain(|method, operation| !is_internal_operation(method, operation));
        }
        paths.retain(|_, item| {
            item.as_object()
                .is_some_and(|item| item.keys().any(|key| METHODS.contains(&key.as_str())))
        });
    }
    prune_tags(root);
    prune_schemas(root);
}

fn is_internal_operation(method: &str, operation: &Value) -> bool {
    METHODS.contains(&method) && operation.get("x-mattrax-internal") == Some(&Value::Bool(true))
}

fn prune_tags(root: &mut Map<String, Value>) {
    let used: BTreeSet<String> = root
        .get("paths")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::values)
        .filter_map(Value::as_object)
        .flat_map(Map::values)
        .filter_map(|operation| operation.get("tags")?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if let Some(tags) = root.get_mut("tags").and_then(Value::as_array_mut) {
        tags.retain(|tag| {
            tag.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| used.contains(name))
        });
    }
}

fn prune_schemas(root: &mut Map<String, Value>) {
    let reachable = reachable_schemas(root);
    if let Some(schemas) = root
        .get_mut("components")
        .and_then(|components| components.get_mut("schemas"))
        .and_then(Value::as_object_mut)
    {
        schemas.retain(|name, _| reachable.contains(name));
    }
}

/// The schemas a document refers to from anywhere but `components/schemas`, and then from those in turn.
fn reachable_schemas(root: &Map<String, Value>) -> BTreeSet<String> {
    let components = root.get("components").and_then(Value::as_object);
    let mut pending = Vec::new();
    for (_, value) in root.iter().filter(|(key, _)| key.as_str() != "components") {
        schema_refs(value, &mut pending);
    }
    for (_, value) in components
        .into_iter()
        .flatten()
        .filter(|(key, _)| key.as_str() != "schemas")
    {
        schema_refs(value, &mut pending);
    }
    let schemas = components
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object);
    let mut reachable = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if reachable.contains(&name) {
            continue;
        }
        if let Some(schema) = schemas.and_then(|schemas| schemas.get(&name)) {
            schema_refs(schema, &mut pending);
        }
        reachable.insert(name);
    }
    reachable
}

fn schema_refs(value: &Value, names: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let Some(name) = map
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|reference| reference.strip_prefix(SCHEMA_REF))
            {
                names.push(name.to_owned());
            }
            for child in map.values() {
                schema_refs(child, names);
            }
        }
        Value::Array(items) => {
            for item in items {
                schema_refs(item, names);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::hide_internal;

    #[test]
    fn internal_operations_and_what_only_they_use_are_left_out() {
        let mut document = json!({
            "tags": [{ "name": "Auth" }, { "name": "Internal" }],
            "paths": {
                "/auth/providers": {
                    "get": {
                        "operationId": "getAuthProviders",
                        "tags": ["Auth"],
                        "responses": { "200": { "$ref": "#/components/schemas/Providers" } }
                    }
                },
                "/internal/handoffs/{handoff}": {
                    "parameters": [],
                    "get": {
                        "operationId": "getHandoff",
                        "tags": ["Internal"],
                        "x-mattrax-internal": true,
                        "responses": { "200": { "$ref": "#/components/schemas/Handoff" } }
                    }
                }
            },
            "components": {
                "schemas": {
                    "Providers": { "properties": { "name": { "$ref": "#/components/schemas/Name" } } },
                    "Handoff": { "properties": { "name": { "$ref": "#/components/schemas/Name" } } },
                    "Name": { "type": "string" },
                    "Orphan": { "type": "string" }
                }
            }
        });

        hide_internal(&mut document);

        assert_eq!(
            document,
            json!({
                "tags": [{ "name": "Auth" }],
                "paths": {
                    "/auth/providers": {
                        "get": {
                            "operationId": "getAuthProviders",
                            "tags": ["Auth"],
                            "responses": { "200": { "$ref": "#/components/schemas/Providers" } }
                        }
                    }
                },
                "components": {
                    "schemas": {
                        "Providers": { "properties": { "name": { "$ref": "#/components/schemas/Name" } } },
                        "Name": { "type": "string" }
                    }
                }
            })
        );
    }
}
