//! Source locations, diagnostics and rustc-style rendering.

use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

use annotate_snippets::{AnnotationKind, Level, Renderer, Snippet};

/// A position in a source file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Position {
    /// Byte offset from the start of the file.
    pub offset: usize,
    /// One-indexed line number.
    pub line: usize,
    /// One-indexed column number, counted in characters.
    pub column: usize,
}

impl Position {
    /// Construct a position.
    pub fn new(offset: usize, line: usize, column: usize) -> Self {
        Self {
            offset,
            line,
            column,
        }
    }
}

/// A range in a source file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    /// The file the span belongs to, as it was reached during resolution.
    pub file: PathBuf,
    /// Start of the range.
    pub start: Position,
    /// End of the range, exclusive.
    pub end: Position,
}

impl Span {
    /// Construct a span.
    pub fn new(file: impl Into<PathBuf>, start: Position, end: Position) -> Self {
        Self {
            file: file.into(),
            start,
            end,
        }
    }

    /// A zero-width span at the start of a file.
    pub fn at_file_start(file: impl Into<PathBuf>) -> Self {
        let position = Position::new(0, 1, 1);
        Self {
            file: file.into(),
            start: position.clone(),
            end: position,
        }
    }
}

/// A source file kept alongside diagnostics so they can be rendered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    /// Path displayed in diagnostics.
    pub path: PathBuf,
    /// The file's text.
    pub source: String,
}

impl SourceFile {
    /// Construct a source file.
    pub fn new(path: impl Into<PathBuf>, source: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            source: source.into(),
        }
    }

    /// The path displayed in diagnostics.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file's text.
    pub fn source(&self) -> &str {
        &self.source
    }
}

/// An additional highlighted location attached to a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondarySpan {
    /// Where to highlight.
    pub span: Span,
    /// Short explanation shown next to the highlight.
    pub label: String,
}

impl SecondarySpan {
    /// Construct a labelled secondary span.
    pub fn new(span: Span, label: impl Into<String>) -> Self {
        Self {
            span,
            label: label.into(),
        }
    }
}

/// Whether a diagnostic blocks the configuration or is advisory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// One issue found while resolving or validating configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Whether the issue is an error or a warning.
    pub severity: Severity,
    /// A stable machine-readable code such as `missing-secret`.
    pub code: &'static str,
    /// Human-readable explanation of the issue.
    pub message: String,
    /// The main location to highlight.
    pub primary: Span,
    /// Other locations that help explain the issue.
    pub secondary: Vec<SecondarySpan>,
    /// Optional suggestion for resolving the issue.
    pub help: Option<String>,
}

impl Diagnostic {
    /// Construct an error diagnostic with only a primary span.
    pub fn new(code: &'static str, message: impl Into<String>, primary: Span) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            primary,
            secondary: Vec::new(),
            help: None,
        }
    }

    /// Construct a warning diagnostic with only a primary span.
    pub fn warning(code: &'static str, message: impl Into<String>, primary: Span) -> Self {
        Self {
            severity: Severity::Warning,
            code,
            message: message.into(),
            primary,
            secondary: Vec::new(),
            help: None,
        }
    }

    /// Add a secondary span.
    pub fn with_secondary(mut self, span: Span, label: impl Into<String>) -> Self {
        self.secondary.push(SecondarySpan::new(span, label));
        self
    }

    /// Add a help line.
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
}

/// A collection of diagnostics plus the sources needed to render them.
#[derive(Clone, Debug, Default)]
pub struct Diagnostics {
    diagnostics: Vec<Diagnostic>,
    sources: Vec<SourceFile>,
}

impl Diagnostics {
    /// Create an empty diagnostic collection.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a diagnostic collection from its parts.
    pub fn from_parts(diagnostics: Vec<Diagnostic>, sources: Vec<SourceFile>) -> Self {
        Self {
            diagnostics,
            sources,
        }
    }

