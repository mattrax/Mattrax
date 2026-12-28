//! The problems list: validity errors and lints. A row focuses its setting; a
//! row with a fix applies it.

use rune::tok::type_;
use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant};

use crate::state::State;
use crate::view::{Ctx, muted};

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let t = ctx.t;
    let mut list = col().w_full().gap(2.0).padding(8.0);
    list = list.child(
        text(format!("Problems: {}", s.problems.len()))
            .font(type_::SECTION)
            .color(t.text),
    );
    if s.problems.is_empty() {
        list = list.child(muted(ctx, "No problems."));
    }
    for (index, problem) in s.problems.iter().enumerate() {
        let severity = if problem.error { "Error" } else { "Lint" };
        let mut line = row()
            .w_full()
            .gap(10.0)
            .items_center()
            .key(format!("problem:{index}"))
            .focusable(true)
            .on_press(move |s: &mut State| s.focus_problem(index))
            .child(
                text(severity)
                    .font(type_::MONO_CAPTION)
                    .color(t.text_secondary),
            );
        if s.workspace.is_some() {
            let file = problem
                .file
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            line = line.child(text(file).font(type_::MONO_CAPTION).color(t.text));
        }
        line = line
            .child(
                text(format!("{}:{}", problem.line, problem.column))
                    .font(type_::MONO_CAPTION)
                    .color(t.text_secondary),
            )
            .child(
                text(problem.code.clone())
                    .font(type_::MONO_CAPTION)
                    .color(t.text_secondary),
            )
            .child(
                text(problem.message.clone())
                    .font(type_::BODY)
                    .color(t.text)
                    .grow(1.0),
            );
        if problem.fix.is_some() {
            line = line.child(
                Button::new("Fix")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut State, _tx: &mut Tx| s.apply_fix(index))
                    .build(ctx.k)
                    .key(format!("fix:{index}")),
            );
        }
        list = list.child(line);
    }
    col()
        .key("problems")
        .w_full()
        .h(180.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}
