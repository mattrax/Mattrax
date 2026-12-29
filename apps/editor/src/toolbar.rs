//! The main panel's header: the document's breadcrumb and its controls.

use mttx_policy::DocumentKind;
use rune::{El, Tx, row};
use rune_kit::{Button, ButtonVariant, IconButton, Kit, SegmentedControl};
use rune_theme_opencode::icons;

use crate::document::Kind;
use crate::state::{State, View};
use crate::view::Ctx;
use crate::{signature, target, ui};

pub fn header(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let mut trailing = row().gap(8.0).items_center();
    if let Some(Kind::Policy(kind)) = s.document_kind() {
        trailing = trailing.child(target::control(s, ctx, kind));
    }
    if matches!(s.document_kind(), Some(Kind::Policy(DocumentKind::AppleProfile))) {
        trailing = trailing.child(signature::control(s, ctx));
    }
    if s.doc.as_ref().is_some_and(|doc| doc.dirty) {
        trailing = trailing.child(
            Button::new("Save")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut State, tx: &mut Tx| s.save(tx))
                .build(k),
        );
    }
    trailing = trailing
        .child(segmented(s, k))
        .child(inspector_toggle(s, k));
    ui::panel_header(k, "header", breadcrumb(s, k), trailing)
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
    let folder = s
        .workspace
        .as_ref()
        .and_then(|workspace| workspace.config.parent()?.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let platform = ui::platform(doc.kind);
    let mut crumb = row()
        .gap(6.0)
        .items_center()
        .help(path.unwrap_or_else(|| "Untitled".to_owned()))
        .child(ui::badge(k, platform.letter, true).help(platform.name));
    if let Some(folder) = folder {
        crumb = crumb
            .child(ui::muted(k, folder))
            .child(ui::faint(k, " / "));
    }
    crumb = crumb.child(ui::strong(k, file));
    if doc.dirty {
        crumb = crumb.child(ui::dot(k.c.text_muted, 6.0));
    }
    crumb
}

fn segmented(s: &State, k: &Kit) -> El {
    let selected = match s.view {
        View::Form => 0,
        View::Source => 1,
    };
    SegmentedControl::new(&["Form", "Source"], Some(selected))
        .icons(&[Some(&icons::SLIDERS), Some(&icons::CODE)])
        .shortcut(0, "⌘1")
        .shortcut(1, "⌘2")
        .fit()
        .on_pick(|s: &mut State, index: usize, _tx: &mut Tx| {
            s.view = if index == 0 { View::Form } else { View::Source };
        })
        .build(k)
}

fn inspector_toggle(s: &State, k: &Kit) -> El {
    let glyph = if s.inspector.is_open() {
        &icons::LAYOUT_RIGHT_FULL
    } else {
        &icons::LAYOUT_RIGHT
    };
    IconButton::new(glyph)
        .help("Toggle inspector")
        .shortcut("⌘I")
        .on_press(|s: &mut State| s.inspector.toggle())
        .build(k)
}
