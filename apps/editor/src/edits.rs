//! Pointers into policy documents, and the edits that address them. The text
//! is changed by `mttx_policy::apply_edit`, which keeps YAML comments and layout.

use mttx_policy::Edit;
use serde_json::{Map, Value};

/// Appends `value` to the list at `pointer`, creating the list when it is missing.
pub fn push(json: &Value, pointer: &str, value: Value) -> Edit {
    match json.pointer(pointer) {
        Some(Value::Array(_)) => Edit::Push {
            pointer: pointer.to_owned(),
            value,
        },
        _ => {
            let (parent, key) = split_last(pointer);
            Edit::Insert {
                pointer: parent,
                key,
                value: Value::Array(vec![value]),
            }
        }
    }
}

/// Inserts `value` at `pointer`, creating the maps between the deepest existing ancestor and it.
pub fn insert_path(json: &Value, pointer: &str, value: Value) -> Edit {
    let segments = segments(pointer);
    for index in (0..segments.len()).rev() {
        let parent = pointer_of(&segments[..index]);
        if json
            .pointer(&parent)
            .is_some_and(|found| found.is_object() || found.is_array())
        {
            let mut nested = value;
            for key in segments[index + 1..].iter().rev() {
                let mut map = Map::new();
                map.insert(key.clone(), nested);
                nested = Value::Object(map);
            }
            return Edit::Insert {
                pointer: parent,
                key: segments[index].clone(),
                value: nested,
            };
        }
    }
    Edit::Replace {
        pointer: String::new(),
        value,
    }
}

/// A JSON pointer to `key` inside `base`.
pub fn child(base: &str, key: &str) -> String {
    format!("{base}/{}", key.replace('~', "~0").replace('/', "~1"))
}

pub fn segments(pointer: &str) -> Vec<String> {
    if pointer.is_empty() {
        return Vec::new();
    }
    pointer
        .split('/')
        .skip(1)
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
        .collect()
}

fn pointer_of(segments: &[String]) -> String {
    segments
        .iter()
        .fold(String::new(), |pointer, segment| child(&pointer, segment))
}

fn split_last(pointer: &str) -> (String, String) {
    let segments = segments(pointer);
    match segments.split_last() {
        Some((last, rest)) => (pointer_of(rest), last.clone()),
        None => (String::new(), String::new()),
    }
}
