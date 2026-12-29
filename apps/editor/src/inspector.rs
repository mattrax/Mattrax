//! The inspector: the details of the focused setting, its definition and the section it belongs to.

use std::fmt::Display;

use mttx_definitions::{Availability, Setting};
use rune::{
    Anim, Color, Cursor, Curve, Drag, Easing, El, Phase, ScrollSpec, TextStyle, Tx, col, el, row,
    text,
};
use rune_kit::{Badge, Collapsible, ControlSize, CopyButton, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons::XMARK_SMALL;

use crate::edits::child;
use crate::form::{Section, label_of};
use crate::state::State;
use crate::ui;
use crate::view::Ctx;

pub const SECTION_KEY: &str = "inspector:section";

const GAP: f32 = 8.0;
const GRIP_W: f32 = 8.0;
const OPEN_FADE: Anim = Anim::new(Curve::tween(
    0.0325,
    Easing::Piecewise(&[
        [0.0, 0.0],
        [0.23, 0.074],
        [0.46, 0.267],
        [0.69, 0.545],
        [0.92, 0.875],
        [1.0, 1.0],
    ]),
));
const CLOSE_FADE: Anim = Anim::new(Curve::tween(
    0.4,
    Easing::Piecewise(&[
        [0.0, 0.0],
        [0.4035, 0.0],
        [0.45, 0.267],
        [0.5, 0.475],
        [0.55, 0.627],
        [0.6, 0.736],
        [0.65, 0.814],
        [0.7, 0.87],
        [0.75, 0.909],
        [0.8, 0.937],
        [0.9, 0.97],
        [1.0, 1.0],
    ]),
));

pub fn panel(s: &State, ctx: &mut Ctx, top: f32) -> El {
    let open = s.inspector.is_open();
    let width = s.inspector.width();
    let body = col()
        .key("inspector-body")
        .w(width)
        .h_full()
        .min_h(0.0)
        .pt(top)
        .pb(GAP)
        .opacity(if open { 1.0 } else { 0.0 })
        .opacity_motion(if open { OPEN_FADE } else { CLOSE_FADE })
        .child(card(s, ctx));
    let mut slot = col()
        .key("inspector-slot")
        .role("region")
        .label("Inspector")
        .w(if open { width + GAP } else { 0.0 })
        .h_full()
        .min_h(0.0)
        .motion(ui::SIDE_SPRING)
        .clip_soft(0.0)
        .child(body);
    if open {
        slot = slot.child(grip());
    } else {
        slot = slot.a11y_hidden();
    }
    slot
}

fn card(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let close = IconButton::new(&XMARK_SMALL)
        .variant(IconButtonVariant::GhostMuted)
        .help("Hide details")
        .on_press(|s: &mut State| s.inspector.toggle())
        .build(k);
    let header = ui::panel_header(
        k,
        "inspector-header",
        text("Details")
            .font(k.ty.text_small_medium)
            .color(k.c.text_muted),
        close,
    );
    col()
        .key("inspector-card")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(k.radius.lg)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_muted)
        .clip_rounded(k.radius.lg)
        .child(header)
        .child(content(s, ctx))
}

fn grip() -> El {
    el().key("inspector-grip")
        .absolute(0.0, 0.0)
        .w(GRIP_W)
        .h_full()
        .hit()
        .fill(Color::TRANSPARENT)
        .cursor(Cursor::ResizeColumn)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => d.data = s.inspector.width(),
            Phase::Move => {
                s.inspector.set_width(d.data - d.dx);
                tx.instant();
            }
            Phase::Up => {}
        })
        .on_double_press(|s: &mut State| s.inspector.reset_width())
}

fn details_key(focus: Option<&str>) -> String {
    focus.map_or_else(
        || "details-none".to_owned(),
        |pointer| format!("details:{pointer}"),
    )
}

