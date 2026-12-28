//! The sidebar: the folder's files, and the library of definitions for the open document.

use rune::tok::type_;
use rune::{El, ScrollSpec, Tx, col, text};
use rune_kit::{List, ListItem, TextInput};

use crate::document::Kind;
use crate::library;
use crate::state::State;
use crate::view::{Ctx, muted};

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let t = ctx.t;
    let mut panel = col().w_full().h_full().min_h(0.0).padding(8.0).gap(8.0);
    if let Some(workspace) = &s.workspace {
        let mut files = List::new().empty_message("No policies");
        let config = workspace.config.clone();
        let selected = s.doc.as_ref().and_then(|doc| doc.path.clone());
        files = files.item(
            ListItem::new("mattrax.yaml")
                .selected(selected.as_deref() == Some(config.as_path()))
                .on_select(move |s: &mut State, _tx: &mut Tx| s.open_from_sidebar(config.clone())),
        );
        for (path, _) in &workspace.policies {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let open = path.clone();
            files = files.item(
                ListItem::new(name)
                    .group(path.display().to_string())
                    .selected(selected.as_deref() == Some(path.as_path()))
                    .on_select(move |s: &mut State, _tx: &mut Tx| {
                        s.open_from_sidebar(open.clone())
                    }),
            );
        }
        panel = panel
            .child(text("Files").font(type_::SECTION).color(t.text))
            .child(col().grow(1.0).min_h(0.0).child(files.build(k)));
    }
    panel = panel
        .child(text("Library").font(type_::SECTION).color(t.text))
        .child(
            TextInput::new(&s.library_query)
                .placeholder("Search definitions")
                .leading_icon(k.glyph.search)
                .on_edit(|s: &mut State| &mut s.library_query)
                .build(k),
        );
    let groups = library::groups(s);
    let body = if matches!(s.document_kind(), None | Some(Kind::Config)) {
        muted(ctx, "Open a policy to see its definitions")
    } else if groups.is_empty() {
        muted(ctx, "No definitions match")
    } else {
        let mut body = col().w_full().gap(10.0);
        for group in groups {
            body = body.child(
                text(group.header)
                    .font(type_::MONO_CAPTION)
                    .color(t.text_secondary),
            );
            for entry in group.entries {
                let target = entry.target.clone();
                let title = entry.title.clone();
                body = body.child(
                    col()
                        .w_full()
                        .gap(2.0)
                        .padding(6.0)
                        .radius(6.0)
                        .key(format!("library:{target}"))
                        .focusable(true)
                        .hover(t.card)
                        .on_press(move |s: &mut State| s.pick_library(&target, &title))
                        .child(text(entry.title).font(type_::BODY).color(t.text))
                        .child(
                            text(entry.target)
                                .font(type_::MONO_CAPTION)
                                .color(t.text_secondary),
                        ),
                );
            }
        }
        body
    };
    panel.child(
        col()
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body),
    )
}
