//! Span-carrying YAML/JSON node trees and rustc-style diagnostics.
//!
//! YAML and JSON documents parse into a small owned tree where every node
//! remembers the file and byte range it came from, so later stages can report
//! problems at the exact place they were written.

mod decode;
mod diagnostic;
mod node;

pub use diagnostic::{Diagnostic, Diagnostics, Position, SecondarySpan, SourceFile, Span};
pub use node::{
    ByteSpans, MapEntry, Node, NodeKind, parse_document, pointer_span, serde_error_span,
};
