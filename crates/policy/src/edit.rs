//! Applying an [`Edit`] to a policy document.
//!
//! YAML is edited in place: only the bytes an edit touches change, so comments
//! and everything else stay as written. JSON is pretty-printed with two spaces,
//! and an Apple profile is written as XML without its signature.

use std::io::Cursor;
use std::ops::Range;
use std::path::Path;

use mttx_source::{MapEntry, Node, NodeKind, parse_document};
use serde_json::Value;

use crate::document::DocumentKind;
use crate::lint::Edit;
use crate::plist_node::{parse_plist, unwrap_signed};

/// Applies `edit` to a policy document of `kind` and returns the new text.
pub fn apply_edit(kind: DocumentKind, text: &str, edit: &Edit) -> Result<String, String> {
    match kind {
        DocumentKind::AppleProfile => apply_profile(text.as_bytes(), edit),
        DocumentKind::AppleYaml
        | DocumentKind::AppleDeclaration
        | DocumentKind::WindowsPolicy
        | DocumentKind::AndroidPolicy => {
            let json = text
                .trim_start()
                .starts_with(['{', '['])
                .then(|| serde_json::from_str::<Value>(text).ok())
                .flatten();
            match json {
                Some(mut value) => {
                    apply_tree(&mut value, edit)?;
                    let mut text =
                        serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
                    text.push('\n');
                    Ok(text)
                }
                None => apply_yaml(text, edit),
            }
        }
    }
}

fn apply_profile(bytes: &[u8], edit: &Edit) -> Result<String, String> {
    let content = unwrap_signed(bytes)?.unwrap_or_else(|| bytes.to_vec());
    parse_plist(Path::new("profile.mobileconfig"), &content).map_err(|diagnostics| {
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.issue.message.clone())
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    let mut root =
        plist::Value::from_reader(Cursor::new(&content)).map_err(|error| error.to_string())?;
    apply_tree(&mut root, edit)?;
    let mut out = Vec::new();
    root.to_writer_xml(&mut out)
        .map_err(|error| error.to_string())?;
    String::from_utf8(out).map_err(|error| error.to_string())
}

/// A document that can be edited by pointer: JSON or property list values.
trait Tree: Sized {
    fn from_json(value: &Value) -> Result<Self, String>;
    fn child(&mut self, segment: &str) -> Option<&mut Self>;
    fn insert_child(&mut self, key: &str, value: Self) -> Result<(), String>;
    fn remove_child(&mut self, segment: &str) -> Result<(), String>;
    fn rename_child(&mut self, key: &str, to: &str) -> Result<(), String>;
    fn push_child(&mut self, value: Self) -> Result<(), String>;
}

fn apply_tree<T: Tree>(root: &mut T, edit: &Edit) -> Result<(), String> {
    match edit {
        Edit::Replace { pointer, value } => {
            *locate(root, &segments(pointer)?)? = T::from_json(value)?;
            Ok(())
        }
        Edit::RenameKey { pointer, key } => {
            let (parent, last) = split(pointer)?;
            locate(root, &parent)?.rename_child(&last, key)
        }
        Edit::Insert {
            pointer,
            key,
            value,
        } => locate(root, &segments(pointer)?)?.insert_child(key, T::from_json(value)?),
        Edit::Remove { pointer } => {
            let (parent, last) = split(pointer)?;
            locate(root, &parent)?.remove_child(&last)
        }
        Edit::Push { pointer, value } => {
            locate(root, &segments(pointer)?)?.push_child(T::from_json(value)?)
        }
    }
}

fn locate<'a, T: Tree>(root: &'a mut T, segments: &[String]) -> Result<&'a mut T, String> {
    let mut node = root;
    for segment in segments {
        node = node
            .child(segment)
            .ok_or_else(|| format!("nothing at `{segment}`"))?;
    }
    Ok(node)
}

fn index(segment: &str) -> Option<usize> {
    segment.parse().ok()
}

impl Tree for Value {
    fn from_json(value: &Value) -> Result<Self, String> {
        Ok(value.clone())
    }

    fn child(&mut self, segment: &str) -> Option<&mut Self> {
        match self {
            Value::Object(map) => map.get_mut(segment),
            Value::Array(items) => items.get_mut(index(segment)?),
            _ => None,
        }
    }

    fn insert_child(&mut self, key: &str, value: Self) -> Result<(), String> {
        let Value::Object(map) = self else {
            return Err(format!("can't add `{key}` to a value that isn't a map"));
        };
        if map.contains_key(key) {
            return Err(format!("`{key}` already exists"));
        }
        map.insert(key.to_owned(), value);
        Ok(())
    }

