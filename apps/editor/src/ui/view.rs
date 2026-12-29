//! The window: the split panes and the main panel.

use std::time::Duration;

use rune::{Cx, El, Spring, Transition, col, el, row};
use rune_kit::ControlSize;
use rune_kit::shell::{PaneMotion, SidebarPeek, SidebarToggle, SplitView, WindowTitlebar};

use crate::commands;
use crate::state::{Route, State, View};
use crate::ui::ctx::Ctx;
use crate::ui::{chrome, menus};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    menus::sync_menu(s);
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
        let sidebar_panel = s.sidebar_view(&mut ctx);
        let main_panel = s.view_main_panel(&mut ctx);
        let details = s.inspector_panel(&mut ctx, chrome::FRAME);
        let split = s.window_split(chrome, cx, main_panel, sidebar_panel, details, &mut ctx);
        let panes = row().w_full().grow(1.0).min_h(0.0).child(split);
        let mut root = col().w_full().h_full().fill(k.c.bg_deep);
        if chrome::caption_row(chrome) {
            let menu = s.menus_app_menu(&mut ctx);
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
            root = root.child(el().absolute(x, y).child(s.menus_app_menu(&mut ctx)));
        }
        root
    };
    menus::actions(rune_kit::root(body, layer))
}

impl State {
    fn window_split(
        &self,
        chrome: chrome::Chrome,
        cx: &Cx<State>,
        main_panel: El,
        sidebar_panel: El,
        details: El,
        ctx: &mut Ctx,
    ) -> El {
        let s = self;
        SplitView::new(main_panel)
            .sidebar(&s.sidebar, |s: &mut State| s.sidebar_mut(), sidebar_panel)
            .inspector(&s.inspector, |s: &mut State| s.inspector_mut(), details)
            .sidebar_toggle(
                SidebarToggle::new()
                    .edge(chrome::toggle_edge(chrome))
                    .size(ControlSize::Large)
                    .shortcut(commands::sidebar_shortcut())
                    .in_header(),
            )
            .sidebar_padding(0.0, 12.0)
            .titlebar_inset(chrome::lights_inset(chrome, cx.titlebar_inset()))
            .toolbar(s.toolbar_bar(ctx))
            .toolbar_in_panel()
            .pane_motion(
                PaneMotion::new()
                    .spring(Spring::new(0.28, 0.0))
                    .scale_with_width(480.0, 0.15, 0.3)
                    .fade_tail(0.15),
            )
            .sidebar_peek(
                SidebarPeek::new()
                    .edge(16.0, Duration::from_millis(40))
                    .toggle_delay(Duration::from_millis(80))
                    .below(chrome::FRAME + crate::ui::BAR_H)
                    .hold(15.0, Duration::from_millis(100))
                    .spring(Spring::new(0.18, 0.0)),
            )
            .reduced_motion(cx.is_reduced_motion())
            .build(ctx.k)
    }

    fn view_main_panel(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let panel = col().w_full().h_full().min_h(0.0);
        if s.route == Route::Home {
            return panel.child(s.view_keyed("body-home", s.home_view(ctx)));
        }
        let body = match s.view {
            View::Form => s.view_keyed("body-form", s.form_view(ctx)),
            View::Source => s.view_keyed("body-source", s.source_view(ctx)),
        };
        let panel = panel.child(body);
        let panel = if matches!(s.document_kind(), Some(crate::document::Kind::Policy(_))) {
            panel.child(s.library_bar_view(ctx))
        } else {
            panel
        };
        panel.child(s.problems_view(ctx))
    }
}

impl State {
    fn view_keyed(&self, key: &str, child: El) -> El {
        col()
            .key(key)
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .transition(Transition::opacity())
            .child(child)
    }
}
