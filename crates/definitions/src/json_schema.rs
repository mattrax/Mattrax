//! Settings derived from a JSON Schema, so a Rust type that derives `JsonSchema`
//! can be described as a definition without writing its settings by hand.

use serde_json::{Map, Value, json};

use crate::check::{same_value, value_error};
use crate::model::{Availability, Choice, Setting, ValueType};

/// The settings of a JSON Schema object: one per property, in order.
///
/// Constraints the definition format can't express are dropped, and anything
/// without a usable type becomes an `any` setting, so the result passes
/// `check_definition` for any schema.
pub fn settings_from_json_schema(schema: &Value) -> Vec<Setting> {
    let mut converter = Converter {
        root: schema,
        stack: Vec::new(),
    };
    let root = converter.resolve(schema);
    converter.properties(&root)
}

struct Converter<'a> {
    root: &'a Value,
    /// References being expanded, so a recursive schema stops at its first repeat.
    stack: Vec<String>,
}

impl Converter<'_> {
    fn properties(&mut self, schema: &Map<String, Value>) -> Vec<Setting> {
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
            return Vec::new();
        };
        properties
            .iter()
            .filter(|(key, _)| !key.is_empty())
            .map(|(key, property)| self.setting(key, property, required.contains(&key.as_str())))
            .collect()
    }

    fn setting(&mut self, key: &str, schema: &Value, required: bool) -> Setting {
        let depth = self.stack.len();
        let schema = self.resolve(schema);
        let mut setting = Setting {
            key: key.to_owned(),
            value_type: ValueType::Any,
            title: None,
            description: text(&schema, "description"),
            required,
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
        };

        match value_type(&schema).as_deref() {
            Some("object") => {
                setting.value_type = ValueType::Dict;
                setting.settings = self.properties(&schema);
            }
            Some("array") => {
                setting.value_type = ValueType::Array;
                let items = schema.get("items").unwrap_or(&Value::Null);
                setting.items = Some(Box::new(self.setting("", items, false)));
                setting.min_length = length(&schema, "minItems");
                setting.max_length = length(&schema, "maxItems");
            }
            Some("string") => {
                setting.value_type = ValueType::String;
                setting.min_length = length(&schema, "minLength");
                setting.max_length = length(&schema, "maxLength");
                setting.pattern = schema
                    .get("pattern")
                    .and_then(Value::as_str)
                    .filter(|pattern| regex::Regex::new(pattern).is_ok())
                    .map(str::to_owned);
            }
            Some("integer") => {
                setting.value_type = ValueType::Int;
                (setting.min, setting.max) = bounds(&schema, true);
            }
            Some("number") => {
                setting.value_type = ValueType::Real;
                (setting.min, setting.max) = bounds(&schema, false);
            }
            Some("boolean") => setting.value_type = ValueType::Bool,
            _ => {}
        }

        if matches!(setting.min_length.zip(setting.max_length), Some((min, max)) if min > max) {
            setting.max_length = None;
        }

        setting.values = choices(&setting, &schema);
        setting.default = schema
            .get("default")
            .filter(|default| {
                value_error(&setting, default).is_none()
                    && (setting.values.is_empty()
                        || setting
                            .values
                            .iter()
                            .any(|choice| same_value(&choice.value, default)))
            })
            .cloned();

        self.stack.truncate(depth);
        setting
    }

    /// The schema with references, `allOf` and nullable or single-shape `anyOf`
    /// and `oneOf` folded in. Pushes the references it follows onto the stack;
    /// the caller truncates it.
    fn resolve(&mut self, schema: &Value) -> Map<String, Value> {
        let Some(mut current) = schema.as_object().cloned() else {
            return Map::new();
        };
        loop {
            if let Some(reference) = current
                .remove("$ref")
                .and_then(|reference| reference.as_str().map(str::to_owned))
            {
                if self.stack.contains(&reference) {
                    return Map::new();
                }
                let Some(target) = self
                    .root
                    .pointer(reference.strip_prefix('#').unwrap_or(&reference))
                    .and_then(Value::as_object)
                    .cloned()
                else {
                    return Map::new();
                };
                self.stack.push(reference);
                current = merge(target, current);
                continue;
            }

            if let Some(parts) = current.remove("allOf").and_then(into_array) {
                let mut base = Map::new();
                for part in &parts {
                    base = merge(base, self.resolve(part));
                }
                current = merge(base, current);
                continue;
            }

            let variants = ["anyOf", "oneOf"]
                .into_iter()
                .find_map(|keyword| current.remove(keyword).and_then(into_array));
            if let Some(variants) = variants {
                let shapes: Vec<Value> = variants
                    .into_iter()
                    .filter(|variant| !is_null(variant))
                    .collect();
                if let [only] = shapes.as_slice() {
                    current = merge(only.as_object().cloned().unwrap_or_default(), current);
                    continue;
                }
                if !shapes.is_empty() && shapes.iter().all(is_constant) {
                    let constants = shapes.iter().filter_map(constant).collect();
                    current.insert("enum".to_owned(), Value::Array(constants));
                    continue;
                }
            }
            return current;
        }
    }
}

fn merge(mut base: Map<String, Value>, top: Map<String, Value>) -> Map<String, Value> {
    for (key, value) in top {
        base.insert(key, value);
    }
    base
}

fn into_array(value: Value) -> Option<Vec<Value>> {
    match value {
        Value::Array(items) => Some(items),
        _ => None,
    }
}

fn is_null(schema: &Value) -> bool {
    schema.get("type") == Some(&json!("null"))
}

