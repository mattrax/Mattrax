//! The window: the split panes, the toolbar and the main panel.

use rune::tok::{Theme, theme, type_};
use rune::{Cx, El, col, row, text};
use rune_kit::Kit;
use rune_kit::shell::SplitView;

use crate::state::{State, View};
use crate::{form, inspector, problems, sidebar, source, target, toolbar};

/// What the panels need while they are built: the kit, the theme and the overlay layer.
pub struct Ctx<'a> {
    pub k: &'a Kit,
    pub t: Theme,
    pub layer: &'a mut Vec<El>,
}

pub fn muted(ctx: &Ctx, value: impl Into<String>) -> El {
    let value: String = value.into();
    text(value).font(type_::BODY).color(ctx.t.text_secondary)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let k = rune_theme_opencode::kit(dark);
    let mut layer = Vec::new();
    let body = {
        let mut ctx = Ctx {
            k,
            t: theme(dark),
            layer: &mut layer,
        };
        let sidebar_panel = sidebar::view(s, &mut ctx);
        let inspector_panel = inspector::view(s, &mut ctx);
        let main_panel = main_panel(s, &mut ctx);
        let toolbar_bar = toolbar::bar(s, &mut ctx);
        SplitView::new(main_panel)
            .sidebar(&s.sidebar, |s: &mut State| &mut s.sidebar, sidebar_panel)
            .inspector(
                &s.inspector,
                |s: &mut State| &mut s.inspector,
                inspector_panel,
            )
            .toolbar(toolbar_bar)
            .titlebar_inset(cx.titlebar_inset())
            .build(k)
    };
    rune_kit::root(body, layer)
}

fn main_panel(s: &State, ctx: &mut Ctx) -> El {
    let mut panel = col().w_full().h_full().min_h(0.0);
    panel = panel.child(target::bar(s, ctx));
    if s.open_popup == Some(crate::state::Popup::Signature) {
        panel = panel.child(crate::signature::panel(s, ctx));
    }
    let body = match s.doc.as_ref().map(|doc| doc.kind) {
        None => empty_state(ctx),
        Some(_) if s.view == View::Form => form::view(s, ctx),
        Some(_) => source::view(s, ctx),
    };
    panel
        .child(body)
        .child(problems::view(s, ctx))
        .child(status_bar(s, ctx))
}

fn empty_state(ctx: &mut Ctx) -> El {
    col()
        .grow(1.0)
        .center()
        .gap(8.0)
        .child(
            text("Mattrax Policy Editor")
                .font(type_::TITLE)
                .color(ctx.t.text),
        )
        .child(muted(
            ctx,
            "Open a policy (⌘O), or a folder with mattrax.yaml (⌘⇧O).",
        ))
}

fn status_bar(s: &State, ctx: &mut Ctx) -> El {
    let definitions = match &s.defs {
        crate::state::Defs::Idle => "Definitions: not loaded".to_owned(),
        crate::state::Defs::Loading => "Definitions: loading…".to_owned(),
        crate::state::Defs::Ready(count) => format!("Definitions: {count}"),
        crate::state::Defs::Failed(error) => format!("Definitions: {error}"),
    };
    let saving = s
        .doc
        .as_ref()
        .filter(|doc| doc.signed && doc.dirty)
        .map(|_| "Saving removes the profile's signature.");
    let mut bar = row()
        .w_full()
        .gap(16.0)
        .padding(8.0)
        .items_center()
        .child(text(s.status.clone()).font(type_::BODY).color(ctx.t.text))
        .child(col().grow(1.0))
        .child(muted(ctx, definitions));
    if let Some(warning) = saving {
        bar = bar.child(text(warning).font(type_::BODY).color(ctx.t.text));
    }
    bar
}