    fn remove_child(&mut self, segment: &str) -> Result<(), String> {
        match self {
            Value::Object(map) => map
                .remove(segment)
                .map(drop)
                .ok_or_else(|| format!("nothing at `{segment}`")),
            Value::Array(items) => {
                let index = index(segment).filter(|index| *index < items.len());
                let index = index.ok_or_else(|| format!("nothing at `{segment}`"))?;
                items.remove(index);
                Ok(())
            }
            _ => Err(format!("nothing at `{segment}` to remove")),
        }
    }

    fn rename_child(&mut self, key: &str, to: &str) -> Result<(), String> {
        let Value::Object(map) = self else {
            return Err(format!("`{key}` isn't a map key"));
        };
        if !map.contains_key(key) {
            return Err(format!("nothing at `{key}`"));
        }
        if map.contains_key(to) {
            return Err(format!("`{to}` already exists"));
        }
        let entries = std::mem::take(map);
        *map = entries
            .into_iter()
            .map(|(name, value)| (if name == key { to.to_owned() } else { name }, value))
            .collect();
        Ok(())
    }

    fn push_child(&mut self, value: Self) -> Result<(), String> {
        let Value::Array(items) = self else {
            return Err("can only add to a list".to_owned());
        };
        items.push(value);
        Ok(())
    }
}

