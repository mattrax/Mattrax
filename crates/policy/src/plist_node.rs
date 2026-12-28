//! Property lists as span-carrying nodes.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mttx_source::{ByteSpans, Diagnostic, MapEntry, Node, NodeKind, Span};

const CMS_SIGNED_DATA_OID: &[u8] = &[
    0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02,
];

/// Parses an XML or binary property list. XML keeps exact spans; a binary
/// list gets the whole file's span on every node. `<data>` becomes a
/// `!data`-tagged base64 string and `<date>` a `!date`-tagged string, the same
/// tags the YAML formats use.
pub fn parse_plist(path: &Path, bytes: &[u8]) -> Result<Node, Vec<Diagnostic>> {
    if bytes.starts_with(b"bplist") {
        return parse_binary(path, bytes);
    }
    let text = std::str::from_utf8(bytes).map_err(|error| {
        vec![Diagnostic::new(
            "policy-parse",
            format!("property list is not UTF-8: {error}"),
            Span::at_file_start(path),
        )]
    })?;
    let unlabelled = blank_doctype(text);
    let document = roxmltree::Document::parse(&unlabelled).map_err(|error| {
        let position = error.pos();
        let offset = line_column_offset(text, position.row, position.col);
        vec![Diagnostic::new(
            "policy-parse",
            error.to_string(),
            ByteSpans::new(path, text).span(offset, offset + 1),
        )]
    })?;

    let spans = ByteSpans::new(path, text);
    let root = document.root_element();
    if root.tag_name().name() != "plist" {
        return Err(vec![Diagnostic::new(
            "policy-parse",
            "expected a <plist> root element",
            span_of(&spans, root),
        )]);
    }
    let Some(value) = root.children().find(roxmltree::Node::is_element) else {
        return Err(vec![Diagnostic::new(
            "policy-parse",
            "<plist> has no value",
            span_of(&spans, root),
        )]);
    };

    let mut errors = Vec::new();
    let node = convert(value, &spans, &mut errors);
    if errors.is_empty() {
        Ok(node)
    } else {
        Err(errors)
    }
}

/// The content of a CMS-signed profile, or `None` when `bytes` isn't signed.
pub fn unwrap_signed(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if bytes.first() != Some(&0x30) || !is_cms_signed_data(bytes) {
        return Ok(None);
    }
    match apple_certs::cms_signed_data_content(bytes) {
        Ok(Some(content)) => Ok(Some(content)),
        Ok(None) => Err("signed profile has no embedded content".into()),
        Err(error) => Err(error.to_string()),
    }
}

fn is_cms_signed_data(der: &[u8]) -> bool {
    let header = match der.get(1) {
        Some(&length) if length & 0x80 == 0 => 2,
        Some(&length) => 2 + usize::from(length & 0x7f),
        None => return false,
    };
    der.get(header..)
        .is_some_and(|rest| rest.starts_with(CMS_SIGNED_DATA_OID))
}

/// Blanks the `<!DOCTYPE` declaration, which roxmltree refuses, keeping every
/// byte offset and line break where it was.
fn blank_doctype(text: &str) -> String {
    let Some(start) = text.find("<!DOCTYPE") else {
        return text.to_owned();
    };
    let Some(end) = text[start..].find('>').map(|index| start + index + 1) else {
        return text.to_owned();
    };
    format!(
        "{}{}{}",
        &text[..start],
        " ".repeat(end - start),
        &text[end..]
    )
}

fn line_column_offset(text: &str, row: u32, column: u32) -> usize {
    let line_start: usize = text
        .split_inclusive('\n')
        .take(row.saturating_sub(1) as usize)
        .map(str::len)
        .sum();
    let rest = &text[line_start..];
    let within = rest
        .char_indices()
        .nth(column.saturating_sub(1) as usize)
        .map_or(rest.len(), |(index, _)| index);
    line_start + within
}

fn span_of(spans: &ByteSpans, node: roxmltree::Node<'_, '_>) -> Span {
    let range = node.range();
    spans.span(range.start, range.end)
}

fn text_of(node: roxmltree::Node<'_, '_>) -> String {
    node.children()
        .filter(roxmltree::Node::is_text)
        .filter_map(|child| child.text())
        .collect()
}

