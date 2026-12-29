//! The main panel's header: the document's breadcrumb and its controls.

use mttx_policy::DocumentKind;
use rune::{El, Tx, el, icon, row};
use rune_kit::shell::Toolbar;
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, SegmentedControl};
use rune_theme_opencode::icons;

use crate::document::Kind;
use crate::menus::{self, Cmd, MAC};
use crate::state::{Route, State, View, Workspace};
use crate::ui::SIDE_SPRING;
use crate::view::Ctx;
use crate::{signature, target, ui};

pub fn bar(s: &State, ctx: &mut Ctx) -> Toolbar {
    let k = ctx.k;
    let document = s.route == Route::Document && s.doc.is_some();
    let mut trailing = row().gap(8.0).items_center();
    if document {
        if let Some(Kind::Policy(kind)) = s.document_kind() {
            trailing = trailing.child(target::control(s, ctx, kind));
        }
        if matches!(
            s.document_kind(),
            Some(Kind::Policy(DocumentKind::AppleProfile))
        ) {
            trailing = trailing.child(signature::control(s, ctx));
        }
        if s.doc.as_ref().is_some_and(|doc| doc.dirty) {
            trailing = trailing.child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .on_press(|s: &mut State, tx: &mut Tx| s.save(tx))
                    .build(k)
                    .key("save"),
            );
        }
        trailing = trailing.child(segmented(s, k));
    }
    trailing = trailing.child(inspector_toggle(s, k));
    let bar = Toolbar::new().trailing(trailing);
    if document {
        bar.leading(breadcrumb(s, k))
    } else {
        bar
    }
}

fn breadcrumb(s: &State, k: &Kit) -> El {
    let Some(doc) = s.doc.as_ref() else {
        return row();
    };
    let path = doc.path.as_ref().map(|path| path.display().to_string());
    let file = doc
        .path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled".to_owned());
    let folder = s.workspace.as_ref().and_then(Workspace::folder_name);
    let platform = ui::platform(doc.kind);
    let close = if s.workspace.is_some() {
        "Close folder"
    } else {
        "Close file"
    };
    let mut crumb = row()
        .gap(6.0)
        .items_center()
        .help(path.unwrap_or_else(|| "Untitled".to_owned()))
        .child(ui::mark(k, platform.mark, false).help(platform.name));
    if let Some(folder) = folder {
        crumb = crumb.child(ui::muted(k, folder)).child(ui::faint(k, " / "));
    }
    crumb = crumb.child(ui::strong(k, file));
    if doc.dirty {
        crumb = crumb.child(ui::dot(k.c.text_muted, 6.0));
    }
    crumb.child(ui::close_button(k, close, "close-document"))
}

fn segmented(s: &State, k: &Kit) -> El {
    let selected = match s.view {
        View::Form => 0,
        View::Source => 1,
    };
    SegmentedControl::new(&["Form", "Source"], Some(selected))
        .icons(&[Some(&icons::SLIDERS), Some(&icons::CODE)])
        .shortcut(0, menus::shortcut_label(menus::key_of(Cmd::Form), MAC))
        .shortcut(1, menus::shortcut_label(menus::key_of(Cmd::Source), MAC))
        .fit()
        .on_pick(|s: &mut State, index: usize, _tx: &mut Tx| {
            s.view = if index == 0 { View::Form } else { View::Source };
        })
        .build(k)
}

fn inspector_toggle(s: &State, k: &Kit) -> El {
    let open = s.inspector.is_open();
    IconButton::from_el_with(move |ink| {
        el().size(16.0, 16.0)
            .child(
                icon(&icons::LAYOUT_RIGHT_FULL, 16.0)
                    .color(ink)
                    .absolute(0.0, 0.0)
                    .opacity(if open { 1.0 } else { 0.0 })
                    .opacity_motion(SIDE_SPRING),
            )
            .child(
                icon(&icons::LAYOUT_RIGHT, 16.0)
                    .color(ink)
                    .absolute(0.0, 0.0)
                    .opacity(if open { 0.0 } else { 1.0 })
                    .opacity_motion(SIDE_SPRING),
            )
    })
    .variant(IconButtonVariant::GhostMuted)
    .expanded(open)
    .help("Toggle details")
    .shortcut(menus::shortcut_label(
        menus::key_of(Cmd::ToggleDetails),
        MAC,
    ))
    .on_press(|s: &mut State| s.inspector.toggle())
    .build(k)
    .key("inspector-toggle")
}
