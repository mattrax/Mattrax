//! Parsed configuration nodes with source spans.
//!
//! YAML and JSON both go through saphyr and become this small owned tree. Every
//! node remembers the file and byte range it came from so later stages can
//! merge, resolve tags and report diagnostics without caring about the syntax.

use std::path::{Path, PathBuf};

use saphyr::{LoadableYamlNode, MarkedYamlOwned, ScalarOwned, YamlDataOwned};
use serde_json::Value;

use crate::diagnostic::{Diagnostic, Position, Span};

/// A node in the span-carrying configuration tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// The node's value.
    pub kind: NodeKind,
    /// Where the node was written.
    pub span: Span,
}

/// A mapping entry, remembering the span of the key as well as the value.
#[derive(Clone, Debug, PartialEq)]
pub struct MapEntry {
    /// The key text.
    pub key: String,
    /// Where the key was written.
    pub key_span: Span,
    /// The value.
    pub value: Node,
}

/// The value of a configuration node.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    /// YAML null / JSON null.
    Null,
    /// A boolean.
    Bool(bool),
    /// A signed integer.
    Int(i64),
    /// An unsigned integer generated while resolving assets.
    Uint(u64),
    /// A floating-point number.
    Float(f64),
    /// A string.
    String(String),
    /// A sequence.
    Seq(Vec<Node>),
    /// A mapping with insertion order preserved.
    Map(Vec<MapEntry>),
    /// A YAML tag `!Name` applied to a node.
    Tagged {
        /// Tag text including the leading `!`, e.g. `!Secret`.
        tag: String,
        /// The tagged value.
        value: Box<Node>,
    },
}

impl Node {
    /// Construct a node.
    pub fn new(kind: NodeKind, span: Span) -> Self {
        Self { kind, span }
    }

    /// The string value, if this node is a plain string.
    pub fn as_string(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::String(value) => Some(value),
            _ => None,
        }
    }

    /// Whether two nodes came from the exact same place in the same file.
    ///
    /// A file reached twice through different `extends` branches yields nodes
    /// with identical spans; they represent one definition and are merged once.
    pub fn same_origin(&self, other: &Node) -> bool {
        self.span.file == other.span.file
            && self.span.start.offset == other.span.start.offset
            && self.span.end.offset == other.span.end.offset
    }

    /// Convert the node into a JSON value for schema validation.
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
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(item.to_json(diagnostics)?);
                }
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

/// Line and column lookup for one source file.
pub(crate) struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub(crate) fn new(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }
        Self { line_starts }
    }

    pub(crate) fn position(&self, source: &str, offset: usize) -> Position {
        let offset = offset.min(source.len());
        let line_index = match self.line_starts.binary_search(&offset) {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        };
        let line_start = self.line_starts[line_index];
        let column = source[line_start..offset].chars().count() + 1;
        Position::new(offset, line_index + 1, column)
    }

    pub(crate) fn span(&self, source: &str, file: &Path, start: usize, end: usize) -> Span {
        let start = start.min(source.len());
        let end = end.max(start).min(source.len());
        Span::new(
            file,
            self.position(source, start),
            self.position(source, end),
        )
    }
}

/// Parse a YAML or JSON document into the span-carrying node tree.
///
/// JSON is a subset of YAML's flow syntax, so one parser handles both. The
/// file extension is used by the caller only to choose how files are treated;
/// both forms produce the same tags: YAML `!Tag` nodes and the reserved
/// single-key objects `{"$tag": ...}`.
pub(crate) fn parse_document(
    file: &Path,
    source: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Node> {
    let documents = match MarkedYamlOwned::load_from_str(source) {
        Ok(documents) => documents,
        Err(error) => {
            let line_index = LineIndex::new(source);
            let char_to_byte = char_offsets(source);
            let marker = error.marker();
            let start_char = marker.index().min(char_to_byte.len().saturating_sub(1));
            let start = char_to_byte[start_char];
            let end_char = (start_char + 1).min(char_to_byte.len().saturating_sub(1));
            let end = char_to_byte[end_char].max(start);
            diagnostics.push(Diagnostic::new(
                "parse",
                error.info().to_owned(),
                line_index.span(source, file, start, end),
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
        let line_index = LineIndex::new(source);
        let char_to_byte = char_offsets(source);
        let marker = documents[1].span.start;
        let index = marker.index().min(char_to_byte.len().saturating_sub(1));
        let start = char_to_byte[index];
        diagnostics.push(Diagnostic::new(
            "parse",
            "expected a single YAML document, found multiple documents",
            line_index.span(source, file, start, start),
        ));
        return None;
    }

    let mut converter = Converter {
        file: file.to_path_buf(),
        source,
        line_index: LineIndex::new(source),
        char_to_byte: char_offsets(source),
        diagnostics,
    };
    Some(converter.convert(&documents[0]))
}

fn char_offsets(source: &str) -> Vec<usize> {
    let mut offsets: Vec<usize> = source.char_indices().map(|(index, _)| index).collect();
    offsets.push(source.len());
    offsets
}

struct Converter<'a> {
    file: PathBuf,
    source: &'a str,
    line_index: LineIndex,
    char_to_byte: Vec<usize>,
    diagnostics: &'a mut Vec<Diagnostic>,
}

impl Converter<'_> {
    fn span(&self, start_marker: saphyr::Marker, end_marker: saphyr::Marker) -> Span {
        let max_index = self.char_to_byte.len().saturating_sub(1);
        let start_index = start_marker.index().min(max_index);
        let end_index = end_marker.index().min(max_index);
        let start = self.char_to_byte[start_index];
        let end = self.char_to_byte[end_index].max(start);
        self.line_index.span(self.source, &self.file, start, end)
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