fn convert(node: roxmltree::Node<'_, '_>, spans: &ByteSpans, errors: &mut Vec<Diagnostic>) -> Node {
    let span = span_of(spans, node);
    let kind = match node.tag_name().name() {
        "dict" => NodeKind::Map(dict_entries(node, spans, errors)),
        "array" => NodeKind::Seq(
            node.children()
                .filter(roxmltree::Node::is_element)
                .map(|child| convert(child, spans, errors))
                .collect(),
        ),
        "string" => NodeKind::String(text_of(node)),
        "true" => NodeKind::Bool(true),
        "false" => NodeKind::Bool(false),
        "integer" => {
            let text = text_of(node);
            match parse_integer(&text) {
                Some(value) => NodeKind::Int(value),
                None => reject(errors, format!("invalid integer `{text}`"), &span),
            }
        }
        "real" => {
            let text = text_of(node);
            match text.trim().parse() {
                Ok(value) => NodeKind::Float(value),
                Err(_) => reject(errors, format!("invalid real `{text}`"), &span),
            }
        }
        "data" => tagged("!data", text_of(node).split_whitespace().collect(), &span),
        "date" => tagged("!date", text_of(node).trim().to_owned(), &span),
        other => reject(
            errors,
            format!("unsupported property list element <{other}>"),
            &span,
        ),
    };
    Node::new(kind, span)
}

fn dict_entries(
    node: roxmltree::Node<'_, '_>,
    spans: &ByteSpans,
    errors: &mut Vec<Diagnostic>,
) -> Vec<MapEntry> {
    let mut entries = Vec::new();
    let mut key: Option<(String, Span)> = None;
    for child in node.children().filter(roxmltree::Node::is_element) {
        let child_span = span_of(spans, child);
        match (key.take(), child.tag_name().name()) {
            (None, "key") => key = Some((text_of(child), child_span)),
            (None, _) => {
                errors.push(Diagnostic::new(
                    "policy-parse",
                    "expected <key> in <dict>",
                    child_span,
                ));
            }
            (Some((name, key_span)), _) => entries.push(MapEntry {
                key: name,
                key_span,
                value: convert(child, spans, errors),
            }),
        }
    }
    if let Some((_, key_span)) = key {
        errors.push(Diagnostic::new(
            "policy-parse",
            "<key> has no value",
            key_span,
        ));
    }
    entries
}

fn parse_integer(text: &str) -> Option<i64> {
    let text = text.trim();
    let (sign, digits) = match text.as_bytes().first() {
        Some(b'-') => ("-", &text[1..]),
        Some(b'+') => ("", &text[1..]),
        _ => ("", text),
    };
    match digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        Some(hex) => i64::from_str_radix(&format!("{sign}{hex}"), 16).ok(),
        None => format!("{sign}{digits}").parse().ok(),
    }
}

fn tagged(tag: &str, value: String, span: &Span) -> NodeKind {
    NodeKind::Tagged {
        tag: tag.to_owned(),
        value: Box::new(Node::new(NodeKind::String(value), span.clone())),
    }
}

fn reject(errors: &mut Vec<Diagnostic>, message: String, span: &Span) -> NodeKind {
    errors.push(Diagnostic::new("policy-parse", message, span.clone()));
    NodeKind::Null
}

fn parse_binary(path: &Path, bytes: &[u8]) -> Result<Node, Vec<Diagnostic>> {
    let span = Span::at_file_start(path);
    let value = plist::Value::from_reader(std::io::Cursor::new(bytes)).map_err(|error| {
        vec![Diagnostic::new(
            "policy-parse",
            error.to_string(),
            span.clone(),
        )]
    })?;
    let mut errors = Vec::new();
    let node = binary_node(value, &span, &mut errors);
    if errors.is_empty() {
        Ok(node)
    } else {
        Err(errors)
    }
}