fn is_constant(schema: &Value) -> bool {
    constant(schema).is_some()
}

fn constant(schema: &Value) -> Option<Value> {
    schema
        .get("const")
        .cloned()
        .or_else(|| match schema.get("enum").and_then(Value::as_array) {
            Some(values) if values.len() == 1 => values.first().cloned(),
            _ => None,
        })
}

fn text(schema: &Map<String, Value>, key: &str) -> Option<String> {
    schema.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn length(schema: &Map<String, Value>, key: &str) -> Option<u64> {
    schema.get(key).and_then(Value::as_u64)
}

fn bounds(schema: &Map<String, Value>, whole: bool) -> (Option<f64>, Option<f64>) {
    let mut min = schema.get("minimum").and_then(Value::as_f64);
    let mut max = schema.get("maximum").and_then(Value::as_f64);
    if whole {
        min = min.map(f64::ceil);
        max = max.map(f64::floor);
    }
    match (min, max) {
        (Some(min), Some(max)) if min > max => (None, None),
        bounds => bounds,
    }
}

/// The type a schema describes, or `None` when it has none usable.
fn value_type(schema: &Map<String, Value>) -> Option<String> {
    match schema.get("type") {
        Some(Value::String(name)) => Some(name.clone()),
        Some(Value::Array(names)) => {
            let mut others = names.iter().filter(|name| name.as_str() != Some("null"));
            match (others.next().and_then(Value::as_str), others.next()) {
                (Some(only), None) => Some(only.to_owned()),
                _ => None,
            }
        }
        Some(_) => None,
        None if schema.contains_key("properties") => Some("object".to_owned()),
        None => schema
            .get("enum")
            .and_then(Value::as_array)
            .and_then(|values| enum_type(values)),
    }
}

fn enum_type(values: &[Value]) -> Option<String> {
    let name = if values.iter().all(Value::is_string) {
        "string"
    } else if values.iter().all(|value| value.is_i64() || value.is_u64()) {
        "integer"
    } else if values.iter().all(Value::is_number) {
        "number"
    } else if values.iter().all(Value::is_boolean) {
        "boolean"
    } else {
        return None;
    };
    Some(name.to_owned())
}

fn choices(setting: &Setting, schema: &Map<String, Value>) -> Vec<Choice> {
    if !matches!(
        setting.value_type,
        ValueType::Int | ValueType::Real | ValueType::String
    ) {
        return Vec::new();
    }
    let mut choices: Vec<Choice> = Vec::new();
    for option in schema
        .get("enum")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let duplicate = choices
            .iter()
            .any(|choice| same_value(&choice.value, option));
        if duplicate || value_error(setting, option).is_some() {
            continue;
        }
        choices.push(Choice {
            value: option.clone(),
            title: None,
        });
    }
    choices
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::check_definition;
    use crate::model::{Definition, DefinitionKind};

    struct Bytes<'a> {
        bytes: &'a [u8],
        next: usize,
    }

    impl Bytes<'_> {
        fn byte(&mut self) -> u8 {
            let byte = self.bytes.get(self.next).copied().unwrap_or(0);
            self.next += 1;
            byte
        }

        fn number(&mut self) -> i64 {
            i64::from(self.byte()) - 64
        }
    }

    fn schema(bytes: &mut Bytes, depth: u8) -> Value {
        let kind = bytes.byte() % if depth < 3 { 10 } else { 7 };
        match kind {
            0 => {
                let (min, max) = (bytes.byte() % 8, bytes.byte() % 8);
                json!({"type": "string", "minLength": min, "maxLength": max, "default": "ab"})
            }
            1 => {
                let (min, max, default) = (bytes.number(), bytes.number(), bytes.number());
                json!({"type": "integer", "minimum": min, "maximum": max, "default": default})
            }
            2 => {
                let (min, max) = (bytes.number(), bytes.number());
                json!({"type": "number", "minimum": min, "maximum": max, "default": min})
            }
            3 => json!({"type": "boolean", "default": bytes.byte() % 2 == 0}),
            4 => {
                let items = schema(bytes, depth + 1);
                let (min, max) = (bytes.byte() % 4, bytes.byte() % 4);
                json!({"type": "array", "items": items, "minItems": min, "maxItems": max})
            }
            5 => {
                let inner = schema(bytes, depth + 1);
                json!({"anyOf": [inner, {"type": "null"}]})
            }
            6 => json!({"type": "string", "enum": ["a", "b", "a", 3], "default": "c"}),
            _ => object(bytes, depth),
        }
    }

    fn object(bytes: &mut Bytes, depth: u8) -> Value {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for _ in 0..bytes.byte() % 4 {
            let name = format!("p{}", bytes.byte() % 5);
            let property = schema(bytes, depth + 1);
            if bytes.byte() % 2 == 0 {
                required.push(name.clone());
            }
            properties.insert(name, property);
        }
        json!({"type": "object", "properties": properties, "required": required, "description": "An object."})
    }

    #[tear_pbt::test]
    fn converted_schemas_pass_definition_checks(bytes: Vec<u8>) {
        let root = object(
            &mut Bytes {
                bytes: &bytes,
                next: 0,
            },
            0,
        );
        let definition = Definition {
            id: "test/schema".to_owned(),
            kind: DefinitionKind::MattraxConfig,
            target: "test.yaml".to_owned(),
            title: "Test".to_owned(),
            description: None,
            documentation: None,
            availability: Default::default(),
            settings: settings_from_json_schema(&root),
        };
        let problems = check_definition(&definition);
        assert!(problems.is_empty(), "{problems:?}");
    }
}
