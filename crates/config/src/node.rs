use crate::diagnostic::{Diagnostic, Position, Span};
use saphyr::{LoadableYamlNode, MarkedYamlOwned, ScalarOwned, YamlDataOwned};
use serde_json::Value;
use std::path::Path;
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub kind: NodeKind,
    pub span: Span,
}
#[derive(Clone, Debug, PartialEq)]
pub struct MapEntry {
    pub key: String,
    pub key_span: Span,
    pub value: Node,
}
#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    String(String),
    Seq(Vec<Node>),
    Map(Vec<MapEntry>),
    Tagged { tag: String, value: Box<Node> },
}
impl Node {
    pub fn new(kind: NodeKind, span: Span) -> Self {
        Self { kind, span }
    }
    pub fn null(span: &Span) -> Self {
        Self::new(NodeKind::Null, span.clone())
    }
    pub fn as_string(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::String(value) => Some(value),
            _ => None,
        }
    }
    pub fn same_origin(&self, other: &Node) -> bool {
        self.span.file == other.span.file
            && self.span.start.offset == other.span.start.offset
            && self.span.end.offset == other.span.end.offset
    }
    pub fn to_json(&self, diagnostics: &mut Vec<Diagnostic>) -> Option<Value> {
        match &self.kind {
            NodeKind::Null => Some(Value::Null),
            NodeKind::Bool(value) => Some(Value::Bool(*value)),
            NodeKind::Int(value) => Some(Value::Number((*value).into())),
            NodeKind::Uint(value) => Some(Value::Number((*value).into())),
            NodeKind::Float(value) => match serde_json::Number::from_f64(*value) {
                Some(number) => Some(Value::Number(number)),
                None => {
                    diagnostics.push(Diagnostic::new(
                        "schema",
                        format!("number `{value}` cannot be represented in JSON"),
                        self.span.clone(),
                    ));
                    None
                }
            },
            NodeKind::String(value) => Some(Value::String(value.clone())),
            NodeKind::Seq(items) => {
                let values = items
                    .iter()
                    .map(|item| item.to_json(diagnostics))
                    .collect::<Option<Vec<_>>>()?;
                Some(Value::Array(values))
            }
            NodeKind::Map(entries) => {
                let mut map = serde_json::Map::new();
                for entry in entries {
                    let value = entry.value.to_json(diagnostics)?;
                    map.insert(entry.key.clone(), value);
                }
                Some(Value::Object(map))
            }
            NodeKind::Tagged { value, .. } => value.to_json(diagnostics),
        }
    }
}
struct SourceMap<'a> {
    file: &'a Path,
    source: &'a str,
    line_starts: Vec<usize>,
    char_offsets: Vec<usize>,
}
impl<'a> SourceMap<'a> {
    fn new(file: &'a Path, source: &'a str) -> Self {
        let mut line_starts = vec![0];
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }
        let mut char_offsets: Vec<usize> = source.char_indices().map(|(index, _)| index).collect();
        char_offsets.push(source.len());
        Self {
            file,
            source,
            line_starts,
            char_offsets,
        }
    }
    fn position(&self, offset: usize) -> Position {
        let offset = offset.min(self.source.len());
        let line_index = match self.line_starts.binary_search(&offset) {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        };
        let line_start = self.line_starts[line_index];
        let column = self.source[line_start..offset].chars().count() + 1;
        Position::new(offset, line_index + 1, column)
    }
    fn span_bytes(&self, start: usize, end: usize) -> Span {
        let start = start.min(self.source.len());
        let end = end.max(start).min(self.source.len());
        Span::new(self.file, self.position(start), self.position(end))
    }
    fn span_chars(&self, start: usize, end: usize) -> Span {
        let max = self.char_offsets.len().saturating_sub(1);
        let start = start.min(max);
        let end = end.min(max).max(start);
        self.span_bytes(self.char_offsets[start], self.char_offsets[end])
    }
    fn span_char_at(&self, index: usize) -> Span {
        let max = self.char_offsets.len().saturating_sub(1);
        let index = index.min(max);
        self.span_chars(index, index + 1)
    }
}
pub(crate) fn parse_document(
    file: &Path,
    source: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Node> {
    let map = SourceMap::new(file, source);
    let documents = match MarkedYamlOwned::load_from_str(source) {
        Ok(documents) => documents,
        Err(error) => {
            diagnostics.push(Diagnostic::new(
                "parse",
                error.info().to_owned(),
                map.span_char_at(error.marker().index()),
            ));
            return None;
        }
    };
    if documents.is_empty() {
        diagnostics.push(Diagnostic::new(
            "parse",
            "configuration file is empty",
            Span::at_file_start(file),
        ));
        return None;
    }
    if documents.len() > 1 {
        let index = documents[1].span.start.index();
        diagnostics.push(Diagnostic::new(
            "parse",
            "expected a single YAML document, found multiple documents",
            map.span_chars(index, index),
        ));
        return None;
    }
    let mut converter = Converter { map, diagnostics };
    Some(converter.convert(&documents[0]))
}
struct Converter<'a, 'b> {
    map: SourceMap<'a>,
    diagnostics: &'b mut Vec<Diagnostic>,
}
impl Converter<'_, '_> {
    fn span(&self, start_marker: saphyr::Marker, end_marker: saphyr::Marker) -> Span {
        self.map
            .span_chars(start_marker.index(), end_marker.index())
    }
    fn convert(&mut self, node: &MarkedYamlOwned) -> Node {
        let span = self.span(node.span.start, node.span.end);
        let kind = match &node.data {
            YamlDataOwned::Value(scalar) => match scalar {
                ScalarOwned::Null => NodeKind::Null,
                ScalarOwned::Boolean(value) => NodeKind::Bool(*value),
                ScalarOwned::Integer(value) => NodeKind::Int(*value),
                ScalarOwned::FloatingPoint(value) => NodeKind::Float(value.0),
                ScalarOwned::String(value) => NodeKind::String(value.clone()),
            },
            YamlDataOwned::Representation(value, _, tag) => match tag {
                Some(tag) if !tag.is_yaml_core_schema() => NodeKind::Tagged {
                    tag: tag.to_string(),
                    value: Box::new(Node::new(NodeKind::String(value.clone()), span.clone())),
                },
                _ => NodeKind::String(value.clone()),
            },
            YamlDataOwned::Sequence(items) => {
                NodeKind::Seq(items.iter().map(|item| self.convert(item)).collect())
            }
            YamlDataOwned::Mapping(map) => {
                let mut entries = Vec::with_capacity(map.len());
                for (key, value) in map {
                    let key_span = self.span(key.span.start, key.span.end);
                    let key_text = match &key.data {
                        YamlDataOwned::Value(ScalarOwned::String(text)) => Some(text.clone()),
                        YamlDataOwned::Representation(text, _, _) => Some(text.clone()),
                        _ => None,
                    };
                    let Some(key_text) = key_text else {
                        self.diagnostics.push(Diagnostic::new(
                            "schema",
                            "mapping keys must be strings",
                            key_span,
                        ));
                        continue;
                    };
                    entries.push(MapEntry {
                        key: key_text,
                        key_span,
                        value: self.convert(value),
                    });
                }
                NodeKind::Map(entries)
            }
            YamlDataOwned::Tagged(tag, inner) => {
                let mut value = self.convert(inner);
                value.span = span.clone();
                NodeKind::Tagged {
                    tag: tag.to_string(),
                    value: Box::new(value),
                }
            }
            YamlDataOwned::Alias(_) => {
                self.diagnostics.push(Diagnostic::new(
                    "parse",
                    "unresolved YAML alias",
                    span.clone(),
                ));
                NodeKind::Null
            }
            YamlDataOwned::BadValue => {
                self.diagnostics.push(Diagnostic::new(
                    "parse",
                    "invalid scalar value",
                    span.clone(),
                ));
                NodeKind::Null
            }
        };
        Node { kind, span }
    }
}
