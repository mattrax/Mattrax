//! The source view: the document's text, editable. Every edit re-parses and re-lints.

use std::collections::BTreeMap;

use mttx_policy::DocumentKind;
use rune::{El, LineFill, Tx, col};
use rune_kit::{CodeEditor, Kit};

use crate::document::Kind;
use crate::state::State;
use crate::view::Ctx;

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let language = s
        .document_kind()
        .map_or("yaml", |kind| language(kind, &s.source.text));
    let fills = line_fills(k, s);
    let editor = CodeEditor::new(&s.source)
        .label("Source")
        .on_edit(|s: &mut State| &mut s.source)
        .on_change(|s: &mut State, _tx: &mut Tx| s.set_source_text())
        .language(language)
        .line_numbers(true)
        .line_fills(fills)
        .build(k);
    col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .child(editor)
}

fn language(kind: Kind, text: &str) -> &'static str {
    match kind {
        Kind::Policy(DocumentKind::AppleProfile) => "xml",
        _ if text.trim_start().starts_with('{') => "json",
        _ => "yaml",
    }
}

fn line_fills(k: &Kit, s: &State) -> Vec<LineFill> {
    problem_lines(s)
        .into_iter()
        .filter_map(|(line, error)| {
            let (start, end) = line_span(&s.source.text, line)?;
            let color = if error { k.c.danger.bg } else { k.c.warning.bg };
            Some(LineFill::new(start, end).bg(color))
        })
        .collect()
}

fn problem_lines(s: &State) -> Vec<(usize, bool)> {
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

fn line_span(text: &str, line: usize) -> Option<(usize, usize)> {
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
