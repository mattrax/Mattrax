//! The inspector: the documentation of the focused setting and its definition.

use mttx_definitions::{Availability, Setting};
use rune::tok::type_;
use rune::{El, ScrollSpec, col, row, text};

use crate::edits::child;
use crate::form::{Section, label_of};
use crate::state::State;
use crate::view::{Ctx, muted};

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let t = ctx.t;
    let mut panel = col().w_full().gap(10.0).padding(12.0);
    match s.focus.as_deref() {
        None => panel = panel.child(muted(ctx, "Select a setting to see its documentation.")),
        Some(pointer) => match find(&s.form, pointer) {
            None => {
                panel = panel
                    .child(
                        text(pointer.to_owned())
                            .font(type_::MONO_CAPTION)
                            .color(t.text_secondary),
                    )
                    .child(muted(ctx, "This value has no definition."));
            }
            Some((section, setting)) => {
                panel = panel.child(
                    text(pointer.to_owned())
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                );
                if let Some(setting) = setting {
                    panel = setting_docs(ctx, panel, setting);
                }
                panel = section_docs(ctx, panel, section);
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

fn setting_docs(ctx: &mut Ctx, panel: El, setting: &Setting) -> El {
    let mut lines = vec![
        ("Key", setting.key.clone()),
        ("Type", format!("{:?}", setting.value_type).to_lowercase()),
    ];
    if setting.required {
        lines.push(("Required", "yes".to_owned()));
    }
    if let Some(default) = &setting.default {
        lines.push(("Default", default.to_string()));
    }
    if let Some(min) = setting.min {
        lines.push(("Minimum", min.to_string()));
    }
    if let Some(max) = setting.max {
        lines.push(("Maximum", max.to_string()));
    }
    if let Some(pattern) = &setting.pattern {
        lines.push(("Pattern", pattern.clone()));
    }
    if !setting.values.is_empty() {
        let values: Vec<String> = setting
            .values
            .iter()
            .map(|choice| {
                choice
                    .title
                    .clone()
                    .unwrap_or_else(|| choice.value.to_string())
            })
            .collect();
        lines.push(("Values", values.join(", ")));
    }
    let mut panel = panel.child(
        text(label_of(setting))
            .font(type_::SECTION)
            .color(ctx.t.text),
    );
    for (label, value) in lines {
        panel = panel.child(pair(ctx, label, value));
    }
    if let Some(description) = &setting.description {
        panel = panel.child(
            text(description.clone())
                .font(type_::BODY)
                .color(ctx.t.text),
        );
    }
    for line in availability_lines(&setting.availability) {
        panel = panel.child(muted(ctx, line));
    }
    panel
}

fn section_docs(ctx: &mut Ctx, panel: El, section: &Section) -> El {
    let mut panel = panel.child(
        text(section.title.clone())
            .font(type_::SECTION)
            .color(ctx.t.text),
    );
    let Some(definition) = &section.definition else {
        return panel;
    };
    panel = panel.child(pair(ctx, "Target", definition.target.clone()));
    if let Some(description) = &definition.description {
        panel = panel.child(
            text(description.clone())
                .font(type_::BODY)
                .color(ctx.t.text),
        );
    }
    if let Some(documentation) = &definition.documentation {
        panel = panel.child(pair(ctx, "Documentation", documentation.clone()));
    }
    for line in availability_lines(&definition.availability) {
        panel = panel.child(muted(ctx, line));
    }
    panel
}

fn pair(ctx: &Ctx, label: &str, value: String) -> El {
    row()
        .w_full()
        .gap(8.0)
        .child(
            text(format!("{label}:"))
                .font(type_::MONO_CAPTION)
                .color(ctx.t.text_secondary),
        )
        .child(text(value).font(type_::BODY).color(ctx.t.text).grow(1.0))
}

pub fn availability_lines(availability: &Availability) -> Vec<String> {
    let mut lines = Vec::new();
    let apple = [
        ("iOS", availability.ios.as_ref()),
        ("iPadOS", availability.ipados.as_ref()),
        ("macOS", availability.macos.as_ref()),
        ("tvOS", availability.tvos.as_ref()),
        ("visionOS", availability.visionos.as_ref()),
        ("watchOS", availability.watchos.as_ref()),
    ];
    for (name, support) in apple {
        if let Some(support) = support {
            let mut parts = Vec::new();
            if !support.supported {
                parts.push("not supported".to_owned());
            }
            if let Some(version) = &support.introduced {
                parts.push(format!("since {version}"));
            }
            if let Some(version) = &support.deprecated {
                parts.push(format!("deprecated in {version}"));
            }
            if let Some(version) = &support.removed {
                parts.push(format!("removed in {version}"));
            }
            if support.supervised {
                parts.push("supervised only".to_owned());
            }
            if support.automated_enrollment {
                parts.push("automated enrollment only".to_owned());
            }
            if support.user_approved {
                parts.push("user approved".to_owned());
            }
            if !support.scopes.is_empty() {
                parts.push(format!("scopes: {:?}", support.scopes));
            }
            lines.push(format!("{name}: {}", parts.join(", ")));
        }
    }
    if let Some(windows) = &availability.windows {
        let mut parts = Vec::new();
        if let Some(version) = &windows.introduced {
            parts.push(format!("since {version}"));
        }
        if let Some(version) = &windows.removed {
            parts.push(format!("removed in {version}"));
        }
        if !windows.editions.is_empty() {
            parts.push(format!("editions: {:?}", windows.editions));
        }
        if !windows.scopes.is_empty() {
            parts.push(format!("scopes: {:?}", windows.scopes));
        }
        lines.push(format!("Windows: {}", parts.join(", ")));
    }
    if let Some(android) = &availability.android {
        let mut parts = Vec::new();
        if let Some(api) = android.introduced {
            parts.push(format!("since API {api}"));
        }
        if let Some(api) = android.removed {
            parts.push(format!("removed in API {api}"));
        }
        if !android.modes.is_empty() {
            parts.push(format!("modes: {:?}", android.modes));
        }
        if !android.scopes.is_empty() {
            parts.push(format!("scopes: {:?}", android.scopes));
        }
        lines.push(format!("Android: {}", parts.join(", ")));
    }
    lines
}
