use rune::{Color, El, Icon, Spring, TextStyle, col, el, icon, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, Markdown, MarkdownStyle};
use rune_theme_opencode::icons;

use crate::commands;
use crate::document::Kind;
use crate::state::State;
use mttx_policy::DocumentKind;

pub mod chrome;
pub mod ctx {
    use rune::El;
    use rune_kit::Kit;

    pub struct Ctx<'a> {
        pub k: &'a Kit,
        pub layer: &'a mut Vec<El>,
    }
}
pub mod form;
pub mod glyphs;
pub mod home;
pub mod inspector;
pub mod library;
pub mod logos;
pub mod menus;
pub mod problems;
pub mod sidebar;
pub mod signature;
pub mod source;
pub mod target;
pub mod toolbar;
pub mod view;

pub const BAR_H: f32 = 48.0;
pub const ROW_H: f32 = 28.0;
pub const SIDE_SPRING: Spring = Spring::new(0.3, 0.0);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Danger,
    Warning,
}

impl Tone {
    pub fn colors(self, k: &Kit) -> (Color, Color) {
        match self {
            Tone::Neutral => (k.c.layer_02, k.c.text_muted),
            Tone::Danger => (k.c.danger.bg, k.c.danger.fg),
            Tone::Warning => (k.c.warning.bg, k.c.warning.fg),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Mark {
    Logo(&'static Icon),
    Tile(&'static str),
}

pub struct Platform {
    pub mark: Mark,
    pub name: &'static str,
}

impl State {
    pub fn mod_label(&self, k: &Kit, value: impl Into<String>) -> El {
        text(value.into()).font(k.ty.ui).color(k.c.text_base)
    }
    pub fn mod_strong(&self, k: &Kit, value: impl Into<String>) -> El {
        text(value.into())
            .font(k.ty.ui_medium)
            .color(k.c.text_strong)
    }
    pub fn mod_muted(&self, k: &Kit, value: impl Into<String>) -> El {
        text(value.into()).font(k.ty.ui).color(k.c.text_muted)
    }
    pub fn mod_faint(&self, k: &Kit, value: impl Into<String>) -> El {
        text(value.into())
            .font(k.ty.text_xsmall)
            .color(k.c.text_faint)
    }
    pub fn mod_mono(&self, k: &Kit, value: impl Into<String>) -> El {
        text(value.into()).font(k.ty.mono).color(k.c.text_faint)
    }
    pub fn mod_heading(&self, k: &Kit, value: impl Into<String>) -> El {
        text(value.into())
            .font(TextStyle::new(11.0, 530.0).lh(16.0).tracking(0.05))
            .color(k.c.text_faint)
    }
    pub fn mod_dot(&self, color: Color, size: f32) -> El {
        el().size(size, size).radius(size / 2.0).fill(color)
    }
    pub fn mod_spacer(&self) -> El {
        el().grow(1.0)
    }
    pub fn mod_hairline(&self, k: &Kit) -> El {
        el().w_full().h(1.0).fill(k.c.border_weak)
    }
    pub fn mod_count(&self, k: &Kit, n: usize, tone: Tone) -> El {
        let (fill, fg) = tone.colors(k);
        row()
            .h(18.0)
            .min_w(18.0)
            .px(5.0)
            .radius(9.0)
            .center()
            .fill(fill)
            .child(text(n.to_string()).font(k.ty.small_medium).color(fg))
    }
    pub fn mod_platform(&self, kind: Kind) -> Platform {
        let (mark, name) = match kind {
            Kind::Config => (Mark::Tile("M"), "Mattrax configuration"),
            Kind::Policy(DocumentKind::AppleYaml) => (Mark::Logo(&logos::APPLE), "Apple profile"),
            Kind::Policy(DocumentKind::AppleProfile) => {
                (Mark::Logo(&logos::APPLE), "Apple configuration profile")
            }
            Kind::Policy(DocumentKind::AppleDeclaration) => {
                (Mark::Logo(&logos::APPLE), "Apple declaration")
            }
            Kind::Policy(DocumentKind::WindowsPolicy) => {
                (Mark::Logo(&logos::WINDOWS), "Windows policy")
            }
            Kind::Policy(DocumentKind::AndroidPolicy) => {
                (Mark::Logo(&logos::ANDROID), "Android policy")
            }
        };
        Platform { mark, name }
    }
    pub fn mod_mark(&self, k: &Kit, mark: Mark, selected: bool) -> El {
        let s = self;
        match mark {
            Mark::Logo(glyph) => icon(glyph, 16.0).color(if selected {
                k.c.icon_base
            } else {
                k.c.icon_muted
            }),
            Mark::Tile(letter) => s.mod_badge(k, letter, selected),
        }
    }
    pub fn mod_badge(&self, k: &Kit, letter: &str, selected: bool) -> El {
        el().size(16.0, 16.0)
            .radius(4.0)
            .center()
            .fill(if selected {
                k.c.icon_base
            } else {
                k.c.icon_muted
            })
            .child(
                text(letter.to_owned())
                    .font(TextStyle::new(10.0, 650.0).lh(12.0))
                    .color(k.c.bg_base),
            )
    }
    pub fn mod_close_button(&self, k: &Kit, label: &'static str, key: &'static str) -> El {
        IconButton::new(&icons::CLOSE)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .label(label)
            .help(label)
            .shortcut(commands::shortcut_label(
                commands::key_of(commands::Cmd::Close),
                commands::MAC,
            ))
            .on_press(|s: &mut State| s.close_document())
            .build(k)
            .key(key)
    }
    pub fn mod_panel_header(&self, k: &Kit, key: &str, leading: El, trailing: El) -> El {
        let s = self;
        row()
            .key(key.to_owned())
            .w_full()
            .h(BAR_H)
            .px(12.0)
            .gap(8.0)
            .center_y()
            .child(leading.shrink().min_w(0.0))
            .child(s.mod_spacer())
            .child(trailing)
            .child(
                el().absolute(0.0, BAR_H - 1.0)
                    .w_full()
                    .h(1.0)
                    .fill(k.c.border_weak),
            )
    }
    pub fn mod_empty(&self, k: &Kit, title: &str, detail: &str) -> El {
        col()
            .w_full()
            .py(24.0)
            .gap(4.0)
            .center()
            .child(
                text(title.to_owned())
                    .font(k.ty.ui_medium)
                    .color(k.c.text_muted),
            )
            .child(
                text(detail.to_owned())
                    .font(k.ty.text_xsmall)
                    .color(k.c.text_faint),
            )
    }
}

/// Renders definition documentation as Markdown with the kit's code highlighting.
pub fn docs_markdown(k: &Kit, source: &str, compact: bool, key: &str) -> El {
    let style = if compact {
        MarkdownStyle::from_kit(k)
            .text(k.c.text_weak)
            .muted(k.c.text_faint)
            .body_font(k.ty.text_xsmall)
            .paragraph_margin(0.0, 0.0)
            .code_block_font(k.ty.mono)
            .inline_code_font(1.0, 450.0)
            .list(16.0, 2.0)
            .shortcut_keycaps(false)
    } else {
        MarkdownStyle::from_kit(k)
            .body_font(k.ty.text_small)
            .paragraph_margin(0.0, 8.0)
            .list(22.0, 2.0)
            .code_block_font(k.ty.mono)
            .heading_font(1, k.ty.ui_medium)
            .heading_font(2, k.ty.ui_medium)
            .heading_font(3, k.ty.ui_medium)
            .heading_font(4, k.ty.ui_medium)
    };
    Markdown::new(source.to_owned())
        .key(key.to_owned())
        .style(style)
        .wrap_anywhere(true)
        .build(k)
}
