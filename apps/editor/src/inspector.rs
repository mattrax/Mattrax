//! The inspector: the details of the focused setting, its definition and the section it belongs to.

use std::fmt::Display;

use mttx_definitions::{Availability, Setting};
use rune::{El, ScrollSpec, TextStyle, col, row, text};
use rune_kit::{Badge, Collapsible, ControlSize, CopyButton, Kit};

use crate::edits::child;
use crate::form::{Section, label_of};
use crate::state::State;
use crate::ui;
use crate::view::Ctx;

pub const SECTION_KEY: &str = "inspector:section";

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let k = ctx.k;
    let mut panel = col().w_full().gap(16.0).padding(16.0);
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
        .child(text(label_of(setting)).wrap().font(TextStyle::new(15.0, 600.0).lh(20.0)).color(k.c.text_strong))
        .child(pointer_row(ctx, pointer));
    if let Some(description) = &setting.description {
        panel = panel.child(text(description.clone()).wrap().font(k.ty.text_small).color(k.c.text_base));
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
    let mut body = col().w_full().gap(12.0).child(fact(
        k,
        "Target",
        mono_value(k, definition.target.clone()),
    ));
    if let Some(description) = &definition.description {
        body = body.child(text(description.clone()).wrap().font(k.ty.text_small).color(k.c.text_base));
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
        Collapsible::new(format!("About {}", section.title), !s.collapsed.contains(SECTION_KEY))
            .on_toggle(|s: &mut State| s.toggle_collapsed(SECTION_KEY))
            .child(body)
            .build(k),
    )
}

fn availability(k: &Kit, availability: &Availability) -> El {
    let mut block = col().w_full().gap(8.0).child(ui::heading(k, "Availability"));
    for (platform, facts) in availability_rows(availability) {
        let badges = facts
            .into_iter()
            .fold(wrap(), |wrapped, fact| wrapped.child(Badge::new(fact).build(k)));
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
    text(value).wrap_anywhere().font(k.ty.mono).color(k.c.text_base)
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
        facts.extend(windows.editions.iter().map(|edition| format!("{edition:?}")));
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