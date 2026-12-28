//! The toolbar: open, save, the form and source switch, and the signature padlock.

use mttx_policy::DocumentKind;
use rune::{Tx, row};
use rune_kit::shell::Toolbar;
use rune_kit::{Button, ButtonVariant};

use crate::document::Kind;
use crate::state::State;
use crate::view::Ctx;

pub fn bar(s: &State, ctx: &mut Ctx) -> Toolbar {
    let k = ctx.k;
    let dirty = s.doc.as_ref().is_some_and(|doc| doc.dirty);
    let save_label = if dirty { "Save •" } else { "Save" };
    let switch_label = match s.view {
        crate::state::View::Form => "Source",
        crate::state::View::Source => "Form",
    };
    let mut buttons = row()
        .gap(6.0)
        .items_center()
        .child(
            Button::new("Open…")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut State, tx: &mut Tx| s.ask_open(tx, false))
                .build(k),
        )
        .child(
            Button::new("Folder…")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut State, tx: &mut Tx| s.ask_open_folder(tx))
                .build(k),
        )
        .child(
            Button::new(save_label)
                .variant(ButtonVariant::Outline)
                .disabled(s.doc.is_none())
                .on_press(|s: &mut State, tx: &mut Tx| s.save(tx))
                .build(k),
        );
    if s.doc.is_some() {
        buttons = buttons.child(
            Button::new(switch_label)
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.toggle_view())
                .build(k),
        );
    }
    if matches!(
        s.document_kind(),
        Some(Kind::Policy(DocumentKind::AppleProfile))
    ) {
        buttons = buttons.child(crate::signature::padlock(s, ctx));
    }
    Toolbar::new()
        .title("Mattrax Policy Editor")
        .trailing(buttons)
}
