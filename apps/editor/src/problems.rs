//! The problems drawer: validity errors and lints, the status line and the definitions state.
//! A row focuses its setting; a row with a fix applies it. The grip resizes the open drawer.

use std::f32::consts::FRAC_PI_2;
use std::path::PathBuf;

use rune::{Color, Cursor, Drag, El, Phase, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Spinner};
use rune_theme_opencode::icons::{CIRCLE_CHECK, CIRCLE_X, OUTLINE_CHEVRON_RIGHT, WARNING};

use crate::document::Problem;
use crate::state::{Defs, State, Status, StatusTone};
use crate::ui::{self, Tone};
use crate::view::Ctx;

const HEADER_H: f32 = 32.0;
const ROW_H: f32 = 28.0;
const GRIP_H: f32 = 6.0;
const DEFAULT_HEIGHT: f32 = 200.0;

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let body_h = if s.problems_open {
        s.problems_height
    } else {
        0.0
    };
    let mut drawer = col()
        .key("problems")
        .w_full()
        .min_h(0.0)
        .motion(k.motion.disclosure)
        .child(header(s, ctx))
        .child(body(s, ctx, body_h));
    if s.problems_open {
        drawer = drawer.child(grip());
    }
    drawer
}

fn header(s: &State, ctx: &Ctx) -> El {
    let k = ctx.k;
    let (errors, lints) = tally(&s.problems);
    let mut bar = row()
        .key("problems:toggle")
        .w_full()
        .h(HEADER_H)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .focusable(true)
        .hover(k.c.hover)
        .on_press(|s: &mut State| s.toggle_problems())
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h(1.0)
                .fill(k.c.border_weak),
        )
        .child(
            icon(&OUTLINE_CHEVRON_RIGHT, 14.0)
                .color(k.c.icon_muted)
                .icon_rotation(if s.problems_open { FRAC_PI_2 } else { 0.0 })
                .token_motion(k.motion.disclosure),
        )
        .child(
            text("Problems")
                .font(k.ty.text_small_medium)
                .color(k.c.text_muted),
        );
    if errors > 0 {
        bar = bar.child(ui::count(k, errors, Tone::Danger));
    }
    if lints > 0 {
        bar = bar.child(ui::count(k, lints, Tone::Warning));
    }
    if errors == 0 && lints == 0 {
        bar = bar
            .child(icon(&CIRCLE_CHECK, 14.0).color(k.c.success.fg))
            .child(ui::faint(k, "No problems"));
    }
    bar.child(ui::spacer())
        .child(
            status_line(k, &s.status)
                .wrap()
                .max_lines(1)
                .shrink()
                .min_w(0.0),
        )
        .child(definitions(s, ctx))
}

fn status_line(k: &Kit, status: &Status) -> El {
    match status.tone {
        StatusTone::Info => ui::faint(k, status.text.clone()),
        StatusTone::Error => text(status.text.clone())
            .font(k.ty.text_xsmall)
            .color(k.c.danger.fg),
    }
}

fn definitions(s: &State, ctx: &Ctx) -> El {
    let k = ctx.k;
    match &s.defs {
        Defs::Idle => ui::faint(k, "Definitions not loaded"),
        Defs::Loading => row()
            .gap(6.0)
            .center_y()
            .child(Spinner::new().size(12.0).color(k.c.icon_muted).build(k))
            .child(ui::faint(k, "Loading definitions")),
        Defs::Ready(count) => ui::faint(k, format!("{count} definitions")),
        Defs::Failed(error) => row()
            .gap(6.0)
            .center_y()
            .child(icon(&WARNING, 14.0).color(k.c.danger.fg))
            .child(
                text(error.clone())
                    .wrap()
                    .font(k.ty.text_xsmall)
                    .color(k.c.danger.fg)
                    .max_lines(1),
            ),
    }
}

fn body(s: &State, ctx: &mut Ctx, height: f32) -> El {
    let k = ctx.k;
    let mut list = col().w_full().px(4.0).py(4.0);
    if s.problems.is_empty() {
        list = list.child(ui::empty(
            k,
            "No problems",
            "Validity errors and lints show up here.",
        ));
    }
    let folder = s.workspace.is_some();
    for (index, problem) in s.problems.iter().enumerate() {
        list = list.child(line(ctx, index, problem, folder));
    }
    col()
        .key("problems:body")
        .w_full()
        .h(height)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}

fn line(ctx: &mut Ctx, index: usize, problem: &Problem, folder: bool) -> El {
    let k = ctx.k;
    let glyph = if problem.error {
        icon(&CIRCLE_X, 14.0).color(k.c.danger.fg)
    } else {
        icon(&WARNING, 14.0).color(k.c.warning.fg)
    };
    let mut line = row()
        .key(format!("problem:{index}"))
        .w_full()
        .h(ROW_H)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .hover(k.c.hover)
        .focusable(true)
        .help(problem.code.clone())
        .on_press(move |s: &mut State| s.focus_problem(index))
        .child(glyph)
        .child(
            text(problem.message.clone())
                .wrap()
                .font(k.ty.text_small)
                .color(k.c.text_base)
                .max_lines(1)
                .grow(1.0)
                .min_w(0.0),
        );
    let file = if folder {
        file_name(problem.file.as_ref())
    } else {
        None
    };
    if let Some(name) = file {
        line = line.child(ui::faint(k, name));
    }
    line = line.child(ui::faint(k, location(problem)));
    if problem.fix.is_some() {
        line = line.child(
            Button::new("Fix")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut State, _tx: &mut Tx| s.apply_fix(index))
                .build(k)
                .key(format!("fix:{index}")),
        );
    }
    line
}

fn grip() -> El {
    el().absolute(0.0, -GRIP_H / 2.0)
        .w_full()
        .h(GRIP_H)
        .hit()
        .fill(Color::TRANSPARENT)
        .cursor(Cursor::ResizeRow)
        .key("problems:grip")
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => d.data = s.problems_height,
            Phase::Move => {
                s.resize_problems(d.data - d.dy);
                tx.instant();
            }
            Phase::Up => {}
        })
        .on_double_press(|s: &mut State| s.resize_problems(DEFAULT_HEIGHT))
}

pub fn tally(problems: &[Problem]) -> (usize, usize) {
    let errors = problems.iter().filter(|problem| problem.error).count();
    (errors, problems.len() - errors)
}

pub fn location(problem: &Problem) -> String {
    format!("Ln {}, Col {}", problem.line, problem.column)
}

fn file_name(file: Option<&PathBuf>) -> Option<String> {
    file.and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
}