    /// Add a diagnostic.
    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// Append all diagnostics and source files from another collection.
    pub fn extend(&mut self, other: Diagnostics) {
        self.diagnostics.extend(other.diagnostics);
        for source in other.sources {
            if !self
                .sources
                .iter()
                .any(|existing| existing.path == source.path)
            {
                self.sources.push(source);
            }
        }
    }

    /// The diagnostics, in the order they were discovered.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Iterate over the diagnostics.
    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter()
    }

    /// The number of diagnostics.
    pub fn len(&self) -> usize {
        self.diagnostics.len()
    }

    /// Whether there are no diagnostics.
    pub fn is_empty(&self) -> bool {
        self.diagnostics.is_empty()
    }

    /// The source files used for rendering.
    pub fn sources(&self) -> &[SourceFile] {
        &self.sources
    }

    /// Render all diagnostics in a rustc-like format.
    pub fn render(&self) -> String {
        let renderer = Renderer::plain();
        let mut rendered = Vec::with_capacity(self.diagnostics.len());
        for diagnostic in &self.diagnostics {
            rendered.push(self.render_one(&renderer, diagnostic));
        }
        rendered.join("\n\n")
    }

    fn render_one(&self, renderer: &Renderer, diagnostic: &Diagnostic) -> String {
        let level = match diagnostic.severity {
            Severity::Error => Level::ERROR,
            Severity::Warning => Level::WARNING,
        };
        let title = level
            .primary_title(diagnostic.message.clone())
            .id(diagnostic.code);

        let mut files: Vec<&Path> = vec![diagnostic.primary.file.as_path()];
        for secondary in &diagnostic.secondary {
            if !files.contains(&secondary.span.file.as_path()) {
                files.push(secondary.span.file.as_path());
            }
        }

        let mut elements: Vec<annotate_snippets::Element<'_>> = Vec::new();

        for file in &files {
            let Some(source) = self.sources.iter().find(|source| source.path == *file) else {
                continue;
            };
            if source.source.is_empty() {
                continue;
            }

            let mut snippet =
                Snippet::source(source.source.as_str()).path(file.display().to_string());

            if diagnostic.primary.file == *file {
                let range = byte_range(&diagnostic.primary, source.source.len(), &source.source);
                snippet = snippet.annotation(AnnotationKind::Primary.span(range));
            }
            for secondary in &diagnostic.secondary {
                if secondary.span.file == *file {
                    let range = byte_range(&secondary.span, source.source.len(), &source.source);
                    snippet = snippet.annotation(
                        AnnotationKind::Context
                            .span(range)
                            .label(secondary.label.clone()),
                    );
                }
            }
            elements.push(snippet.into());
        }

        if elements.is_empty() {
            elements.push(
                Level::NOTE
                    .no_name()
                    .message(format!(
                        "at {}:{}:{}",
                        diagnostic.primary.file.display(),
                        diagnostic.primary.start.line,
                        diagnostic.primary.start.column
                    ))
                    .into(),
            );
        }

        if let Some(help) = &diagnostic.help {
            elements.push(Level::HELP.message(help.clone()).into());
        }

        let report_group = title.elements(elements);
        renderer.render(&[report_group]).trim_end().to_owned()
    }
}

fn clamp_boundary(source: &str, mut offset: usize) -> usize {
    offset = offset.min(source.len());
    while offset > 0 && !source.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn byte_range(span: &Span, source_len: usize, source: &str) -> Range<usize> {
    let mut start = clamp_boundary(source, span.start.offset.min(source_len));
    let mut end = clamp_boundary(source, span.end.offset.min(source_len));
    if end < start {
        end = start;
    }
    if end == start {
        if start < source_len {
            let width = source[start..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(1);
            end = (start + width).min(source_len);
        } else if source_len > 0 {
            start = source[..source_len]
                .char_indices()
                .last()
                .map(|(index, _)| index)
                .unwrap_or(0);
            end = source_len;
        }
    }
    start..end
}

impl fmt::Display for Diagnostics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render())
    }
}

impl std::error::Error for Diagnostics {}