fn binary_node(value: plist::Value, span: &Span, errors: &mut Vec<Diagnostic>) -> Node {
    let kind = match value {
        plist::Value::Array(items) => NodeKind::Seq(
            items
                .into_iter()
                .map(|item| binary_node(item, span, errors))
                .collect(),
        ),
        plist::Value::Dictionary(dictionary) => NodeKind::Map(
            dictionary
                .into_iter()
                .map(|(key, value)| MapEntry {
                    key,
                    key_span: span.clone(),
                    value: binary_node(value, span, errors),
                })
                .collect(),
        ),
        plist::Value::Boolean(value) => NodeKind::Bool(value),
        plist::Value::Data(data) => tagged("!data", STANDARD.encode(data), span),
        plist::Value::Date(date) => tagged("!date", date.to_xml_format(), span),
        plist::Value::Real(value) => NodeKind::Float(value),
        plist::Value::Integer(integer) => match integer.as_signed() {
            Some(value) => NodeKind::Int(value),
            None => reject(errors, "integer out of range".into(), span),
        },
        plist::Value::String(value) => NodeKind::String(value),
        _ => reject(errors, "unsupported property list value".into(), span),
    };
    Node::new(kind, span.clone())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::slice::Iter;
    use std::time::{Duration, UNIX_EPOCH};

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use mttx_source::{Node, NodeKind, Span};
    use plist::Value;
    use serde_json::{Map, Value as Json, json};

    use super::parse_plist;

    const CHARS: &[char] = &['a', 'b', ' ', '<', '>', '&', '"', '\'', 'é', '0'];

    fn byte(input: &mut Iter<'_, u8>) -> u8 {
        input.next().copied().unwrap_or(0)
    }

    fn text(input: &mut Iter<'_, u8>) -> String {
        let len = byte(input) % 12;
        (0..len)
            .map(|_| CHARS[usize::from(byte(input)) % CHARS.len()])
            .collect()
    }

    fn value(input: &mut Iter<'_, u8>, depth: u8) -> Value {
        match byte(input) % if depth == 0 { 6 } else { 8 } {
            0 => Value::Boolean(byte(input) % 2 == 0),
            1 => Value::Integer(i64::from_be_bytes(std::array::from_fn(|_| byte(input))).into()),
            2 => Value::String(text(input)),
            3 => {
                let len = byte(input) % 8;
                Value::Data((0..len).map(|_| byte(input)).collect())
            }
            4 => Value::Date(
                UNIX_EPOCH
                    .checked_add(Duration::from_secs(u64::from(byte(input)) * 86_400))
                    .expect("in range")
                    .into(),
            ),
            5 => Value::Real(
                f64::from(i16::from_be_bytes(std::array::from_fn(|_| byte(input)))) / 8.0,
            ),
            6 => {
                let len = byte(input) % 4;
                Value::Array((0..len).map(|_| value(input, depth - 1)).collect())
            }
            _ => {
                let len = byte(input) % 4;
                let mut dictionary = plist::Dictionary::new();
                for _ in 0..len {
                    let key = text(input);
                    dictionary.insert(key, value(input, depth - 1));
                }
                Value::Dictionary(dictionary)
            }
        }
    }

    fn expected(value: &Value) -> Json {
        match value {
            Value::Array(items) => Json::Array(items.iter().map(expected).collect()),
            Value::Dictionary(dictionary) => Json::Object(
                dictionary
                    .iter()
                    .map(|(key, value)| (key.clone(), expected(value)))
                    .collect::<Map<_, _>>(),
            ),
            Value::Boolean(value) => json!(value),
            Value::Data(data) => json!({ "!data": STANDARD.encode(data) }),
            Value::Date(date) => json!({ "!date": date.to_xml_format() }),
            Value::Real(value) => json!(value),
            Value::Integer(integer) => json!(integer.as_signed()),
            Value::String(value) => json!(value),
            _ => unreachable!("the generator makes only the values above"),
        }
    }

    fn shape(node: &Node) -> Json {
        match &node.kind {
            NodeKind::Null => Json::Null,
            NodeKind::Bool(value) => json!(value),
            NodeKind::Int(value) => json!(value),
            NodeKind::Float(value) => json!(value),
            NodeKind::String(value) => json!(value),
            NodeKind::Seq(items) => Json::Array(items.iter().map(shape).collect()),
            NodeKind::Map(entries) => Json::Object(
                entries
                    .iter()
                    .map(|entry| (entry.key.clone(), shape(&entry.value)))
                    .collect(),
            ),
            NodeKind::Tagged { tag, value } => {
                Json::Object(Map::from_iter([(tag.clone(), shape(value))]))
            }
        }
    }

    fn check_spans(text: &str, node: &Node) {
        let source = |span: &Span| &text[span.start.offset..span.end.offset];
        assert!(source(&node.span).starts_with('<'));
        match &node.kind {
            NodeKind::Seq(items) => items.iter().for_each(|item| check_spans(text, item)),
            NodeKind::Map(entries) => {
                for entry in entries {
                    assert!(source(&entry.key_span).starts_with("<key"));
                    check_spans(text, &entry.value);
                }
            }
            NodeKind::Tagged { value, .. } => check_spans(text, value),
            _ => {}
        }
    }

    fn xml(bytes: &[u8]) -> (Value, String, Node) {
        let value = value(&mut bytes.iter(), 2);
        let mut written = Vec::new();
        value.to_writer_xml(&mut written).expect("written");
        let text = String::from_utf8(written).expect("utf-8");
        let node = parse_plist(Path::new("profile.mobileconfig"), text.as_bytes()).expect("parses");
        (value, text, node)
    }

    #[tear_pbt::test]
    fn xml_plist_parses_back_to_its_values(bytes: Vec<u8>) {
        let (value, _, node) = xml(&bytes);
        assert_eq!(shape(&node), expected(&value));
    }

    #[tear_pbt::test]
    fn xml_plist_spans_point_at_their_elements(bytes: Vec<u8>) {
        let (_, text, node) = xml(&bytes);
        check_spans(&text, &node);
    }
}
