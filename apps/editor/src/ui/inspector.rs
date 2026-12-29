//! The inspector: the details of the focused setting, its definition and the section it belongs to.

use std::fmt::Display;

use mttx_definitions::{Availability, Setting, ValueType};
use rune::{El, ScrollSpec, TextStyle, Transition, col, row, text};
use rune_kit::{Badge, ControlSize, CopyButton, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons::XMARK_SMALL;

use crate::edits::child;
use crate::forms::{Section, is_asset_setting, label_of};
use crate::state::State;
use crate::ui;
use crate::ui::ctx::Ctx;

impl State {
    pub fn inspector_panel(&self, ctx: &mut Ctx, inset: f32) -> El {
        let s = self;
        col()
            .key("inspector-body")
            .w_full()
            .h_full()
            .min_h(0.0)
            .pl(inset)
            .pr(inset)
            .pb(inset)
            .child(s.inspector_card(ctx))
    }

    fn inspector_card(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let close = IconButton::new(&XMARK_SMALL)
            .variant(IconButtonVariant::GhostMuted)
            .help("Hide details")
            .on_press(|s: &mut State| s.toggle_inspector())
            .build(k);
        let header = s.mod_panel_header(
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
            .child(s.inspector_content(ctx))
    }

    fn inspector_content(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let mut panel = col()
            .key(s.inspector_details_key(s.focus.as_deref()))
            .w_full()
            .gap(16.0)
            .padding(16.0)
            .transition(Transition::opacity());
        match s.focus.as_deref() {
            None => {
                panel = panel.child(s.mod_empty(
                    k,
                    "Nothing selected",
                    "Select a setting to see its details.",
                ));
            }
            Some(pointer) => match s.inspector_find(&s.form, pointer) {
                None => {
                    panel = panel
                        .child(s.inspector_pointer_row(ctx, pointer))
                        .child(s.mod_muted(k, "This value has no definition."));
                }
                Some((section, setting)) => {
                    panel = match setting {
                        Some(setting) => s.inspector_setting_docs(ctx, panel, pointer, setting),
                        None => panel.child(s.inspector_pointer_row(ctx, pointer)),
                    };
                    panel = s.inspector_section_docs(ctx, panel, section);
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

    fn inspector_section_docs(&self, ctx: &Ctx, panel: El, section: &Section) -> El {
        let s = self;
        let k = ctx.k;
        let Some(definition) = &section.definition else {
            return panel;
        };
        let mut body = col()
            .w_full()
            .gap(12.0)
            .child(s.mod_heading(k, format!("About {}", section.title)))
            .child(s.inspector_fact(
                k,
                "Target",
                s.inspector_mono_value(k, definition.target.clone()),
            ));
        if let Some(description) = &definition.description {
            body = body.child(ui::docs_markdown(
                k,
                description,
                false,
                &format!("section-docs:{}", section.base),
            ));
        }
        if let Some(documentation) = &definition.documentation {
            let link = text("Open documentation")
                .font(k.ty.text_small)
                .color(k.c.text_accent)
                .href(documentation.clone())
                .help(documentation.clone());
            body = body.child(s.inspector_fact(k, "Documentation", link));
        }
        if let Some(availability) = s.inspector_availability(k, &definition.availability) {
            body = body.child(availability);
        }
        panel.child(body)
    }
}

impl State {
    fn inspector_details_key(&self, focus: Option<&str>) -> String {
        focus.map_or_else(
            || "details-none".to_owned(),
            |pointer| format!("details:{pointer}"),
        )
    }
    fn inspector_find<'a>(
        &self,
        sections: &'a [Section],
        pointer: &str,
    ) -> Option<(&'a Section, Option<&'a Setting>)> {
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
    fn inspector_pointer_row(&self, ctx: &Ctx, pointer: &str) -> El {
        let s = self;
        let k = ctx.k;
        row()
            .w_full()
            .gap(4.0)
            .center_y()
            .child(s.mod_mono(k, pointer).wrap_anywhere().grow(1.0).min_w(0.0))
            .child(
                CopyButton::new(pointer)
                    .control_size(ControlSize::Small)
                    .help("Copy pointer")
                    .build(k),
            )
    }
    fn inspector_setting_docs(&self, ctx: &Ctx, panel: El, pointer: &str, setting: &Setting) -> El {
        let s = self;
        let k = ctx.k;
        let mut panel = panel
            .child(
                text(label_of(setting))
                    .wrap()
                    .font(TextStyle::new(15.0, 600.0).lh(20.0))
                    .color(k.c.text_strong),
            )
            .child(s.inspector_pointer_row(ctx, pointer));
        if let Some(description) = &setting.description {
            panel = panel.child(ui::docs_markdown(
                k,
                description,
                false,
                &format!("setting-docs:{pointer}"),
            ));
        }
        let mut facts = col().w_full().gap(8.0).child(s.inspector_fact(
            k,
            "Type",
            Badge::new(s.inspector_type(setting)).build(k),
        ));
        if let Some(default) = &setting.default {
            facts = facts.child(s.inspector_fact(
                k,
                "Default",
                s.inspector_mono_value(k, default.to_string()),
            ));
        }
        if let Some(range) = s.inspector_range(setting.min, setting.max) {
            facts = facts.child(s.inspector_fact(k, "Range", s.mod_label(k, range)));
        }
        if let Some(pattern) = &setting.pattern {
            facts = facts.child(s.inspector_fact(
                k,
                "Pattern",
                s.inspector_mono_value(k, pattern.clone()),
            ));
        }
        if setting.required {
            facts = facts.child(s.inspector_fact(k, "Required", Badge::new("Required").build(k)));
        }
        let choices = s.inspector_choices(setting);
        if !choices.is_empty() {
            let badges = choices
                .into_iter()
                .fold(s.inspector_wrap(), |wrapped, (title, value)| {
                    wrapped.child(Badge::new(title).build(k).help(value))
                });
            facts = facts.child(s.inspector_fact(k, "Values", badges));
        }
        panel = panel.child(facts);
        if let Some(availability) = s.inspector_availability(k, &setting.availability) {
            panel = panel.child(availability);
        }
        panel
    }
    fn inspector_type(&self, setting: &Setting) -> String {
        if is_asset_setting(setting) {
            return "file".to_owned();
        }
        if !setting.values.is_empty() {
            return "choice".to_owned();
        }
        match setting.value_type {
            ValueType::String => "text".to_owned(),
            ValueType::Int => "whole number".to_owned(),
            ValueType::Real => "number".to_owned(),
            ValueType::Bool => "boolean".to_owned(),
            ValueType::Array => match setting.items.as_deref() {
                Some(item) => format!("list of {}", self.inspector_type_name(item)),
                None => "list".to_owned(),
            },
            ValueType::Dict if setting.settings.is_empty() => "key-value map".to_owned(),
            ValueType::Dict => "object".to_owned(),
            ValueType::Data => "data".to_owned(),
            ValueType::Date => "date".to_owned(),
            ValueType::Any => "any value".to_owned(),
        }
    }
    fn inspector_type_name(&self, setting: &Setting) -> String {
        if is_asset_setting(setting) {
            return "file".to_owned();
        }
        match setting.value_type {
            ValueType::String => "text".to_owned(),
            ValueType::Int => "whole number".to_owned(),
            ValueType::Real => "number".to_owned(),
            ValueType::Bool => "boolean".to_owned(),
            ValueType::Array => "list".to_owned(),
            ValueType::Dict if setting.settings.is_empty() => "key-value map".to_owned(),
            ValueType::Dict => "object".to_owned(),
            ValueType::Data => "data".to_owned(),
            ValueType::Date => "date".to_owned(),
            ValueType::Any => "value".to_owned(),
        }
    }
    fn inspector_availability(&self, k: &Kit, availability: &Availability) -> Option<El> {
        let s = self;
        let rows = s.inspector_availability_rows(availability);
        if rows.is_empty() {
            return None;
        }
        let mut block = col()
            .w_full()
            .gap(8.0)
            .child(s.mod_heading(k, "Availability"));
        for (platform, facts) in rows {
            let badges = facts.into_iter().fold(s.inspector_wrap(), |wrapped, fact| {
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
        Some(block)
    }
    fn inspector_fact(&self, k: &Kit, label: &str, value: El) -> El {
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
    fn inspector_mono_value(&self, k: &Kit, value: String) -> El {
        text(value)
            .wrap_anywhere()
            .font(k.ty.mono)
            .color(k.c.text_base)
    }
    fn inspector_wrap(&self) -> El {
        row().flex_wrap().gap(4.0)
    }
    fn inspector_range(
        &self,
        min: Option<impl Display>,
        max: Option<impl Display>,
    ) -> Option<String> {
        match (min, max) {
            (Some(min), Some(max)) => Some(format!("{min}–{max}")),
            (Some(min), None) => Some(format!("≥ {min}")),
            (None, Some(max)) => Some(format!("≤ {max}")),
            (None, None) => None,
        }
    }
    fn inspector_choices(&self, setting: &Setting) -> Vec<(String, String)> {
        setting
            .values
            .iter()
            .map(|choice| {
                let value = choice.value.to_string();
                (choice.title.clone().unwrap_or_else(|| value.clone()), value)
            })
            .collect()
    }
    pub fn inspector_availability_rows(
        &self,
        availability: &Availability,
    ) -> Vec<(&'static str, Vec<String>)> {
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
}
