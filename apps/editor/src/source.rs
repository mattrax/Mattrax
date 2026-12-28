//! The source view: the document's text, editable. Every edit re-parses and re-lints.

use rune::{El, ScrollSpec, Tx, col};
use rune_kit::TextArea;

use crate::state::State;
use crate::view::{Ctx, muted};

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let location = s
        .line
        .map(|line| format!("Problem on line {line}"))
        .unwrap_or_default();
    let editor = TextArea::new(&s.source)
        .on_edit(|s: &mut State| &mut s.source)
        .on_change(|s: &mut State, _tx: &mut Tx| s.set_source_text())
        .return_inserts_newline(true)
        .build(ctx.k);
    col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .padding(8.0)
        .gap(6.0)
        .child(muted(ctx, location))
        .child(
            col()
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(editor),
        )
}
