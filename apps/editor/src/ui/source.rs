//! The source view: the document's text, editable. Every edit re-parses and re-lints.

use std::collections::BTreeMap;

use mttx_policy::DocumentKind;
use rune::{El, LineFill, Tx, col};
use rune_kit::{CodeEditor, Kit};

use crate::document::Kind;
use crate::state::State;
use crate::ui::ctx::Ctx;

impl State {
    pub fn source_view(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let language = s
            .document_kind()
            .map_or("yaml", |kind| s.source_language(kind, &s.source.text));
        let fills = s.source_line_fills(k);
        let editor = CodeEditor::new(&s.source)
            .label("Source")
            .on_edit(|s: &mut State| s.source_edit())
            .on_change(|s: &mut State, _tx: &mut Tx| s.set_source_text())
            .language(language)
            .line_numbers(true)
            .line_fills(fills)
            .build(k);
        col().grow(1.0).min_h(0.0).w_full().child(editor)
    }
    fn source_line_fills(&self, k: &Kit) -> Vec<LineFill> {
        let s = self;
        s.source_problem_lines()
            .into_iter()
            .filter_map(|(line, error)| {
                let (start, end) = s.source_line_span(&s.source.text, line)?;
                let color = if error { k.c.danger.bg } else { k.c.warning.bg };
                Some(LineFill::new(start, end).bg(color))
            })
            .collect()
    }
    fn source_problem_lines(&self) -> Vec<(usize, bool)> {
        let s = self;
        let path = s.doc.as_ref().and_then(|doc| doc.path.clone());
        let mut lines: BTreeMap<usize, bool> = BTreeMap::new();
        for problem in s
            .problems
            .iter()
            .filter(|problem| problem.file.is_none() || problem.file == path)
        {
            let error = lines.entry(problem.line).or_insert(false);
            *error |= problem.error;
        }
        lines.into_iter().collect()
    }
}

impl State {
    fn source_language(&self, kind: Kind, text: &str) -> &'static str {
        match kind {
            Kind::Policy(DocumentKind::AppleProfile) => "xml",
            _ if text.trim_start().starts_with('{') => "json",
            _ => "yaml",
        }
    }
    fn source_line_span(&self, text: &str, line: usize) -> Option<(usize, usize)> {
        let mut start = 0;
        for (index, segment) in text.split_inclusive('\n').enumerate() {
            let content = segment.trim_end_matches(['\n', '\r']);
            if index + 1 == line {
                let end = (start + content.len().max(1)).min(text.len());
                return Some((start, end));
            }
            start += segment.len();
        }
        None
    }
}
