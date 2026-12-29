//! The sidebar: the top actions, the folder's files, and the library of definitions for the open document.

use std::path::Path;

use rune::{Cursor, El, Icon, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Kit, Placement, Popover, TextInput};
use rune_theme_opencode::icons::{
    MAGNIFYING_GLASS, OPEN_FILE, OUTLINE_CHEVRON_DOWN, OUTLINE_CHEVRON_RIGHT, PLUS, PLUS_SMALL,
    XMARK_SMALL,
};

use crate::document::Kind;
use crate::glyphs;
use crate::library;
use crate::logos;
use crate::menus::{self, Cmd, MAC};
use crate::state::{Defs, Popup, Route, State, Workspace};
use crate::ui::{self, Mark, ROW_H, Tone};
use crate::view::Ctx;

const ACTION_H: f32 = 28.0;
const RADIUS: f32 = 6.0;

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let mut panel = col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(8.0)
        .pr(0.0)
        .gap(8.0)
        .child(actions(k, ctx.layer, s));
    if let Some(workspace) = &s.workspace {
        panel = panel.child(files(s, k, workspace));
    }
    panel.child(library_section(s, k))
}

fn actions(k: &Kit, layer: &mut Vec<El>, s: &State) -> El {
    let new_menu = Popover::new("sidebar:new-menu")
        .trigger(
            action(k, "sidebar:new", &PLUS, "New", "mod+n", false)
                .on_press(|s: &mut State| s.toggle_popup(Popup::New)),
        )
        .placement(Placement::Right)
        .padding(4.0)
        .width(220.0)
        .open(s.open_popup == Some(Popup::New))
        .on_close(|s: &mut State| s.close_popup())
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(choice(
                    k,
                    "new:apple",
                    Some(Mark::Logo(&logos::APPLE)),
                    "Apple profile",
                    "mod+alt+1",
                    |s: &mut State, tx: &mut Tx| menus::run(s, Cmd::NewApple, tx),
                ))
                .child(choice(
                    k,
                    "new:windows",
                    Some(Mark::Logo(&logos::WINDOWS)),
                    "Windows policy",
                    "mod+alt+2",
                    |s: &mut State, tx: &mut Tx| menus::run(s, Cmd::NewWindows, tx),
                ))
                .child(choice(
                    k,
                    "new:android",
                    Some(Mark::Logo(&logos::ANDROID)),
                    "Android policy",
                    "mod+alt+3",
                    |s: &mut State, tx: &mut Tx| menus::run(s, Cmd::NewAndroid, tx),
                )),
        )
        .build(k, layer);
    let home = action(
        k,
        "sidebar:home",
        &glyphs::HOME,
        "Home",
        "mod+shift+h",
        s.route == Route::Home,
    )
    .on_press(|s: &mut State| s.show_home());
    let open = open_row(k, layer, s);
    col()
        .key("sidebar:actions")
        .w_full()
        .gap(2.0)
        .child(new_menu)
        .child(home)
        .child(open)
}

fn open_row(k: &Kit, layer: &mut Vec<El>, s: &State) -> El {
    if MAC {
        return action(k, "sidebar:open", &OPEN_FILE, "Open", "mod+o", false)
            .on_press(|s: &mut State, tx: &mut Tx| s.ask_open_any(tx));
    }
    Popover::new("sidebar:open-menu")
        .trigger(
            action(k, "sidebar:open", &OPEN_FILE, "Open", "mod+o", false)
                .on_press(|s: &mut State| s.toggle_popup(Popup::Open)),
        )
        .placement(Placement::Right)
        .padding(4.0)
        .width(220.0)
        .open(s.open_popup == Some(Popup::Open))
        .on_close(|s: &mut State| s.close_popup())
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(choice(
                    k,
                    "open:file",
                    None,
                    "File…",
                    "",
                    |s: &mut State, tx: &mut Tx| s.ask_open(tx, false),
                ))
                .child(choice(
                    k,
                    "open:folder",
                    None,
                    "Folder…",
                    "mod+shift+o",
                    |s: &mut State, tx: &mut Tx| s.ask_open_folder(tx),
                )),
        )
        .build(k, layer)
}

