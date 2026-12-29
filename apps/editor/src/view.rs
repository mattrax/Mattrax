//! The window: the split panes and the main panel.

use rune::{Cx, El, Transition, col, el, row};
use rune_kit::shell::{SidebarToggle, SplitView, WindowTitlebar};
use rune_kit::{ControlSize, Kit};

use crate::state::{Route, State, View};
use crate::{chrome, form, home, inspector, menus, problems, sidebar, source, toolbar};

pub struct Ctx<'a> {
    pub k: &'a Kit,
    pub layer: &'a mut Vec<El>,
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.sync_menu();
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
            .sidebar_toggle(
                SidebarToggle::new()
                    .edge(chrome::toggle_edge(chrome))
                    .size(ControlSize::Large)
                    .shortcut(menus::sidebar_shortcut())
                    .in_header(),
            )
            .sidebar_padding(0.0, 12.0)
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
    menus::actions(rune_kit::root(body, layer))
}

fn main_panel(s: &State, ctx: &mut Ctx) -> El {
    let panel = col().w_full().h_full().min_h(0.0);
    if s.route == Route::Home {
        return panel.child(keyed("body-home", home::view(s, ctx)));
    }
    let body = match s.view {
        View::Form => keyed("body-form", form::view(s, ctx)),
        View::Source => keyed("body-source", source::view(s, ctx)),
    };
    panel.child(body).child(problems::view(s, ctx))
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