impl Tree for plist::Value {
    fn from_json(value: &Value) -> Result<Self, String> {
        Ok(match value {
            Value::Null => return Err("a property list has no null value".to_owned()),
            Value::Bool(value) => plist::Value::Boolean(*value),
            Value::Number(number) => match number.as_i64() {
                Some(integer) => plist::Value::Integer(integer.into()),
                None => plist::Value::Real(number.as_f64().unwrap_or_default()),
            },
            Value::String(text) => plist::Value::String(text.clone()),
            Value::Array(items) => plist::Value::Array(
                items
                    .iter()
                    .map(Self::from_json)
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(map) => {
                let mut dictionary = plist::Dictionary::new();
                for (key, value) in map {
                    dictionary.insert(key.clone(), Self::from_json(value)?);
                }
                plist::Value::Dictionary(dictionary)
            }
        })
    }

    fn child(&mut self, segment: &str) -> Option<&mut Self> {
        match self {
            plist::Value::Dictionary(dictionary) => dictionary.get_mut(segment),
            plist::Value::Array(items) => items.get_mut(index(segment)?),
            _ => None,
        }
    }

    fn insert_child(&mut self, key: &str, value: Self) -> Result<(), String> {
        let plist::Value::Dictionary(dictionary) = self else {
            return Err(format!(
                "can't add `{key}` to a value that isn't a dictionary"
            ));
        };
        if dictionary.contains_key(key) {
            return Err(format!("`{key}` already exists"));
        }
        dictionary.insert(key.to_owned(), value);
        Ok(())
    }

    fn remove_child(&mut self, segment: &str) -> Result<(), String> {
        match self {
            plist::Value::Dictionary(dictionary) => dictionary
                .remove(segment)
                .map(drop)
                .ok_or_else(|| format!("nothing at `{segment}`")),
            plist::Value::Array(items) => {
                let index = index(segment).filter(|index| *index < items.len());
                let index = index.ok_or_else(|| format!("nothing at `{segment}`"))?;
                items.remove(index);
                Ok(())
            }
            _ => Err(format!("nothing at `{segment}` to remove")),
        }
    }

    fn rename_child(&mut self, key: &str, to: &str) -> Result<(), String> {
        let plist::Value::Dictionary(dictionary) = self else {
            return Err(format!("`{key}` isn't a dictionary key"));
        };
        if !dictionary.contains_key(key) {
            return Err(format!("nothing at `{key}`"));
        }
        if dictionary.contains_key(to) {
            return Err(format!("`{to}` already exists"));
        }
        let entries: Vec<(String, plist::Value)> = dictionary
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        *dictionary = plist::Dictionary::new();
        for (name, value) in entries {
            let name = if name == key { to.to_owned() } else { name };
            dictionary.insert(name, value);
        }
        Ok(())
    }

    fn push_child(&mut self, value: Self) -> Result<(), String> {
        let plist::Value::Array(items) = self else {
            return Err("can only add to a list".to_owned());
        };
        items.push(value);
        Ok(())
    }
}

fn apply_yaml(text: &str, edit: &Edit) -> Result<String, String> {
    let mut diagnostics = Vec::new();
    let root = parse_document(Path::new("policy.yaml"), text, &mut diagnostics)
        .filter(|_| diagnostics.is_empty())
        .ok_or_else(|| "the document doesn't parse".to_owned())?;
    let (range, replacement) = yaml_edit(text, &root, edit)?;
    Ok(format!(
        "{}{replacement}{}",
        &text[..range.start],
        &text[range.end..]
    ))
}

fn yaml_edit(text: &str, root: &Node, edit: &Edit) -> Result<(Range<usize>, String), String> {
    match edit {
        Edit::Replace { pointer, value } => {
            let node = find(root, &segments(pointer)?).ok_or_else(|| missing(pointer))?;
            Ok((node_range(text, node), render_flow(value)))
        }
        Edit::RenameKey { pointer, key } => {
            let (parent, last) = split(pointer)?;
            let entries = map_entries(find(root, &parent).ok_or_else(|| missing(pointer))?)?;
            if key != &last && entries.iter().any(|entry| &entry.key == key) {
                return Err(format!("`{key}` already exists"));
            }
            let entry = entries
                .iter()
                .find(|entry| entry.key == last)
                .ok_or_else(|| missing(pointer))?;
            Ok((span_range(&entry.key_span), render_string(key)))
        }
        Edit::Insert {
            pointer,
            key,
            value,
        } => {
            let node = find(root, &segments(pointer)?).ok_or_else(|| missing(pointer))?;
            insert(text, node, key, value)
        }
        Edit::Remove { pointer } => {
            let (parent, last) = split(pointer)?;
            let node = find(root, &parent).ok_or_else(|| missing(pointer))?;
            remove(text, node, &last)
        }
        Edit::Push { pointer, value } => {
            let node = find(root, &segments(pointer)?).ok_or_else(|| missing(pointer))?;
            push(text, node, value)
        }
    }
}

fn missing(pointer: &str) -> String {
    format!("nothing at `{pointer}`")
}

fn insert(
    text: &str,
    node: &Node,
    key: &str,
    value: &Value,
) -> Result<(Range<usize>, String), String> {
    let node = unwrap_tag(node);
    let entries = map_entries(node)?;
    if entries.iter().any(|entry| entry.key == key) {
        return Err(format!("`{key}` already exists"));
    }
    if entries.is_empty() || is_flow(text, node) {
        let mut members: Vec<String> = entries.iter().map(|entry| member(text, entry)).collect();
        members.push(format!("{}: {}", render_string(key), render_flow(value)));
        return Ok((
            node_range(text, node),
            format!("{{{}}}", members.join(", ")),
        ));
    }
    let indent = " ".repeat(entries[0].key_span.start.column - 1);
    let line = format!("{indent}{}: {}\n", render_string(key), render_flow(value));
    let at = line_end(text, content_end(text, &entries[entries.len() - 1].value));
    Ok(insert_line(text, at, line))
}

fn remove(text: &str, node: &Node, last: &str) -> Result<(Range<usize>, String), String> {
    let node = unwrap_tag(node);
    match &node.kind {
        NodeKind::Map(entries) => {
            let index = entries
                .iter()
                .position(|entry| entry.key == last)
                .ok_or_else(|| format!("nothing at `{last}`"))?;
            if entries.len() == 1 {
                return Ok((node_range(text, node), "{}".to_owned()));
            }
            if is_flow(text, node) {
                let members: Vec<String> = entries
                    .iter()
                    .enumerate()
                    .filter(|(position, _)| *position != index)
                    .map(|(_, entry)| member(text, entry))
                    .collect();
                return Ok((
                    node_range(text, node),
                    format!("{{{}}}", members.join(", ")),
                ));
            }
            let entry = &entries[index];
            Ok(block_removal(
                text,
                entry.key_span.start.offset,
                content_end(text, &entry.value),
                false,
            ))
        }
        NodeKind::Seq(items) => {
            let index = last
                .parse::<usize>()
                .ok()
                .filter(|index| *index < items.len())
                .ok_or_else(|| format!("nothing at `{last}`"))?;
            if items.len() == 1 {
                return Ok((node_range(text, node), "[]".to_owned()));
            }
            if is_flow(text, node) {
                let members: Vec<&str> = items
                    .iter()
                    .enumerate()
                    .filter(|(position, _)| *position != index)
                    .map(|(_, item)| &text[node_range(text, item)])
                    .collect();
                return Ok((node_range(text, node), format!("[{}]", members.join(", "))));
            }
            let item = &items[index];
            Ok(block_removal(
                text,
                item.span.start.offset,
                content_end(text, item),
                true,
            ))
        }
        _ => Err(format!("nothing at `{last}` to remove")),
    }
}

fn push(text: &str, node: &Node, value: &Value) -> Result<(Range<usize>, String), String> {
    let node = unwrap_tag(node);
    let NodeKind::Seq(items) = &node.kind else {
        return Err("can only add to a list".to_owned());
    };
    if items.is_empty() || is_flow(text, node) {
        let mut members: Vec<&str> = items
            .iter()
            .map(|item| &text[node_range(text, item)])
            .collect();
        let rendered = render_flow(value);
        members.push(&rendered);
        return Ok((node_range(text, node), format!("[{}]", members.join(", "))));
    }
    let line_start = text[..items[0].span.start.offset]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let indent = text[line_start..]
        .chars()
        .take_while(|character| *character == ' ')
        .count();
    let pad = " ".repeat(indent);
    let line = match value {
        Value::Object(map) if !map.is_empty() => map
            .iter()
            .enumerate()
            .map(|(position, (key, item))| {
                let lead = if position == 0 { "- " } else { "  " };
                format!("{pad}{lead}{}: {}\n", render_string(key), render_flow(item))
            })
            .collect(),
        _ => format!("{pad}- {}\n", render_flow(value)),
    };
    let at = line_end(text, content_end(text, &items[items.len() - 1]));
    Ok(insert_line(text, at, line))
}

/// Removes whole lines when the item starts its line, otherwise only the item.
fn block_removal(text: &str, start: usize, end: usize, item: bool) -> (Range<usize>, String) {
    let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
    let prefix = text[line_start..start].trim();
    if prefix.is_empty() || (item && prefix == "-") {
        (line_start..line_end(text, end), String::new())
    } else {
        (start..end, String::new())
    }
}

/// The offset just past the line that holds `offset`, including its newline.
fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |index| offset + index + 1)
}