fn action(k: &Kit, key: &str, glyph: &'static Icon, label: &str, spec: &str, selected: bool) -> El {
    let mut item = row()
        .key(key.to_owned())
        .w_full()
        .h(ACTION_H)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(RADIUS)
        .hover_group()
        .hover(k.c.hover)
        .press(k.c.pressed)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .child(
            icon(glyph, 16.0)
                .color(if selected {
                    k.c.icon_base
                } else {
                    k.c.icon_muted
                })
                .group_color(k.c.icon_base),
        )
        .child(
            text(label.to_owned())
                .font(k.ty.text_small_medium)
                .color(if selected {
                    k.c.text_strong
                } else {
                    k.c.text_weak
                })
                .group_color(k.c.text_base),
        )
        .child(ui::spacer())
        .child(ui::faint(k, menus::shortcut_label(spec, MAC)));
    if selected {
        item = item.fill(k.c.layer_02);
    }
    item
}

fn choice(
    k: &Kit,
    key: &str,
    mark: Option<Mark>,
    label: &str,
    spec: &str,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let mut item = row()
        .key(format!("sidebar:choice:{key}"))
        .w_full()
        .h(ROW_H)
        .px(6.0)
        .gap(8.0)
        .center_y()
        .radius(RADIUS)
        .hover(k.c.hover)
        .press(k.c.pressed)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.close_popup();
            press(s, tx);
        });
    if let Some(mark) = mark {
        item = item.child(ui::mark(k, mark, false));
    }
    item = item
        .child(ui::label(k, label.to_owned()))
        .child(ui::spacer());
    if !spec.is_empty() {
        item = item.child(ui::faint(k, menus::shortcut_label(spec, MAC)));
    }
    item
}

fn files(s: &State, k: &Kit, workspace: &Workspace) -> El {
    let collapsed = s.collapsed.contains("sidebar:files");
    let mut section = col()
        .key("sidebar:files-section")
        .w_full()
        .gap(2.0)
        .child(disclosure(
            k,
            "sidebar:files".to_owned(),
            files_title(k, workspace),
            Some(ui::close_button(k, "Close folder", "close-folder")),
            collapsed,
        ));
    if !collapsed {
        let mut list = col()
            .key("sidebar:files-list")
            .w_full()
            .gap(2.0)
            .child(file_row(s, k, &workspace.config, Some(Kind::Config)));
        for (path, _) in &workspace.policies {
            list = list.child(file_row(s, k, path, Kind::from_path(path)));
        }
        section = section.child(list);
    }
    section
}

fn files_title(k: &Kit, workspace: &Workspace) -> El {
    let name = workspace
        .folder_name()
        .unwrap_or_else(|| "Files".to_owned());
    ui::heading(k, &name)
}

fn file_row(s: &State, k: &Kit, path: &Path, kind: Option<Kind>) -> El {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let open = s.doc.as_ref().and_then(|doc| doc.path.as_deref()) == Some(path);
    let dirty = open && s.doc.as_ref().is_some_and(|doc| doc.dirty);
    let glyph = kind.map_or(Mark::Tile("?"), |kind| ui::platform(kind).mark);
    let path_buf = path.to_path_buf();
    let mut item = row()
        .key(format!("sidebar:file:{}", path.display()))
        .w_full()
        .h(ROW_H)
        .px(6.0)
        .gap(8.0)
        .center_y()
        .radius(RADIUS)
        .hover(k.c.hover)
        .press(k.c.pressed)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .help(path.display().to_string())
        .on_press(move |s: &mut State| s.open_from_sidebar(path_buf.clone()));
    if open {
        item = item.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(RADIUS)
                .fill(k.c.layer_02)
                .matched("sidebar-selection")
                .matched_in_place(),
        );
    }
    item = item.child(ui::mark(k, glyph, open).key("badge")).child(
        text(name)
            .key("name")
            .font(k.ty.text_small)
            .color(if open { k.c.text_strong } else { k.c.text_base })
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    let (count, error) = problems(s, path, open);
    if count > 0 {
        let tone = if error { Tone::Danger } else { Tone::Warning };
        item = item.child(ui::count(k, count, tone).key("count"));
    }
    if dirty {
        item = item.child(ui::dot(k.c.icon_base, 6.0).key("dirty"));
    }
    item
}

fn problems(s: &State, path: &Path, open: bool) -> (usize, bool) {
    s.problems
        .iter()
        .filter(|problem| match &problem.file {
            Some(file) => file.as_path() == path,
            None => open,
        })
        .fold((0, false), |(count, error), problem| {
            (count + 1, error || problem.error)
        })
}

