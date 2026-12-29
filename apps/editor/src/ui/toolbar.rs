//! The main panel's header: the document's breadcrumb and its controls.

use mttx_policy::DocumentKind;
use rune::{El, Tx, el, icon, row};
use rune_kit::shell::Toolbar;
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, SegmentedControl};
use rune_theme_opencode::icons;

use crate::commands::{self, Cmd, MAC};
use crate::document::Kind;
use crate::state::{Route, State, View, Workspace};
use crate::ui::SIDE_SPRING;
use crate::ui::ctx::Ctx;

impl State {
    pub fn toolbar_bar(&self, ctx: &mut Ctx) -> Toolbar {
        let s = self;
        let k = ctx.k;
        let document = s.route == Route::Document && s.doc.is_some();
        let mut trailing = row().gap(8.0).items_center();
        if document {
            if let Some(Kind::Policy(kind)) = s.document_kind() {
                trailing = trailing.child(s.target_control(ctx, kind));
            }
            if matches!(
                s.document_kind(),
                Some(Kind::Policy(DocumentKind::AppleProfile))
            ) {
                trailing = trailing.child(s.signature_control(ctx));
            }
            if s.outdated {
                trailing = trailing.child(
                    Button::new("Reload")
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut State| s.reload_from_disk())
                        .build(k)
                        .key("reload"),
                );
            }
            let dirty = s.doc.as_ref().is_some_and(|doc| doc.dirty);
            let mut save = Button::new("Save")
                .variant(ButtonVariant::Submit)
                .disabled(!dirty)
                .on_press(|s: &mut State, tx: &mut Tx| s.save(tx))
                .build(k)
                .key("save")
                .opacity(if dirty { 1.0 } else { 0.0 })
                .opacity_motion(SIDE_SPRING);
            if !dirty {
                save = save.a11y_hidden();
            }
            trailing = trailing.child(save);
            trailing = trailing.child(s.toolbar_segmented(k));
        }
        trailing = trailing.child(s.toolbar_inspector_toggle(k));
        let bar = Toolbar::new().trailing(trailing);
        if document {
            bar.leading(s.toolbar_breadcrumb(k))
        } else {
            bar
        }
    }
    fn toolbar_breadcrumb(&self, k: &Kit) -> El {
        let s = self;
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
        let platform = s.mod_platform(doc.kind);
        let close = if s.workspace.is_some() {
            "Close folder"
        } else {
            "Close file"
        };
        let mut crumb = row()
            .gap(6.0)
            .items_center()
            .help(path.unwrap_or_else(|| "Untitled".to_owned()))
            .child(s.mod_mark(k, platform.mark, false).help(platform.name));
        if let Some(folder) = folder {
            crumb = crumb
                .child(s.mod_muted(k, folder))
                .child(s.mod_faint(k, " / "));
        }
        crumb = crumb.child(s.mod_strong(k, file));
        if doc.dirty {
            crumb = crumb.child(s.mod_dot(k.c.text_muted, 6.0));
        }
        crumb.child(s.mod_close_button(k, close, "close-document"))
    }
    fn toolbar_segmented(&self, k: &Kit) -> El {
        let s = self;
        let selected = match s.view {
            View::Form => 0,
            View::Source => 1,
        };
        SegmentedControl::new(&["Form", "Source"], Some(selected))
            .icons(&[Some(&icons::SLIDERS), Some(&icons::CODE)])
            .shortcut(
                0,
                commands::shortcut_label(commands::key_of(Cmd::Form), MAC),
            )
            .shortcut(
                1,
                commands::shortcut_label(commands::key_of(Cmd::Source), MAC),
            )
            .fit()
            .on_pick(|s: &mut State, index: usize, _tx: &mut Tx| {
                s.set_view(if index == 0 { View::Form } else { View::Source });
            })
            .build(k)
    }
    fn toolbar_inspector_toggle(&self, k: &Kit) -> El {
        let s = self;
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
        .shortcut(commands::shortcut_label(
            commands::key_of(Cmd::ToggleDetails),
            MAC,
        ))
        .on_press(|s: &mut State| s.toggle_inspector())
        .build(k)
        .key("inspector-toggle")
    }
}