fn insert_line(text: &str, at: usize, mut line: String) -> (Range<usize>, String) {
    if at == text.len() && !text.ends_with('\n') {
        line.insert(0, '\n');
    }
    (at..at, line)
}

fn is_flow(text: &str, node: &Node) -> bool {
    text.as_bytes()
        .get(node.span.start.offset)
        .is_some_and(|byte| matches!(byte, b'{' | b'['))
}

fn member(text: &str, entry: &MapEntry) -> String {
    format!(
        "{}: {}",
        &text[span_range(&entry.key_span)],
        &text[node_range(text, &entry.value)]
    )
}

fn span_range(span: &mttx_source::Span) -> Range<usize> {
    span.start.offset..span.end.offset
}

/// The bytes a node was written as, from its first byte to its last.
fn node_range(text: &str, node: &Node) -> Range<usize> {
    node.span.start.offset..content_end(text, node)
}

/// Where a node's content ends. Flow collections end at their closing bracket;
/// block collections end at their last leaf, as saphyr's spans run on to the
/// next token.
fn content_end(text: &str, node: &Node) -> usize {
    if is_flow(text, node) {
        let closer = if text.as_bytes()[node.span.start.offset] == b'{' {
            '}'
        } else {
            ']'
        };
        let from = node.span.end.offset;
        return text[from..]
            .find(closer)
            .map_or(from, |index| from + index + 1);
    }
    match &node.kind {
        NodeKind::Map(entries) => entries.last().map_or(node.span.end.offset, |entry| {
            content_end(text, &entry.value)
        }),
        NodeKind::Seq(items) => items
            .last()
            .map_or(node.span.end.offset, |item| content_end(text, item)),
        NodeKind::Tagged { value, .. } => content_end(text, value),
        _ => node.span.end.offset,
    }
}

fn segments(pointer: &str) -> Result<Vec<String>, String> {
    if pointer.is_empty() {
        return Ok(Vec::new());
    }
    let rest = pointer
        .strip_prefix('/')
        .ok_or_else(|| format!("`{pointer}` isn't a JSON pointer"))?;
    Ok(rest
        .split('/')
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
        .collect())
}

fn split(pointer: &str) -> Result<(Vec<String>, String), String> {
    let mut segments = segments(pointer)?;
    let last = segments
        .pop()
        .ok_or_else(|| "the root of a document can't be changed this way".to_owned())?;
    Ok((segments, last))
}

