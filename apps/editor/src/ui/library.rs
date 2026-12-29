//! The configurations bar: a searchable list of definitions that add or remove a component
//! from the open policy.

use std::f32::consts::FRAC_PI_2;

use rune::{Color, Cursor, El, ScrollSpec, col, el, icon, row, text};
use rune_kit::TextInput;
use rune_theme_opencode::icons::{
    CHECK, MAGNIFYING_GLASS, OUTLINE_CHEVRON_RIGHT, PLUS_SMALL, XMARK_SMALL,
};

use crate::library;
use crate::state::{Defs, State};
use crate::ui::ROW_H;
use crate::ui::ctx::Ctx;

const BAR_H: f32 = 32.0;
const LIST_H: f32 = 232.0;
const RADIUS: f32 = 6.0;

impl State {
    pub fn library_bar_view(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let open = s.library_open;
        let all = library::groups(s.document_kind(), "", &s.catalog);
        let total: usize = all.iter().map(|group| group.entries.len()).sum();
        let header = row()
            .key("library-bar")
            .w_full()
            .h(BAR_H)
            .px(12.0)
            .gap(8.0)
            .center_y()
            .focusable(true)
            .label("Toggle configurations")
            .hover(k.c.hover)
            .on_press(|s: &mut State| s.toggle_library())
            .child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h(1.0)
                    .fill(k.c.border_weak),
            )
            .child(
                icon(&OUTLINE_CHEVRON_RIGHT, 14.0)
                    .color(k.c.icon_muted)
                    .icon_rotation(if open { FRAC_PI_2 } else { 0.0 })
                    .token_motion(k.motion.disclosure),
            )
            .child(
                text("Configurations")
                    .font(k.ty.text_small_medium)
                    .color(k.c.text_muted),
            )
            .child(s.mod_count(k, total, crate::ui::Tone::Neutral))
            .child(s.mod_spacer());
        let header = if open {
            header.child(s.mod_faint(k, "Add or remove components"))
        } else {
            header.child(s.mod_faint(k, "Browse and add configurations"))
        };
        let mut bar = col().key("library-panel").w_full().min_h(0.0).child(header);
        if open {
            bar = bar.child(s.library_bar_body(ctx));
        }
        bar
    }

    fn library_bar_body(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let groups = library::groups(s.document_kind(), &s.library_query.text, &s.catalog);
        let filtering = !s.library_query.text.is_empty();
        let content = if matches!(s.defs, Defs::Idle | Defs::Loading) {
            s.mod_empty(
                k,
                "Loading configurations",
                "This takes a moment the first time",
            )
        } else if matches!(s.defs, Defs::Failed(_)) {
            s.mod_empty(
                k,
                "Configurations unavailable",
                "See the status bar for details",
            )
        } else if groups.is_empty() {
            s.mod_empty(k, "No matches", "Try another search")
        } else {
            let mut list = col().w_full().gap(2.0);
            for group in groups {
                let key = format!("library:{}", group.header);
                let collapsed = !filtering && s.collapsed.contains(&key);
                let count = group.entries.len();
                let toggle = key.clone();
                list = list.child(
                    row()
                        .key(key)
                        .w_full()
                        .h(ROW_H)
                        .px(6.0)
                        .gap(4.0)
                        .center_y()
                        .radius(RADIUS)
                        .hover(k.c.hover)
                        .focusable(true)
                        .label(group.header.to_owned())
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut State| s.toggle_collapsed(&toggle))
                        .child(
                            icon(&OUTLINE_CHEVRON_RIGHT, 14.0)
                                .color(k.c.icon_faint)
                                .icon_rotation(if collapsed { 0.0 } else { FRAC_PI_2 }),
                        )
                        .child(
                            text(group.header)
                                .font(k.ty.text_small_medium)
                                .color(k.c.text_weak),
                        )
                        .child(s.mod_spacer())
                        .child(s.mod_faint(k, count.to_string())),
                );
                if collapsed {
                    continue;
                }
                for entry in group.entries {
                    list = list.child(s.library_bar_entry(k, entry));
                }
            }
            list
        };
        col()
            .key("library-body")
            .w_full()
            .gap(6.0)
            .px(12.0)
            .pb(8.0)
            .child(s.library_search_field(k))
            .child(
                col()
                    .key("library-list")
                    .w_full()
                    .h(LIST_H)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(content),
            )
    }

    fn library_search_field(&self, k: &rune_kit::Kit) -> El {
        let s = self;
        let mut quiet = k.clone();
        quiet.c.text_base = k.c.text_weak;
        quiet.c.icon_muted = k.c.icon_faint;
        let mut field = TextInput::new(&s.library_query)
            .placeholder("Search configurations")
            .leading_icon(&MAGNIFYING_GLASS)
            .plain()
            .height(ROW_H)
            .width(None)
            .on_edit(|s: &mut State| s.library_filter_mut());
        if !s.library_query.text.is_empty() {
            field = field.trailing(s.library_clear_button(k));
        }
        field.build(&quiet).key("library-filter")
    }

    fn library_clear_button(&self, k: &rune_kit::Kit) -> El {
        el().size(20.0, 20.0)
            .radius(RADIUS)
            .center()
            .hover(k.c.hover)
            .press(k.c.pressed)
            .focusable(true)
            .label("Clear filter")
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut State| s.clear_library_filter())
            .child(icon(&XMARK_SMALL, 16.0).color(k.c.icon_muted))
    }

    fn library_bar_entry(&self, k: &rune_kit::Kit, entry: library::Entry) -> El {
        let s = self;
        let added = s.library_present(&entry.target);
        let target = entry.target;
        let title = entry.title;
        let press_target = target.clone();
        let press_title = title.clone();
        row()
            .key(format!("library-entry:{target}"))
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
            .label(format!(
                "{} {}",
                if added { "Remove" } else { "Add" },
                title
            ))
            .cursor(Cursor::Pointer)
            .help(target.clone())
            .fill(if added {
                k.c.layer_02
            } else {
                Color::TRANSPARENT
            })
            .on_press(move |s: &mut State| s.toggle_library_entry(&press_target, &press_title))
            .child(
                icon(if added { &CHECK } else { &PLUS_SMALL }, 16.0)
                    .color(if added {
                        k.c.text_accent
                    } else {
                        k.c.icon_muted
                    })
                    .group_color(k.c.text_accent),
            )
            .child(
                text(title)
                    .font(k.ty.text_small)
                    .color(if added {
                        k.c.text_strong
                    } else {
                        k.c.text_base
                    })
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            )
            .child(s.mod_mono(k, target).truncate().grow(1.0).min_w(0.0))
    }
}