fn content(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let mut panel = col()
        .key(details_key(s.focus.as_deref()))
        .w_full()
        .gap(16.0)
        .padding(16.0);
    match s.focus.as_deref() {
        None => {
            panel = panel.child(ui::empty(
                k,
                "Nothing selected",
                "Select a setting to see its details.",
            ));
        }
        Some(pointer) => match find(&s.form, pointer) {
            None => {
                panel = panel
                    .child(pointer_row(ctx, pointer))
                    .child(ui::muted(k, "This value has no definition."));
            }
            Some((section, setting)) => {
                panel = match setting {
                    Some(setting) => setting_docs(ctx, panel, pointer, setting),
                    None => panel.child(pointer_row(ctx, pointer)),
                };
                panel = section_docs(s, ctx, panel, section);
            }
        },
    }
    col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(panel)
}

fn find<'a>(sections: &'a [Section], pointer: &str) -> Option<(&'a Section, Option<&'a Setting>)> {
    for section in sections {
        for setting in &section.rows {
            if child(&section.base, &setting.key) == pointer {
                return Some((section, Some(setting)));
            }
        }
        if section
            .raw
            .iter()
            .any(|key| child(&section.base, key) == pointer)
        {
            return Some((section, None));
        }
    }
    None
}

fn pointer_row(ctx: &Ctx, pointer: &str) -> El {
    let k = ctx.k;
    row()
        .w_full()
        .gap(4.0)
        .center_y()
        .child(ui::mono(k, pointer).wrap_anywhere().grow(1.0).min_w(0.0))
        .child(
            CopyButton::new(pointer)
                .control_size(ControlSize::Small)
                .help("Copy pointer")
                .build(k),
        )
}

fn setting_docs(ctx: &Ctx, panel: El, pointer: &str, setting: &Setting) -> El {
    let k = ctx.k;
    let mut panel = panel
        .child(
            text(label_of(setting))
                .wrap()
                .font(TextStyle::new(15.0, 600.0).lh(20.0))
                .color(k.c.text_strong),
        )
        .child(pointer_row(ctx, pointer));
    if let Some(description) = &setting.description {
        panel = panel.child(
            text(description.clone())
                .wrap()
                .font(k.ty.text_small)
                .color(k.c.text_base),
        );
    }
    let mut facts = col().w_full().gap(8.0).child(fact(
        k,
        "Type",
        ui::label(k, format!("{:?}", setting.value_type).to_lowercase()),
    ));
    if let Some(default) = &setting.default {
        facts = facts.child(fact(k, "Default", mono_value(k, default.to_string())));
    }
    if let Some(range) = range(setting.min, setting.max) {
        facts = facts.child(fact(k, "Range", ui::label(k, range)));
    }
    if let Some(pattern) = &setting.pattern {
        facts = facts.child(fact(k, "Pattern", mono_value(k, pattern.clone())));
    }
    if setting.required {
        facts = facts.child(fact(k, "Required", Badge::new("Required").build(k)));
    }
    let choices = choices(setting);
    if !choices.is_empty() {
        let badges = choices.into_iter().fold(wrap(), |wrapped, (title, value)| {
            wrapped.child(Badge::new(title).build(k).help(value))
        });
        facts = facts.child(fact(k, "Values", badges));
    }
    panel = panel.child(facts);
    panel.child(availability(k, &setting.availability))
}

fn section_docs(s: &State, ctx: &Ctx, panel: El, section: &Section) -> El {
    let k = ctx.k;
    let Some(definition) = &section.definition else {
        return panel;
    };
    let mut body =
        col()
            .w_full()
            .gap(12.0)
            .child(fact(k, "Target", mono_value(k, definition.target.clone())));
    if let Some(description) = &definition.description {
        body = body.child(
            text(description.clone())
                .wrap()
                .font(k.ty.text_small)
                .color(k.c.text_base),
        );
    }
    if let Some(documentation) = &definition.documentation {
        let link = text("Open documentation")
            .font(k.ty.text_small)
            .color(k.c.text_accent)
            .href(documentation.clone())
            .help(documentation.clone());
        body = body.child(fact(k, "Documentation", link));
    }
    body = body.child(availability(k, &definition.availability));
    panel.child(
        Collapsible::new(
            format!("About {}", section.title),
            !s.collapsed.contains(SECTION_KEY),
        )
        .on_toggle(|s: &mut State| s.toggle_collapsed(SECTION_KEY))
        .child(body)
        .build(k),
    )
}