fn unwrap_tag(node: &Node) -> &Node {
    match &node.kind {
        NodeKind::Tagged { value, .. } => unwrap_tag(value),
        _ => node,
    }
}

fn find<'a>(root: &'a Node, segments: &[String]) -> Option<&'a Node> {
    segments
        .iter()
        .try_fold(root, |node, segment| match &unwrap_tag(node).kind {
            NodeKind::Map(entries) => entries
                .iter()
                .find(|entry| &entry.key == segment)
                .map(|entry| &entry.value),
            NodeKind::Seq(items) => items.get(index(segment)?),
            _ => None,
        })
}

fn map_entries(node: &Node) -> Result<&[MapEntry], String> {
    match &unwrap_tag(node).kind {
        NodeKind::Map(entries) => Ok(entries),
        _ => Err("only maps have keys".to_owned()),
    }
}

fn render_flow(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => render_string(text),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(render_flow).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(key, value)| format!("{}: {}", render_string(key), render_flow(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// A string as YAML writes it: plain when that reads back the same, otherwise
/// double-quoted.
fn render_string(text: &str) -> String {
    if plain_safe(text) {
        text.to_owned()
    } else {
        serde_json::to_string(text).unwrap_or_default()
    }
}

fn plain_safe(text: &str) -> bool {
    text.starts_with(|character: char| character.is_ascii_alphabetic() || character == '_')
        && !matches!(
            text.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n"
        )
        && text.split(' ').all(|word| {
            !word.is_empty()
                && word.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '/' | '-')
                })
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parse(text: &str) -> Value {
        let mut diagnostics = Vec::new();
        parse_document(Path::new("policy.yaml"), text, &mut diagnostics)
            .expect("parses")
            .to_json(&mut diagnostics)
            .expect("converts to JSON")
    }

    fn scalar(byte: u8) -> Value {
        match byte % 5 {
            0 => json!(byte % 2 == 0),
            1 => json!(i64::from(byte) - 100),
            2 => json!("hello world"),
            3 => json!("a: b #c"),
            _ => Value::Null,
        }
    }

    fn entries(bytes: &[u8]) -> Vec<(String, Value)> {
        let count = usize::from(bytes.first().copied().unwrap_or(0) % 4) + 1;
        (0..count)
            .map(|index| {
                let byte = bytes.get(index + 1).copied().unwrap_or(0);
                (format!("k{index}"), scalar(byte))
            })
            .collect()
    }

    fn index_of(bytes: &[u8], entries: &[(String, Value)]) -> usize {
        usize::from(bytes.last().copied().unwrap_or(0)) % entries.len()
    }

    fn lines(entries: &[(String, Value)]) -> String {
        entries
            .iter()
            .map(|(key, value)| format!("{}: {}\n", render_string(key), render_flow(value)))
            .collect()
    }

    fn edit_yaml(text: &str, edit: &Edit) -> String {
        apply_edit(DocumentKind::AndroidPolicy, text, edit).expect("the edit applies")
    }

    #[tear_pbt::test]
    fn insert_appends_a_line(bytes: Vec<u8>) {
        let entries = entries(&bytes);
        let original = lines(&entries);
        let value = scalar(bytes.last().copied().unwrap_or(0));
        let result = edit_yaml(
            &original,
            &Edit::Insert {
                pointer: String::new(),
                key: "added".to_owned(),
                value: value.clone(),
            },
        );
        assert_eq!(
            result,
            format!("{original}added: {}\n", render_flow(&value))
        );
        assert_eq!(parse(&result)["added"], value);
    }

    #[tear_pbt::test]
    fn remove_drops_only_its_line(bytes: Vec<u8>) {
        let entries = entries(&bytes);
        let index = index_of(&bytes, &entries);
        let result = edit_yaml(
            &lines(&entries),
            &Edit::Remove {
                pointer: format!("/k{index}"),
            },
        );
        let kept: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(position, _)| *position != index)
            .map(|(_, entry)| entry.clone())
            .collect();
        if kept.is_empty() {
            assert_eq!(parse(&result), json!({}));
        } else {
            assert_eq!(result, lines(&kept));
        }
    }

    #[tear_pbt::test]
    fn replace_changes_only_its_value(bytes: Vec<u8>) {
        let entries = entries(&bytes);
        let index = index_of(&bytes, &entries);
        let value = scalar(bytes.last().copied().unwrap_or(0).wrapping_add(1));
        let result = edit_yaml(
            &lines(&entries),
            &Edit::Replace {
                pointer: format!("/k{index}"),
                value: value.clone(),
            },
        );
        let mut expected = entries.clone();
        expected[index].1 = value.clone();
        assert_eq!(result, lines(&expected));
        assert_eq!(parse(&result)[format!("k{index}").as_str()], value);
    }

    #[tear_pbt::test]
    fn replacing_a_canonical_value_with_itself_changes_nothing(bytes: Vec<u8>) {
        let entries = entries(&bytes);
        let index = index_of(&bytes, &entries);
        let original = lines(&entries);
        let result = edit_yaml(
            &original,
            &Edit::Replace {
                pointer: format!("/k{index}"),
                value: entries[index].1.clone(),
            },
        );
        assert_eq!(result, original);
    }

    #[tear_pbt::test]
    fn rename_changes_only_its_key(bytes: Vec<u8>) {
        let entries = entries(&bytes);
        let index = index_of(&bytes, &entries);
        let result = edit_yaml(
            &lines(&entries),
            &Edit::RenameKey {
                pointer: format!("/k{index}"),
                key: "renamed key".to_owned(),
            },
        );
        let mut expected = entries.clone();
        expected[index].0 = "renamed key".to_owned();
        assert_eq!(result, lines(&expected));
    }

    #[tear_pbt::test]
    fn push_appends_an_item(bytes: Vec<u8>) {
        let items: Vec<Value> = entries(&bytes)
            .into_iter()
            .map(|(_, value)| value)
            .collect();
        let original = format!(
            "items:\n{}",
            items
                .iter()
                .map(|item| format!("  - {}\n", render_flow(item)))
                .collect::<String>()
        );
        let value = scalar(bytes.last().copied().unwrap_or(0));
        let result = edit_yaml(
            &original,
            &Edit::Push {
                pointer: "/items".to_owned(),
                value: value.clone(),
            },
        );
        assert_eq!(result, format!("{original}  - {}\n", render_flow(&value)));
        assert_eq!(
            parse(&result)["items"]
                .as_array()
                .and_then(|items| items.last()),
            Some(&value)
        );
    }

    #[test]
    fn flow_and_block_collections_keep_their_brackets_and_neighbours() {
        let cases = [
            (
                "items:\n  - name: a\n    v: 1\n  - name: b\n    v: 2\n",
                Edit::Remove {
                    pointer: "/items/0".to_owned(),
                },
                "items:\n  - name: b\n    v: 2\n",
            ),
            (
                "items: [a, b]\n",
                Edit::Push {
                    pointer: "/items".to_owned(),
                    value: json!("c"),
                },
                "items: [a, b, c]\n",
            ),
            (
                "a: 1\nb: {c: 2, d: {e: 3}}\n",
                Edit::Remove {
                    pointer: "/b/c".to_owned(),
                },
                "a: 1\nb: {d: {e: 3}}\n",
            ),
            (
                "a: 1\nb:\n  - x\n  - y\nz: 2\n",
                Edit::Remove {
                    pointer: "/b/1".to_owned(),
                },
                "a: 1\nb:\n  - x\nz: 2\n",
            ),
        ];
        for (original, edit, expected) in cases {
            assert_eq!(edit_yaml(original, &edit), expected);
        }
    }

    #[test]
    fn comments_and_untouched_lines_survive() {
        let original = "# owner\nname: old # trailing\nother: 1\n";
        let result = edit_yaml(
            original,
            &Edit::Replace {
                pointer: "/name".to_owned(),
                value: json!("new"),
            },
        );
        assert_eq!(result, "# owner\nname: new # trailing\nother: 1\n");
    }

    #[test]
    fn profile_keeps_other_keys() {
        let original = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>PayloadDisplayName</key><string>Old</string><key>Other</key><true/></dict></plist>
"#;
        let result = apply_edit(
            DocumentKind::AppleProfile,
            std::str::from_utf8(original).expect("UTF-8"),
            &Edit::Replace {
                pointer: "/PayloadDisplayName".to_owned(),
                value: json!("New"),
            },
        )
        .expect("the edit applies");
        let value = plist::Value::from_reader(Cursor::new(result.as_bytes())).expect("parses");
        let dictionary = value.as_dictionary().expect("a dictionary");
        assert_eq!(
            dictionary
                .get("PayloadDisplayName")
                .and_then(plist::Value::as_string),
            Some("New")
        );
        assert_eq!(
            dictionary.get("Other").and_then(plist::Value::as_boolean),
            Some(true)
        );
    }
}
