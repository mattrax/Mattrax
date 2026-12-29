use std::path::{Path, PathBuf};

use rune::{
    Color, Cursor, El, Icon, ScrollSpec, SurfaceFit, TextStyle, Tx, col, el, icon, row, text,
};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Keybind, Kit};
use rune_theme_opencode::icons;

use crate::commands::{self, Cmd, MAC};
use crate::document::Kind;
use crate::recents::{self, Recent, RecentKind};
use crate::state::{State, StatusTone};
use crate::ui::ctx::Ctx;
use crate::ui::{Mark, ROW_H};

const WIDTH: f32 = 720.0;
const WORDMARK_H: f32 = 26.0;
const WORDMARK_ASPECT: f32 = 922.0 / 142.0;

impl State {
    pub fn home_view(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let home = recents::home_dir();
        let now = recents::now();
        let mut page = col()
            .w_full()
            .max_w(WIDTH)
            .min_w(0.0)
            .gap(8.0)
            .items_center()
            .child(s.home_wordmark(k))
            .child(
                text("Policy Editor")
                    .font(TextStyle::new(20.0, 600.0).lh(28.0))
                    .color(k.c.text_strong),
            )
            .child(col().h(24.0));
        page = if s.recents.items().is_empty() {
            page.child(s.home_start_actions(k))
        } else {
            page.child(s.home_recent_list(k, home.as_deref(), now))
        };
        page = page.children((!s.status.text.is_empty()).then(|| {
            text(s.status.text.clone())
                .key("home-status")
                .font(TextStyle::new(13.0, 400.0).lh(18.0))
                .color(s.home_status_color(k, s.status.tone))
                .wrap()
                .w_full()
                .align(rune::Align::Center)
                .mt(16.0)
        }));
        col()
            .key("home")
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .min_w(0.0)
            .items_center()
            .px(20.0)
            .py(48.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(page)
    }

    fn home_wordmark(&self, k: &Kit) -> El {
        let s = self;
        let frame = el().w(WORDMARK_H * WORDMARK_ASPECT).h(WORDMARK_H);
        match s.wordmark.as_ref() {
            Some(image) => frame
                .pixels_fit(image.pixels(), SurfaceFit::Fit)
                .pixels_tint(k.c.text_strong),
            None => frame,
        }
    }

    fn home_current_project(&self) -> Option<PathBuf> {
        let s = self;
        s.workspace
            .as_ref()
            .and_then(|workspace| workspace.config.parent().map(Path::to_path_buf))
            .or_else(|| s.doc.as_ref().and_then(|doc| doc.path.clone()))
    }

    fn home_recent_list(&self, k: &Kit, home: Option<&Path>, now: u64) -> El {
        let s = self;
        let current = s.home_current_project();
        let mut list = col().w_full().gap(2.0);
        for recent in s.recents.items() {
            let active = current.as_deref() == Some(recent.path.as_path());
            list = list.child(s.home_recent_row(k, recent, home, now, active));
        }
        col()
            .w_full()
            .gap(8.0)
            .child(s.mod_heading(k, "Recent"))
            .child(list)
    }
}

impl State {
    fn home_status_color(&self, k: &Kit, tone: StatusTone) -> Color {
        match tone {
            StatusTone::Error => k.c.danger.fg,
            StatusTone::Info => k.c.text_muted,
        }
    }
    fn home_recent_row(
        &self,
        k: &Kit,
        recent: &Recent,
        home: Option<&Path>,
        now: u64,
        active: bool,
    ) -> El {
        let s = self;
        let mark = match recent.kind {
            RecentKind::Folder => Mark::Logo(&icons::FOLDER),
            RecentKind::File => match Kind::from_path(&recent.path) {
                Some(kind) => s.mod_platform(kind).mark,
                None => Mark::Logo(&icons::FILE_DOCUMENT),
            },
        };
        let path = recent.path.clone();
        let kind = recent.kind;
        let mut item = row()
            .key(format!("recent:{}", recent.path.display()))
            .w_full()
            .h(ROW_H)
            .px(6.0)
            .gap(8.0)
            .center_y()
            .radius(6.0)
            .hover_group()
            .hover(k.c.hover)
            .press(k.c.pressed)
            .focusable(true)
            .label(format!("Open {}", recents::name_of(&recent.path)))
            .cursor(Cursor::Pointer)
            .help(recent.path.display().to_string())
            .on_press(move |s: &mut State| s.open_recent(path.clone(), kind))
            .child(s.mod_mark(k, mark, active))
            .child(
                text(recents::name_of(&recent.path))
                    .font(k.ty.ui)
                    .color(if active {
                        k.c.text_strong
                    } else {
                        k.c.text_base
                    })
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            )
            .child(
                s.mod_faint(k, recents::display_parent(&recent.path, home))
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(s.mod_faint(k, recents::ago(now, recent.opened)))
            .child(s.home_remove_button(k, recent.path.clone()));
        if active {
            item = item.fill(k.c.layer_02);
        }
        item
    }
    fn home_remove_button(&self, k: &Kit, path: PathBuf) -> El {
        IconButton::new(&icons::CLOSE)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .label("Remove from recents")
            .help("Remove from recents")
            .on_press(move |s: &mut State| s.forget_recent(path.clone()))
            .build(k)
            .group_opacity(0.0, 1.0)
    }
    fn home_start_actions(&self, k: &Kit) -> El {
        let s = self;
        col()
            .w_full()
            .gap(2.0)
            .child(s.home_start_action(k, &icons::OPEN_FILE, "Open…", Cmd::Open))
            .child(s.home_start_action(k, &icons::PLUS, "New Apple profile", Cmd::NewApple))
            .child(s.home_start_action(k, &icons::PLUS, "New Windows policy", Cmd::NewWindows))
            .child(s.home_start_action(k, &icons::PLUS, "New Android policy", Cmd::NewAndroid))
    }
    fn home_start_action(&self, k: &Kit, glyph: &'static Icon, label: &str, cmd: Cmd) -> El {
        let s = self;
        let caps = commands::keycaps(commands::key_of(cmd), MAC);
        let keys: Vec<&str> = caps.iter().map(String::as_str).collect();
        row()
            .key(format!("home-start:{}", cmd.id()))
            .w_full()
            .h(32.0)
            .px(8.0)
            .gap(10.0)
            .items_center()
            .radius(k.radius.md)
            .hover_fill(k.c.hover)
            .focusable(true)
            .label(label.to_owned())
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| s.menus_run(cmd, tx))
            .child(icon(glyph, 16.0).color(k.c.icon_muted))
            .child(s.mod_label(k, label))
            .child(s.mod_spacer())
            .child(Keybind::new(&keys).build(k))
    }
}
