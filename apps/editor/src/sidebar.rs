//! The sidebar: the top actions, the folder's files, and the library of definitions for the open document.

use std::path::Path;

use rune::{Cursor, El, Icon, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Kit, Placement, Popover, TextInput};
use rune_theme_opencode::icons::{
    FOLDER, MAGNIFYING_GLASS, OPEN_FILE, OUTLINE_CHEVRON_DOWN, OUTLINE_CHEVRON_RIGHT, PLUS,
    PLUS_SMALL, XMARK_SMALL,
};

use crate::document::Kind;
use crate::library;
use crate::state::{Defs, Popup, State, Template, Workspace};
use crate::ui::{self, ROW_H, Tone};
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
        .gap(8.0)
        .child(actions(k, ctx.layer, s));
    if let Some(workspace) = &s.workspace {
        panel = panel.child(files(s, k, workspace));
    }
    panel.child(library_section(s, k))
}

fn actions(k: &Kit, layer: &mut Vec<El>, s: &State) -> El {
    let new_policy = action(k, "sidebar:new-policy", &PLUS, "New policy", "")
        .on_press(|s: &mut State| s.toggle_popup(Popup::New));
    let new_menu = Popover::new("sidebar:new-menu")
        .trigger(new_policy)
        .placement(Placement::Right)
        .padding(4.0)
        .width(220.0)
        .open(s.open_popup == Some(Popup::New))
        .on_close(|s: &mut State| s.close_popup())
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(new_item(k, "Apple profile", "A", Template::AppleYaml))
                .child(new_item(k, "Windows policy", "W", Template::Windows))
                .child(new_item(k, "Android policy", "D", Template::Android)),
        )
        .build(k, layer);
    col()
        .w_full()
        .gap(2.0)
        .child(
            action(k, "sidebar:open-policy", &OPEN_FILE, "Open policy…", "⌘O")
                .on_press(|s: &mut State, tx: &mut Tx| s.ask_open(tx, false)),
        )
        .child(
            action(k, "sidebar:open-folder", &FOLDER, "Open folder…", "⇧⌘O")
                .on_press(|s: &mut State, tx: &mut Tx| s.ask_open_folder(tx)),
        )
        .child(new_menu)
}

fn action(k: &Kit, key: &str, glyph: &'static Icon, label: &str, shortcut: &str) -> El {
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
        .child(icon(glyph, 16.0).color(k.c.icon_muted).group_color(k.c.icon_base))
        .child(
            text(label.to_owned())
                .font(k.ty.text_small_medium)
                .color(k.c.text_weak)
                .group_color(k.c.text_base),
        )
        .child(ui::spacer());
    if !shortcut.is_empty() {
        item = item.child(ui::faint(k, shortcut.to_owned()).group_opacity(0.0, 1.0));
    }
    item
}

fn new_item(k: &Kit, label: &str, letter: &str, template: Template) -> El {
    row()
        .key(format!("sidebar:new:{label}"))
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
        .on_press(move |s: &mut State| {
            s.new_document(template);
            s.close_popup();
        })
        .child(ui::badge(k, letter, false))
        .child(ui::label(k, label.to_owned()))
}

fn files(s: &State, k: &Kit, workspace: &Workspace) -> El {
    let collapsed = s.collapsed.contains("sidebar:files");
    let mut section = col().w_full().gap(2.0).child(disclosure(
        k,
        "sidebar:files".to_owned(),
        ui::heading(k, "Files"),
        None,
        collapsed,
    ));
    if !collapsed {
        let mut list =
            col()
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

fn file_row(s: &State, k: &Kit, path: &Path, kind: Option<Kind>) -> El {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let open = s.doc.as_ref().and_then(|doc| doc.path.as_deref()) == Some(path);
    let dirty = open && s.doc.as_ref().is_some_and(|doc| doc.dirty);
    let letter = kind.map_or("?", |kind| ui::platform(kind).letter);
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
    item = item.child(ui::badge(k, letter, open).key("badge")).child(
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

fn disclosure(k: &Kit, key: String, title: El, count: Option<usize>, collapsed: bool) -> El {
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
    if let Some(count) = count {
        item = item.child(ui::faint(k, count.to_string()));
    }
    item
}

fn library_section(s: &State, k: &Kit) -> El {
    let collapsed = s.collapsed.contains("sidebar:library");
    let groups = library::groups(s);
    let total: usize = groups.iter().map(|group| group.entries.len()).sum();
    let mut section = col()
        .w_full()
        .min_h(0.0)
        .gap(4.0)
        .grow(if collapsed { 0.0 } else { 1.0 })
        .child(disclosure(
            k,
            "sidebar:library".to_owned(),
            ui::heading(k, "Library"),
            (total > 0).then_some(total),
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
        ui::empty(k, "Loading definitions", "This takes a moment the first time")
    } else if matches!(s.defs, Defs::Failed(_)) {
        ui::empty(k, "Definitions unavailable", "See the status bar for details")
    } else if groups.is_empty() {
        ui::empty(k, "No matches", "Try another search")
    } else {
        library_groups(s, k, groups, filtering)
    };
    section.child(
        col()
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
    field.build(&quiet)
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
            Some(count),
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
