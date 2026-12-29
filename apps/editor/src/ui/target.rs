//! The target picker: the devices a policy is linted for.

use mttx_policy::DocumentKind;
use rune::{El, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, Popover, Select, TextInput};
use rune_theme_opencode::icons;

use crate::state::{Popup, State};
use crate::target::{VersionMode, fields_for, label, option_label, options};
use crate::ui::ctx::Ctx;

impl State {
    pub fn target_control(&self, ctx: &mut Ctx, kind: DocumentKind) -> El {
        let s = self;
        let k = ctx.k;
        let chip = Button::new(s.target.summary(kind))
            .variant(ButtonVariant::Ghost)
            .leading(icon(&icons::MONITOR, 16.0).color(k.c.icon_muted))
            .trailing(icon(&icons::OUTLINE_CHEVRON_DOWN, 16.0).color(k.c.icon_muted))
            .on_press(|s: &mut State| s.toggle_popup(Popup::Target))
            .build(k);
        let body = s.target_popover_body(ctx, fields_for(kind));
        Popover::new("target")
            .trigger(chip)
            .title("Target")
            .open(s.open_popup == Some(Popup::Target))
            .on_close(|s: &mut State| s.close_popup())
            .min_width(380.0)
            .child(body)
            .build(k, &mut *ctx.layer)
    }
    fn target_popover_body(&self, ctx: &mut Ctx, fields: &[&str]) -> El {
        let s = self;
        let k = ctx.k;
        let mut body = col().w_full().gap(8.0);
        for field in fields {
            if *field == "os_version" {
                body = body.child(s.target_version_editor(ctx));
                continue;
            }
            body = body.child(
                row()
                    .w_full()
                    .gap(12.0)
                    .items_center()
                    .child(s.mod_label(k, label(field)).w(140.0))
                    .child(s.target_select(ctx, field).w(190.0)),
            );
        }
        body
    }
    fn target_version_editor(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let mode = s.target.version_mode();
        let mode_key = "target:version-mode".to_owned();
        let labels: Vec<String> = VersionMode::ALL
            .iter()
            .map(|mode| mode.label().to_owned())
            .collect();
        let toggle = mode_key.clone();
        let select = Select::new(mode_key.clone(), labels.as_slice())
            .label("OS version rule")
            .current(Some(mode.label()))
            .open(s.open_select.as_deref() == Some(mode_key.as_str()))
            .on_toggle(move |s: &mut State| s.toggle_select(&toggle))
            .on_close(|s: &mut State| s.close_select())
            .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| {
                if let Some(mode) = VersionMode::from_label(picked) {
                    s.set_target_version_mode(mode);
                }
            })
            .build(k, &mut *ctx.layer);
        let mut editor = col()
            .key("target:os-version")
            .w_full()
            .gap(6.0)
            .child(s.mod_label(k, "OS version"))
            .child(select);
        match mode {
            VersionMode::Any => {}
            VersionMode::Custom => {
                editor = editor.child(
                    TextInput::new(&s.target.version.raw)
                        .label("Version rule")
                        .placeholder(">= 14, < 18")
                        .width(None)
                        .on_edit(|s: &mut State| s.target.version_raw_mut())
                        .on_change(|s: &mut State, _tx: &mut Tx| s.recheck())
                        .build(k),
                );
            }
            VersionMode::Between => {
                editor = editor.child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .child(
                            TextInput::new(&s.target.version.min)
                                .label("Lowest version")
                                .placeholder("14.0")
                                .width(None)
                                .on_edit(|s: &mut State| s.target.version_min_mut())
                                .on_change(|s: &mut State, _tx: &mut Tx| s.recheck())
                                .build(k)
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(
                            TextInput::new(&s.target.version.max)
                                .label("Highest version")
                                .placeholder("18.0")
                                .width(None)
                                .on_edit(|s: &mut State| s.target.version_max_mut())
                                .on_change(|s: &mut State, _tx: &mut Tx| s.recheck())
                                .build(k)
                                .grow(1.0)
                                .min_w(0.0),
                        ),
                );
            }
            _ => {
                editor = editor.child(
                    TextInput::new(&s.target.version.min)
                        .label("Version")
                        .placeholder("14.0")
                        .width(None)
                        .on_edit(|s: &mut State| s.target.version_min_mut())
                        .on_change(|s: &mut State, _tx: &mut Tx| s.recheck())
                        .build(k),
                );
            }
        }
        if let Some(error) = s.target.version.error() {
            editor = editor.child(text(error).font(k.ty.text_xsmall).color(k.c.danger.fg));
        } else if let Ok(Some(constraint)) = s.target.version.constraint() {
            editor = editor.child(s.mod_faint(k, format!("Matches {constraint}")));
        }
        editor
    }
    fn target_select(&self, ctx: &mut Ctx, field: &str) -> El {
        let s = self;
        let field = field.to_owned();
        let open = s.open_select.as_deref() == Some(field.as_str());
        let toggle = field.clone();
        let choose = field.clone();
        let values = options(&field);
        let labels: Vec<String> = values.iter().map(|value| option_label(value)).collect();
        let current = option_label(s.target.value(&field));
        Select::new(field.clone(), labels.as_slice())
            .label(label(&field))
            .current(Some(current.as_str()))
            .open(open)
            .on_toggle(move |s: &mut State| s.toggle_select(&toggle))
            .on_close(|s: &mut State| s.close_select())
            .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| {
                if let Some(value) = options(&choose)
                    .iter()
                    .find(|value| option_label(value) == picked)
                {
                    s.set_target(&choose, value);
                }
            })
            .build(ctx.k, &mut *ctx.layer)
    }
}
