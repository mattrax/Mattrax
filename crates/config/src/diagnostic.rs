use annotate_snippets::{AnnotationKind, Level, Renderer, Snippet};
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Position {
    pub offset: usize,
    pub line: usize,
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
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    pub file: PathBuf,
    pub start: Position,
    pub end: Position,
}
impl Span {
    pub fn new(file: impl Into<PathBuf>, start: Position, end: Position) -> Self {
        Self {
            file: file.into(),
            start,
            end,
        }
    }
    pub fn at_file_start(file: impl Into<PathBuf>) -> Self {
        let position = Position::new(0, 1, 1);
        Self {
            file: file.into(),
            start: position.clone(),
            end: position,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub path: PathBuf,
    pub source: String,
}
impl SourceFile {
    pub fn new(path: impl Into<PathBuf>, source: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            source: source.into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondarySpan {
    pub span: Span,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub primary: Span,
    pub secondary: Vec<SecondarySpan>,
    pub help: Option<String>,
}
impl Diagnostic {
    fn with_severity(
        severity: Severity,
        code: &'static str,
        message: impl Into<String>,
        primary: Span,
    ) -> Self {
        Self {
            severity,
            code,
            message: message.into(),
            primary,
            secondary: Vec::new(),
            help: None,
        }
    }
    pub fn new(code: &'static str, message: impl Into<String>, primary: Span) -> Self {
        Self::with_severity(Severity::Error, code, message, primary)
    }
    pub fn warning(code: &'static str, message: impl Into<String>, primary: Span) -> Self {
        Self::with_severity(Severity::Warning, code, message, primary)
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
#[derive(Clone, Debug, Default)]
pub struct Diagnostics {
    diagnostics: Vec<Diagnostic>,
    sources: Vec<SourceFile>,
}
impl Diagnostics {
    pub fn from_parts(diagnostics: Vec<Diagnostic>, sources: Vec<SourceFile>) -> Self {
        Self {
            diagnostics,
            sources,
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
        let mut files: Vec<&Path> = vec![&diagnostic.primary.file];
        for secondary in &diagnostic.secondary {
            if !files.contains(&secondary.span.file.as_path()) {
                files.push(&secondary.span.file);
            }
        }
        let mut elements: Vec<annotate_snippets::Element<'_>> = Vec::new();
        for file in files {
            let Some(source) = self.sources.iter().find(|source| source.path == *file) else {
                continue;
            };
            if source.source.is_empty() {
                continue;
            }
            let len = source.source.len();
            let mut snippet =
                Snippet::source(source.source.as_str()).path(file.display().to_string());
            if diagnostic.primary.file == *file {
                snippet = snippet.annotation(AnnotationKind::Primary.span(byte_range(
                    &diagnostic.primary,
                    len,
                    &source.source,
                )));
            }
            for secondary in diagnostic.secondary.iter().filter(|s| s.span.file == *file) {
                let range = byte_range(&secondary.span, len, &source.source);
                snippet = snippet.annotation(
                    AnnotationKind::Context
                        .span(range)
                        .label(secondary.label.clone()),
                );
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
