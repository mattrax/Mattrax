//! The window: the split panes and the main panel.

use rune::{Cx, El, TextStyle, Transition, Tx, col, el, icon, row, text};
use rune_kit::shell::{SidebarToggle, SplitView, WindowTitlebar};
use rune_kit::{Keybind, Kit};
use rune_theme_opencode::icons;

use crate::state::{State, Template, View};
use crate::{chrome, form, inspector, menus, problems, sidebar, source, toolbar, ui};

pub struct Ctx<'a> {
    pub k: &'a Kit,
    pub layer: &'a mut Vec<El>,
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let k = rune_theme_opencode::kit(dark);
    let chrome = chrome::plan(chrome::platform(), cx.chrome_insets().height > 0.0);
    chrome::apply(cx, chrome, k);
    let mut layer = Vec::new();
    let body = {
        let mut ctx = Ctx {
            k,
            layer: &mut layer,
        };
        let sidebar_panel = sidebar::view(s, &mut ctx);
        let main_panel = main_panel(s, &mut ctx);
        let details = inspector::panel(s, &mut ctx, chrome::FRAME);
        let split = SplitView::new(main_panel)
            .sidebar(&s.sidebar, |s: &mut State| &mut s.sidebar, sidebar_panel)
            .sidebar_toggle(SidebarToggle::new().edge(chrome::toggle_edge(chrome)).in_header())
            .titlebar_inset(chrome::lights_inset(chrome, cx.titlebar_inset()))
            .toolbar(toolbar::bar(s, &mut ctx))
            .toolbar_in_panel()
            .build(k);
        let panes = row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(col().grow(1.0).min_w(0.0).h_full().child(split))
            .child(details);
        let mut root = col().w_full().h_full().fill(k.c.bg_deep);
        if chrome::caption_row(chrome) {
            let menu = menus::app_menu(s, &mut ctx);
            root = root.child(
                WindowTitlebar::from_insets(cx.chrome_insets())
                    .key("titlebar")
                    .height(chrome::CAPTION_ROW)
                    .fill(k.c.bg_deep)
                    .leading(menu)
                    .build(k),
            );
        }
        root = root.child(panes);
        if chrome.app_menu && !chrome::caption_row(chrome) {
            let (x, y) = chrome::menu_origin();
            root = root.child(el().absolute(x, y).child(menus::app_menu(s, &mut ctx)));
        }
        root
    };
    rune_kit::root(body, layer)
}

fn main_panel(s: &State, ctx: &mut Ctx) -> El {
    let panel = col().w_full().h_full().min_h(0.0);
    match s.doc.as_ref().map(|doc| doc.kind) {
        None => panel.child(keyed("body-empty", empty_state(s, ctx))),
        Some(_) => {
            let body = match s.view {
                View::Form => keyed("body-form", form::view(s, ctx)),
                View::Source => keyed("body-source", source::view(s, ctx)),
            };
            panel.child(body).child(problems::view(s, ctx))
        }
    }
}

fn keyed(key: &str, child: El) -> El {
    col()
        .key(key)
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .transition(Transition::opacity())
        .child(child)
}

fn empty_state(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let mark = col()
        .size(40.0, 40.0)
        .radius(k.radius.md)
        .fill(k.c.icon_base)
        .center()
        .child(
            text("M")
                .font(TextStyle::new(20.0, 600.0).lh(24.0))
                .color(k.c.bg_base),
        );
    let title = text("Mattrax Policy Editor")
        .font(TextStyle::new(20.0, 600.0).lh(28.0))
        .color(k.c.text_strong);
    let list = col()
        .w_full()
        .gap(2.0)
        .child(action(
            k,
            &icons::OPEN_FILE,
            "Open policy",
            &["⌘", "O"],
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.ask_open(tx, false)))
        .child(action(
            k,
            &icons::FOLDER,
            "Open folder",
            &["⇧", "⌘", "O"],
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.ask_open_folder(tx)))
        .child(action(k, &icons::PLUS, "New Apple profile", &[])
            .on_press(|s: &mut State, _tx: &mut Tx| s.new_document(Template::AppleYaml)))
        .child(action(k, &icons::PLUS, "New Windows policy", &[])
            .on_press(|s: &mut State, _tx: &mut Tx| s.new_document(Template::Windows)))
        .child(action(k, &icons::PLUS, "New Android policy", &[])
            .on_press(|s: &mut State, _tx: &mut Tx| s.new_document(Template::Android)));
    col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .center()
        .child(
            col()
                .w(300.0)
                .gap(8.0)
                .items_center()
                .child(mark)
                .child(title)
                .child(ui::muted(
                    k,
                    "Edit Apple, Windows and Android policies with live validation.",
                ))
                .child(col().h(16.0))
                .child(list)
                .children((!s.status.is_empty()).then(|| {
                    text(s.status.clone())
                        .key("empty-status")
                        .font(TextStyle::new(13.0, 400.0).lh(18.0))
                        .color(k.c.danger.fg)
                        .wrap()
                        .w_full()
                        .align(rune::Align::Center)
                        .mt(16.0)
                })),
        )
}

fn action(k: &Kit, glyph: &'static rune::Icon, label: &str, keys: &[&str]) -> El {
    let mut row = row()
        .w_full()
        .h(32.0)
        .px(8.0)
        .gap(10.0)
        .items_center()
        .radius(k.radius.md)
        .hover_fill(k.c.hover)
        .focusable(true)
        .child(icon(glyph, 16.0).color(k.c.icon_muted))
        .child(ui::label(k, label))
        .child(ui::spacer());
    if !keys.is_empty() {
        row = row.child(Keybind::new(keys).build(k));
    }
    row
}
