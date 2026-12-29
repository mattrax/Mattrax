use rune::{Color, El, Icon, Spring, TextStyle, col, el, icon, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;

use crate::document::Kind;
use crate::logos;
use crate::state::State;
use mttx_policy::DocumentKind;

pub const BAR_H: f32 = 48.0;
pub const ROW_H: f32 = 28.0;
pub const SIDE_SPRING: Spring = Spring::new(0.3, 0.0);

pub fn label(k: &Kit, value: impl Into<String>) -> El {
    text(value.into()).font(k.ty.ui).color(k.c.text_base)
}

pub fn strong(k: &Kit, value: impl Into<String>) -> El {
    text(value.into())
        .font(k.ty.ui_medium)
        .color(k.c.text_strong)
}

pub fn muted(k: &Kit, value: impl Into<String>) -> El {
    text(value.into()).font(k.ty.ui).color(k.c.text_muted)
}

pub fn faint(k: &Kit, value: impl Into<String>) -> El {
    text(value.into())
        .font(k.ty.text_xsmall)
        .color(k.c.text_faint)
}

pub fn mono(k: &Kit, value: impl Into<String>) -> El {
    text(value.into()).font(k.ty.mono).color(k.c.text_faint)
}

pub fn heading(k: &Kit, value: impl Into<String>) -> El {
    text(value.into())
        .font(TextStyle::new(11.0, 530.0).lh(16.0).tracking(0.05))
        .color(k.c.text_faint)
}

pub fn dot(color: Color, size: f32) -> El {
    el().size(size, size).radius(size / 2.0).fill(color)
}

pub fn spacer() -> El {
    el().grow(1.0)
}

pub fn hairline(k: &Kit) -> El {
    el().w_full().h(1.0).fill(k.c.border_weak)
}

pub fn count(k: &Kit, n: usize, tone: Tone) -> El {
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

pub fn platform(kind: Kind) -> Platform {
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

pub fn mark(k: &Kit, mark: Mark, selected: bool) -> El {
    match mark {
        Mark::Logo(glyph) => icon(glyph, 16.0).color(if selected {
            k.c.icon_base
        } else {
            k.c.icon_muted
        }),
        Mark::Tile(letter) => badge(k, letter, selected),
    }
}

pub fn badge(k: &Kit, letter: &str, selected: bool) -> El {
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

pub fn close_button(k: &Kit, label: &'static str, key: &'static str) -> El {
    IconButton::new(&icons::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label(label)
        .help(label)
        .shortcut(crate::menus::shortcut_label(
            crate::menus::key_of(crate::menus::Cmd::Close),
            crate::menus::MAC,
        ))
        .on_press(|s: &mut State| s.close_document())
        .build(k)
        .key(key)
}

pub fn panel_header(k: &Kit, key: &str, leading: El, trailing: El) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .h(BAR_H)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .child(leading.shrink().min_w(0.0))
        .child(spacer())
        .child(trailing)
        .child(
            el().absolute(0.0, BAR_H - 1.0)
                .w_full()
                .h(1.0)
                .fill(k.c.border_weak),
        )
}

pub fn empty(k: &Kit, title: &str, detail: &str) -> El {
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