fn availability(k: &Kit, availability: &Availability) -> El {
    let mut block = col()
        .w_full()
        .gap(8.0)
        .child(ui::heading(k, "Availability"));
    for (platform, facts) in availability_rows(availability) {
        let badges = facts.into_iter().fold(wrap(), |wrapped, fact| {
            wrapped.child(Badge::new(fact).build(k))
        });
        block = block.child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .child(
                    text(platform)
                        .font(k.ty.text_small_medium)
                        .color(k.c.text_strong)
                        .w(84.0),
                )
                .child(badges.grow(1.0).min_w(0.0)),
        );
    }
    block
}

fn fact(k: &Kit, label: &str, value: El) -> El {
    row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            text(label.to_owned())
                .font(k.ty.text_xsmall)
                .color(k.c.text_faint)
                .w(84.0),
        )
        .child(value.grow(1.0).min_w(0.0))
}

fn mono_value(k: &Kit, value: String) -> El {
    text(value)
        .wrap_anywhere()
        .font(k.ty.mono)
        .color(k.c.text_base)
}

fn wrap() -> El {
    row().flex_wrap().gap(4.0)
}

fn range(min: Option<impl Display>, max: Option<impl Display>) -> Option<String> {
    match (min, max) {
        (Some(min), Some(max)) => Some(format!("{min}–{max}")),
        (Some(min), None) => Some(format!("≥ {min}")),
        (None, Some(max)) => Some(format!("≤ {max}")),
        (None, None) => None,
    }
}

fn choices(setting: &Setting) -> Vec<(String, String)> {
    setting
        .values
        .iter()
        .map(|choice| {
            let value = choice.value.to_string();
            (choice.title.clone().unwrap_or_else(|| value.clone()), value)
        })
        .collect()
}

pub fn availability_rows(availability: &Availability) -> Vec<(&'static str, Vec<String>)> {
    let apple = [
        ("iOS", availability.ios.as_ref()),
        ("iPadOS", availability.ipados.as_ref()),
        ("macOS", availability.macos.as_ref()),
        ("tvOS", availability.tvos.as_ref()),
        ("visionOS", availability.visionos.as_ref()),
        ("watchOS", availability.watchos.as_ref()),
    ];
    let mut rows = Vec::new();
    for (name, support) in apple {
        if let Some(support) = support {
            let mut facts = Vec::new();
            if !support.supported {
                facts.push("not supported".to_owned());
            }
            if let Some(version) = &support.introduced {
                facts.push(format!("since {version}"));
            }
            if let Some(version) = &support.deprecated {
                facts.push(format!("deprecated in {version}"));
            }
            if let Some(version) = &support.removed {
                facts.push(format!("removed in {version}"));
            }
            if support.supervised {
                facts.push("supervised".to_owned());
            }
            if support.automated_enrollment {
                facts.push("automated enrollment".to_owned());
            }
            if support.user_approved {
                facts.push("user approved".to_owned());
            }
            facts.extend(support.scopes.iter().map(|scope| format!("{scope:?}")));
            rows.push((name, facts));
        }
    }
    if let Some(windows) = &availability.windows {
        let mut facts = Vec::new();
        if let Some(version) = &windows.introduced {
            facts.push(format!("since {version}"));
        }
        if let Some(version) = &windows.removed {
            facts.push(format!("removed in {version}"));
        }
        facts.extend(
            windows
                .editions
                .iter()
                .map(|edition| format!("{edition:?}")),
        );
        facts.extend(windows.scopes.iter().map(|scope| format!("{scope:?}")));
        rows.push(("Windows", facts));
    }
    if let Some(android) = &availability.android {
        let mut facts = Vec::new();
        if let Some(api) = android.introduced {
            facts.push(format!("since API {api}"));
        }
        if let Some(api) = android.removed {
            facts.push(format!("removed in API {api}"));
        }
        facts.extend(android.modes.iter().map(|mode| format!("{mode:?}")));
        facts.extend(android.scopes.iter().map(|scope| format!("{scope:?}")));
        rows.push(("Android", facts));
    }
    rows
}
