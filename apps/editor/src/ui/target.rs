//! The target picker: the devices a policy is linted for.

use mttx_policy::DocumentKind;
use rune::{El, Tx, col, icon, row};
use rune_kit::{Button, ButtonVariant, Popover, Select, TextInput};
use rune_theme_opencode::icons;

use crate::state::{Popup, State};
use crate::target::{fields_for, label, option_label, options};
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
            .min_width(346.0)
            .child(body)
            .build(k, &mut *ctx.layer)
    }
    fn target_popover_body(&self, ctx: &mut Ctx, fields: &[&str]) -> El {
        let s = self;
        let k = ctx.k;
        let mut body = col().w_full().gap(8.0);
        for field in fields {
            let control = if *field == "os_version" {
                s.target_os_version_control(ctx)
            } else {
                s.target_select(ctx, field)
            };
            body = body.child(
                row()
                    .w_full()
                    .gap(12.0)
                    .items_center()
                    .child(s.mod_label(k, label(field)).w(140.0))
                    .child(control.w(170.0)),
            );
        }
        body
    }
    fn target_os_version_control(&self, ctx: &mut Ctx) -> El {
        let s = self;
        TextInput::new(&s.target.os_version)
            .placeholder("15.0 or >=14")
            .on_edit(|s: &mut State| s.target_os_version())
            .on_change(|s: &mut State, _tx: &mut Tx| s.recheck())
            .build(ctx.k)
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