fn disclosure(k: &Kit, key: String, title: El, end: Option<El>, collapsed: bool) -> El {
    let toggle = key.clone();
    let chevron = if collapsed {
        &OUTLINE_CHEVRON_RIGHT
    } else {
        &OUTLINE_CHEVRON_DOWN
    };
    let mut item = row()
        .key(key)
        .hover_group()
        .w_full()
        .h(ROW_H)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(RADIUS)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.toggle_collapsed(&toggle))
        .child(icon(chevron, 16.0).color(k.c.icon_faint))
        .child(title)
        .child(ui::spacer());
    if let Some(end) = end {
        item = item.child(end);
    }
    item
}

fn library_section(s: &State, k: &Kit) -> El {
    let collapsed = s.collapsed.contains("sidebar:library");
    let groups = library::groups(s);
    let total: usize = groups.iter().map(|group| group.entries.len()).sum();
    let mut section = col()
        .key("sidebar:library-section")
        .w_full()
        .min_h(0.0)
        .gap(4.0)
        .grow(if collapsed { 0.0 } else { 1.0 })
        .child(disclosure(
            k,
            "sidebar:library".to_owned(),
            ui::heading(k, "Library"),
            (total > 0).then(|| ui::faint(k, total.to_string())),
            collapsed,
        ));
    if collapsed {
        return section;
    }
    section = section.child(filter_field(s, k));
    let filtering = !s.library_query.text.is_empty();
    let body = if matches!(s.document_kind(), None | Some(Kind::Config)) {
        ui::empty(k, "Open a policy", "to browse its definitions")
    } else if matches!(s.defs, Defs::Idle | Defs::Loading) {
        ui::empty(
            k,
            "Loading definitions",
            "This takes a moment the first time",
        )
    } else if matches!(s.defs, Defs::Failed(_)) {
        ui::empty(
            k,
            "Definitions unavailable",
            "See the status bar for details",
        )
    } else if groups.is_empty() {
        ui::empty(k, "No matches", "Try another search")
    } else {
        library_groups(s, k, groups, filtering)
    };
    section.child(
        col()
            .key("sidebar:library-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body),
    )
}

fn quiet_palette(k: &Kit) -> Kit {
    let mut quiet = k.clone();
    quiet.c.text_base = k.c.text_weak;
    quiet.c.icon_muted = k.c.icon_faint;
    quiet
}

fn filter_field(s: &State, k: &Kit) -> El {
    let quiet = quiet_palette(k);
    let mut field = TextInput::new(&s.library_query)
        .placeholder("Filter definitions")
        .leading_icon(&MAGNIFYING_GLASS)
        .plain()
        .height(ROW_H)
        .width(None)
        .on_edit(|s: &mut State| &mut s.library_query);
    if !s.library_query.text.is_empty() {
        field = field.trailing(clear_filter(k));
    }
    field.build(&quiet).key("library-filter")
}

fn clear_filter(k: &Kit) -> El {
    el().size(20.0, 20.0)
        .radius(RADIUS)
        .center()
        .hover(k.c.hover)
        .press(k.c.pressed)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| s.library_query = TextEdit::new(""))
        .child(icon(&XMARK_SMALL, 16.0).color(k.c.icon_muted))
}

fn library_groups(s: &State, k: &Kit, groups: Vec<library::Group>, filtering: bool) -> El {
    let mut body = col().w_full().gap(2.0);
    for group in groups {
        let key = format!("library:{}", group.header);
        let collapsed = !filtering && s.collapsed.contains(&key);
        let count = group.entries.len();
        body = body.child(disclosure(
            k,
            key,
            text(group.header)
                .font(k.ty.text_small_medium)
                .color(k.c.text_weak)
                .group_color(k.c.text_base),
            Some(ui::faint(k, count.to_string())),
            collapsed,
        ));
        if collapsed {
            continue;
        }
        for entry in group.entries {
            body = body.child(entry_row(k, entry));
        }
    }
    body
}

fn entry_row(k: &Kit, entry: library::Entry) -> El {
    let target = entry.target;
    let title = entry.title;
    let press_title = title.clone();
    let press_target = target.clone();
    row()
        .key(format!("entry:{target}"))
        .w_full()
        .h(ROW_H)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(RADIUS)
        .hover_group()
        .hover(k.c.hover)
        .press(k.c.pressed)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .help(target)
        .on_press(move |s: &mut State| s.pick_library(&press_target, &press_title))
        .child(
            text(title)
                .font(k.ty.text_small)
                .color(k.c.text_weak)
                .group_color(k.c.text_base)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            icon(&PLUS_SMALL, 16.0)
                .color(k.c.icon_muted)
                .group_opacity(0.0, 1.0),
        )
}
