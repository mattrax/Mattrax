//! Source locations, diagnostics and rustc-style rendering.

use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use annotate_snippets::{AnnotationKind, Level, Renderer, Snippet};
use mttx_domain::{Issue, Severity};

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
    pub file: Arc<Path>,
    /// Start of the range.
    pub start: Position,
    /// End of the range, exclusive.
    pub end: Position,
}

impl Span {
    pub fn new(file: impl Into<Arc<Path>>, start: Position, end: Position) -> Self {
        Self {
            file: file.into(),
            start,
            end,
        }
    }

    /// A zero-width span at the start of a file.
    pub fn at_file_start(file: impl Into<Arc<Path>>) -> Self {
        let position = Position::new(0, 1, 1);
        Self {
            file: file.into(),
            start: position.clone(),
            end: position,
        }
    }

    /// Whether two spans cover the exact same bytes of the same file.
    ///
    /// A file reached twice through different `extends` branches yields nodes
    /// with identical spans; they represent one definition and are merged once.
    pub fn same_origin(&self, other: &Span) -> bool {
        self.file == other.file
            && self.start.offset == other.start.offset
            && self.end.offset == other.end.offset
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
    pub fn new(path: impl Into<PathBuf>, source: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            source: source.into(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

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
    pub fn new(span: Span, label: impl Into<String>) -> Self {
        Self {
            span,
            label: label.into(),
        }
    }
}

/// One issue found while resolving or validating configuration, located in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// The issue: its code, severity, message and pointer.
    pub issue: Issue,
    /// The main location to highlight.
    pub primary: Span,
    /// Other locations that help explain the issue.
    pub secondary: Vec<SecondarySpan>,
    /// Optional suggestion for resolving the issue.
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, primary: Span) -> Self {
        Self::from_issue(Issue::error(code, "", message), primary)
    }

    pub fn warning(code: &'static str, message: impl Into<String>, primary: Span) -> Self {
        Self::from_issue(Issue::warning(code, "", message), primary)
    }

    pub fn from_issue(issue: Issue, primary: Span) -> Self {
        Self {
            issue,
            primary,
            secondary: Vec::new(),
            help: None,
        }
    }

    pub fn with_secondary(mut self, span: Span, label: impl Into<String>) -> Self {
        self.secondary.push(SecondarySpan::new(span, label));
        self
    }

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
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_parts(diagnostics: Vec<Diagnostic>, sources: Vec<SourceFile>) -> Self {
        Self {
            diagnostics,
            sources,
        }
    }

    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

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

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter()
    }

    pub fn len(&self) -> usize {
        self.diagnostics.len()
    }

    pub fn is_empty(&self) -> bool {
        self.diagnostics.is_empty()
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
        let level = match diagnostic.issue.severity {
            Severity::Error => Level::ERROR,
            Severity::Warning => Level::WARNING,
        };
        let title = level
            .primary_title(diagnostic.issue.message.clone())
            .id(diagnostic.issue.code.as_ref());

        let mut files: Vec<&Path> = vec![&*diagnostic.primary.file];
        for secondary in &diagnostic.secondary {
            if !files.contains(&&*secondary.span.file) {
                files.push(&*secondary.span.file);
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

            if &*diagnostic.primary.file == *file {
                let range = byte_range(&diagnostic.primary, source.source.len(), &source.source);
                snippet = snippet.annotation(AnnotationKind::Primary.span(range));
            }
            for secondary in &diagnostic.secondary {
                if &*secondary.span.file == *file {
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
