//! The form: one section per payload or definition a document uses, with a
//! control for each setting, and the rows for keys no definition describes.

use std::f32::consts::FRAC_PI_2;

use mttx_definitions::{Setting, ValueType};
use rune::{Curve, Easing, El, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Select, Switch,
    TextInput,
};
use rune_theme_opencode::icons;
use serde_json::Value;

use crate::edits::child;
use crate::forms::{
    Section, default_value, display_value, file_ref_path, is_asset_setting, item_label, items,
    label_of, parse_text, placeholder, raw_setting,
};
use crate::state::{State, Template};
use crate::ui;
use crate::ui::ctx::Ctx;

impl State {
    pub fn form_view(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let mut body = col()
            .w_full()
            .max_w(760.0)
            .self_center()
            .px(20.0)
            .py(24.0)
            .gap(16.0);
        if s.form.is_empty() {
            body = body.child(s.mod_empty(
                k,
                "No settings yet",
                "Add a payload from the library, or switch to Source.",
            ));
        }
        let none = Value::Null;
        let json = s.doc.as_ref().map_or(&none, |doc| &doc.json);
        for section in &s.form {
            body = body.child(s.form_section_view(ctx, json, section));
        }
        col()
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body)
    }

    fn form_section_view(&self, ctx: &mut Ctx, json: &Value, section: &Section) -> El {
        let s = self;
        let k = ctx.k;
        let key = s.form_section_key(section);
        let collapsed = s.collapsed.contains(&key);
        let show_all = s.show_all.contains(&key);
        let (shown, unset) = s.form_visible(section, json, show_all);
        let mut card = col()
            .key(key.clone())
            .w_full()
            .radius(10.0)
            .clip_rounded(10.0)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_weak)
            .child(s.form_section_header(
                k,
                section,
                &key,
                s.form_configured_count(section, json),
                collapsed,
            ));
        if !collapsed {
            let empty = shown.is_empty() && section.raw.is_empty();
            let mut body = col().key(format!("body:{key}")).w_full();
            for setting in shown {
                let pointer = child(&section.base, &setting.key);
                body = body.child(s.mod_hairline(k)).child(s.form_field(
                    ctx,
                    &pointer,
                    &label_of(setting),
                    setting,
                ));
            }
            for raw_key in &section.raw {
                let pointer = child(&section.base, raw_key);
                body = body.child(s.mod_hairline(k)).child(s.form_field(
                    ctx,
                    &pointer,
                    raw_key,
                    &raw_setting(raw_key),
                ));
            }
            if let Some(label) = s.form_footer_label(unset, show_all) {
                body = body
                    .child(s.mod_hairline(k))
                    .child(s.form_footer_row(k, &key, &label, show_all, empty));
            }
            card = card.child(body);
        }
        card
    }

    pub fn form_field(&self, ctx: &mut Ctx, pointer: &str, label: &str, setting: &Setting) -> El {
        let s = self;
        let value = s.doc.as_ref().and_then(|doc| doc.json.pointer(pointer));
        if value.and_then(file_ref_path).is_some()
            || (s.document_kind() == Some(crate::document::Kind::Config)
                && is_asset_setting(setting))
        {
            return s.form_file_reference(ctx, pointer, label, setting, value);
        }
        if s.document_kind() == Some(crate::document::Kind::Config)
            && matches!(pointer, "/tenant/apple" | "/tenant/android")
        {
            return s.form_management_field(ctx, pointer, label, setting, value);
        }
        if s.document_kind() == Some(crate::document::Kind::Config)
            && pointer.starts_with("/policies/")
            && pointer.ends_with("/path")
        {
            return s.form_policy_path_row(ctx, pointer, label, setting, value);
        }
        match (setting.value_type, value) {
            (ValueType::Array, _) | (_, Some(Value::Array(_))) => {
                s.form_array_field(ctx, pointer, label, setting, value)
            }
            (ValueType::Dict, _) | (_, Some(Value::Object(_))) => {
                s.form_dict_field(ctx, pointer, label, setting, value)
            }
            _ => s.form_scalar_row(ctx, pointer, label, setting, value),
        }
    }

    fn form_scalar_row(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        label: &str,
        setting: &Setting,
        value: Option<&Value>,
    ) -> El {
        let s = self;
        let k = ctx.k;
        let (control, error) = s.form_scalar_control(ctx, pointer, label, setting, value);
        let left = row().grow(1.0).min_w(0.0).child(s.form_label_block(
            k,
            label,
            setting.description.as_deref(),
            value.is_some(),
        ));
        s.form_row_frame(
            k,
            pointer,
            48.0,
            s.form_focus_press(pointer),
            [
                left,
                s.form_slot(k, Some(control), error),
                s.form_setting_actions(k, pointer, value.is_some()),
            ],
        )
    }

    fn form_scalar_control(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        label: &str,
        setting: &Setting,
        value: Option<&Value>,
    ) -> (El, Option<String>) {
        let s = self;
        let k = ctx.k;
        if !setting.values.is_empty() {
            return (
                s.form_select_control(ctx, pointer, label, setting, value),
                None,
            );
        }
        match setting.value_type {
            ValueType::Bool => (s.form_bool_control(k, pointer, label, value), None),
            _ => s.form_text_control(k, pointer, label, setting),
        }
    }

    fn form_row_frame(
        &self,
        k: &Kit,
        pointer: &str,
        min_h: f32,
        press: impl Fn(&mut State) + 'static,
        cells: [El; 3],
    ) -> El {
        let s = self;
        let [left, slot, actions] = cells;
        let mut frame = row()
            .key(format!("field:{pointer}"))
            .w_full()
            .min_h(min_h)
            .px(14.0)
            .py(10.0)
            .gap(16.0)
            .items_center()
            .hover_group()
            .on_press(press);
        if s.focus.as_deref() == Some(pointer) {
            frame = frame.child(
                el().key("form-focus")
                    .matched("form-focus")
                    .matched_in_place()
                    .matched_motion(Curve::tween(0.22, Easing::EASE_OUT))
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .fill(k.c.hover),
            );
        }
        frame
            .child(left.key("label"))
            .child(slot.key("control"))
            .child(actions.key("actions"))
    }

    fn form_text_control(
        &self,
        k: &Kit,
        pointer: &str,
        label: &str,
        setting: &Setting,
    ) -> (El, Option<String>) {
        let s = self;
        let empty = TextEdit::new("");
        let edit = s.buffers.get(pointer).unwrap_or(&empty);
        let error = parse_text(setting, &edit.text).err();
        let edit_pointer = pointer.to_owned();
        let change_pointer = pointer.to_owned();
        let change_setting = setting.clone();
        let input = TextInput::new(edit)
            .label(label.to_owned())
            .placeholder(placeholder(setting))
            .width(None)
            .on_edit(move |s: &mut State| s.editing_buffer(&edit_pointer))
            .on_change(move |s: &mut State, _tx: &mut Tx| {
                s.commit_text(&change_pointer, &change_setting)
            })
            .build(k);
        (input, error)
    }

    fn form_select_control(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        label: &str,
        setting: &Setting,
        value: Option<&Value>,
    ) -> El {
        let s = self;
        let k = ctx.k;
        let labels: Vec<String> = setting
            .values
            .iter()
            .map(|choice| {
                choice
                    .title
                    .clone()
                    .unwrap_or_else(|| display_value(&choice.value))
            })
            .collect();
        let values: Vec<Value> = setting
            .values
            .iter()
            .map(|choice| choice.value.clone())
            .collect();
        let current = value
            .and_then(|value| values.iter().position(|choice| choice == value))
            .map(|index| labels[index].clone());
        let open = s.open_select.as_deref() == Some(pointer);
        let toggle = pointer.to_owned();
        let choose = pointer.to_owned();
        let choose_labels = labels.clone();
        let choose_values = values.clone();
        Select::new(pointer.to_owned(), labels.as_slice())
            .label(label.to_owned())
            .current(current.as_deref())
            .open(open)
            .on_toggle(move |s: &mut State| s.toggle_select(&toggle))
            .on_close(|s: &mut State| s.close_select())
            .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| {
                s.choose(&choose, &choose_labels, &choose_values, picked);
            })
            .build(k, &mut *ctx.layer)
            .w_full()
    }

    fn form_array_field(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        label: &str,
        setting: &Setting,
        value: Option<&Value>,
    ) -> El {
        let s = self;
        let k = ctx.k;
        let item = setting
            .items
            .as_deref()
            .cloned()
            .unwrap_or_else(|| raw_setting(""));
        let count = items(value).len();
        let key = s.form_group_key(pointer);
        let collapsed = s.collapsed.contains(&key);
        let add_pointer = pointer.to_owned();
        let default = default_value(&item);
        let add =
            if s.document_kind() == Some(crate::document::Kind::Config) && pointer == "/policies" {
                row()
                    .gap(2.0)
                    .center_y()
                    .child(
                        Button::new("Apple")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .help("New Apple policy")
                            .on_press(|s: &mut State| s.new_document(Template::AppleYaml))
                            .build(k),
                    )
                    .child(
                        Button::new("Windows")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .help("New Windows policy")
                            .on_press(|s: &mut State| s.new_document(Template::Windows))
                            .build(k),
                    )
                    .child(
                        Button::new("Android")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .help("New Android policy")
                            .on_press(|s: &mut State| s.new_document(Template::Android))
                            .build(k),
                    )
            } else {
                Button::new("Add")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .leading(icon(&icons::PLUS_SMALL, 14.0).color(k.c.icon_muted))
                    .on_press(move |s: &mut State| s.push_item(&add_pointer, default.clone()))
                    .build(k)
            };
        let toggle = key.clone();
        let left = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(6.0)
            .items_center()
            .child(s.form_chevron(k, 14.0, collapsed))
            .child(s.form_title_text(k, label, value.is_some()).shrink())
            .child(s.mod_count(k, count, ui::Tone::Neutral));
        let header = s.form_row_frame(
            k,
            pointer,
            48.0,
            move |s: &mut State| s.toggle_collapsed(&toggle),
            [
                left,
                s.form_slot(k, Some(add), None),
                s.form_setting_actions(k, pointer, value.is_some()),
            ],
        );
        let mut group = col().key(format!("list:{pointer}")).w_full().child(header);
        if !collapsed && count > 0 {
            let mut list = col().w_full();
            for index in 0..count {
                let item_pointer = child(pointer, &index.to_string());
                list = list.child(s.form_item_row(ctx, &item_pointer, index, label, &item));
            }
            group = group.child(s.form_guide(k, list));
        }
        group
    }

    fn form_item_row(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        index: usize,
        label: &str,
        item: &Setting,
    ) -> El {
        let s = self;
        let k = ctx.k;
        let value = s.doc.as_ref().and_then(|doc| doc.json.pointer(pointer));
        let name = item_label(label, index, value);
        if matches!(item.value_type, ValueType::Array | ValueType::Dict)
            || value.is_some_and(|value| value.is_object() || value.is_array())
        {
            return s.form_field(ctx, pointer, &name, item);
        }
        let (control, error) = s.form_scalar_control(ctx, pointer, &name, item, value);
        let left = row()
            .grow(1.0)
            .min_w(0.0)
            .child(s.mod_faint(k, (index + 1).to_string()));
        s.form_row_frame(
            k,
            pointer,
            36.0,
            s.form_focus_press(pointer),
            [
                left,
                s.form_slot(k, Some(control), error),
                s.form_remove_action(k, pointer),
            ],
        )
    }

    fn form_dict_field(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        label: &str,
        setting: &Setting,
        value: Option<&Value>,
    ) -> El {
        let s = self;
        let k = ctx.k;
        let key = s.form_group_key(pointer);
        let collapsed = s.collapsed.contains(&key);
        let toggle = key.clone();
        let left = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(6.0)
            .items_center()
            .child(s.form_chevron(k, 14.0, collapsed))
            .child(s.form_title_text(k, label, value.is_some()).shrink());
        let header = s.form_row_frame(
            k,
            pointer,
            48.0,
            move |s: &mut State| s.toggle_collapsed(&toggle),
            [
                left,
                s.form_slot(k, None, None),
                s.form_setting_actions(k, pointer, value.is_some()),
            ],
        );
        let mut group = col().key(format!("dict:{pointer}")).w_full().child(header);
        if !collapsed {
            let mut children = col().w_full();
            for child_setting in &setting.settings {
                let child_pointer = child(pointer, &child_setting.key);
                children = children.child(s.form_field(
                    ctx,
                    &child_pointer,
                    &label_of(child_setting),
                    child_setting,
                ));
            }
            if let Some(map) = value.and_then(Value::as_object) {
                for name in map
                    .keys()
                    .filter(|name| !setting.settings.iter().any(|known| &known.key == *name))
                {
                    let name_pointer = child(pointer, name);
                    children =
                        children.child(s.form_field(ctx, &name_pointer, name, &raw_setting(name)));
                }
            }
            group = group.child(s.form_guide(k, children));
        }
        group
    }
}

impl State {
    fn form_file_reference(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        label: &str,
        setting: &Setting,
        value: Option<&Value>,
    ) -> El {
        let s = self;
        let k = ctx.k;
        let empty = TextEdit::new("");
        let edit = s.buffers.get(pointer).unwrap_or(&empty);
        let edit_pointer = pointer.to_owned();
        let change_pointer = pointer.to_owned();
        let input = TextInput::new(edit)
            .label(label.to_owned())
            .placeholder("Relative path, e.g. ./logo.png")
            .width(None)
            .on_edit(move |s: &mut State| s.editing_buffer(&edit_pointer))
            .on_change(move |s: &mut State, _tx: &mut Tx| {
                let text = s
                    .buffers
                    .get(&change_pointer)
                    .map(|edit| edit.text.clone())
                    .unwrap_or_default();
                s.set_file_reference(&change_pointer, &text);
            })
            .build(k);
        let choose_pointer = pointer.to_owned();
        let choose = IconButton::new(&icons::OPEN_FILE)
            .variant(IconButtonVariant::GhostMuted)
            .help("Choose file")
            .on_press(move |s: &mut State, tx: &mut Tx| s.ask_file_reference(&choose_pointer, tx))
            .build(k);
        let control = row()
            .w_full()
            .gap(4.0)
            .center_y()
            .child(input.grow(1.0).min_w(0.0))
            .child(choose);
        let path = value.and_then(file_ref_path);
        let left = row().grow(1.0).min_w(0.0).child(s.form_label_block(
            k,
            label,
            setting.description.as_deref(),
            path.is_some(),
        ));
        let error = path.and_then(|path| s.file_reference_error(path));
        s.form_row_frame(
            k,
            pointer,
            48.0,
            s.form_focus_press(pointer),
            [
                left,
                s.form_slot(k, Some(control), error),
                s.form_setting_actions(k, pointer, value.is_some()),
            ],
        )
    }

    fn file_reference_error(&self, path: &str) -> Option<String> {
        let base = self.doc.as_ref()?.path.as_ref()?.parent()?;
        let resolved = base.join(path);
        match std::fs::metadata(&resolved) {
            Ok(metadata) if metadata.is_file() => None,
            Ok(_) => Some("Not a file".to_owned()),
            Err(_) => Some("File does not exist".to_owned()),
        }
    }

    fn form_management_field(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        label: &str,
        setting: &Setting,
        value: Option<&Value>,
    ) -> El {
        let s = self;
        let k = ctx.k;
        let on = value.is_some_and(Value::is_object);
        let toggle = pointer.to_owned();
        let switch = Switch::new(on)
            .label(label.to_owned())
            .hide_label()
            .on_toggle(move |s: &mut State| s.toggle_os_management(&toggle))
            .build(k);
        let left = row().grow(1.0).min_w(0.0).child(s.form_label_block(
            k,
            label,
            setting.description.as_deref(),
            on,
        ));
        let header = s.form_row_frame(
            k,
            pointer,
            48.0,
            s.form_focus_press(pointer),
            [
                left,
                s.form_slot(k, Some(switch), None),
                s.form_setting_actions(k, pointer, on),
            ],
        );
        let mut group = col()
            .key(format!("management:{pointer}"))
            .w_full()
            .child(header);
        if let Some(Value::Object(map)) = value {
            let mut children = col().w_full();
            for child_setting in &setting.settings {
                let child_pointer = child(pointer, &child_setting.key);
                children = children.child(s.form_field(
                    ctx,
                    &child_pointer,
                    &label_of(child_setting),
                    child_setting,
                ));
            }
            for key in map
                .keys()
                .filter(|key| !setting.settings.iter().any(|known| &known.key == *key))
            {
                let child_pointer = child(pointer, key);
                children =
                    children.child(s.form_field(ctx, &child_pointer, key, &raw_setting(key)));
            }
            group = group.child(s.form_guide(k, children));
        }
        group
    }

    fn form_policy_path_row(
        &self,
        ctx: &mut Ctx,
        pointer: &str,
        label: &str,
        setting: &Setting,
        value: Option<&Value>,
    ) -> El {
        let s = self;
        let k = ctx.k;
        let (control, error) = s.form_text_control(k, pointer, label, setting);
        let left = row().grow(1.0).min_w(0.0).child(s.form_label_block(
            k,
            label,
            setting.description.as_deref(),
            value.is_some(),
        ));
        let mut actions = s.form_actions_row();
        if let Some(path) = value
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
        {
            let path = path.to_owned();
            actions = actions.child(
                IconButton::new(&icons::OPEN_FILE)
                    .variant(IconButtonVariant::GhostMuted)
                    .help("Open policy")
                    .on_press(move |s: &mut State| s.open_relative(&path))
                    .build(k)
                    .key("open-policy"),
            );
        }
        if value.is_some() {
            let clear = pointer.to_owned();
            actions = actions.child(
                IconButton::new(&icons::OUTLINE_RESET)
                    .variant(IconButtonVariant::GhostMuted)
                    .help("Clear value")
                    .on_press(move |s: &mut State| s.clear_value(&clear))
                    .build(k)
                    .key("clear"),
            );
        }
        let inspect = pointer.to_owned();
        actions = actions
            .child(
                IconButton::new(&icons::INFO)
                    .variant(IconButtonVariant::GhostMuted)
                    .help("Show details")
                    .on_press(move |s: &mut State| s.inspect(&inspect))
                    .build(k)
                    .key("inspect"),
            )
            .key("actions")
            .group_opacity(1.0, 1.0);
        let _ = ctx;
        s.form_row_frame(
            k,
            pointer,
            48.0,
            s.form_focus_press(pointer),
            [left, s.form_slot(k, Some(control), error), actions],
        )
    }

    fn form_section_key(&self, section: &Section) -> String {
        format!("section:{}:{}", section.base, section.subtitle)
    }
    fn form_group_key(&self, pointer: &str) -> String {
        format!("group:{pointer}")
    }
    pub fn form_visible<'a>(
        &self,
        section: &'a Section,
        json: &Value,
        show_all: bool,
    ) -> (Vec<&'a Setting>, usize) {
        let default_shown = |setting: &Setting| {
            setting.required || json.pointer(&child(&section.base, &setting.key)).is_some()
        };
        let shown = section
            .rows
            .iter()
            .filter(|setting| show_all || default_shown(setting))
            .collect();
        let unset = section
            .rows
            .iter()
            .filter(|setting| !default_shown(setting))
            .count();
        (shown, unset)
    }
    pub fn form_configured_count(&self, section: &Section, json: &Value) -> usize {
        section
            .rows
            .iter()
            .filter(|setting| json.pointer(&child(&section.base, &setting.key)).is_some())
            .count()
            + section.raw.len()
    }
    fn form_footer_label(&self, unset: usize, show_all: bool) -> Option<String> {
        match (unset, show_all) {
            (0, _) => None,
            (_, true) => Some("Hide unset settings".to_owned()),
            (1, false) => Some("Show 1 more setting".to_owned()),
            (count, false) => Some(format!("Show {count} more settings")),
        }
    }
    fn form_section_header(
        &self,
        k: &Kit,
        section: &Section,
        key: &str,
        configured: usize,
        collapsed: bool,
    ) -> El {
        let s = self;
        let toggle = key.to_owned();
        let mut header = row()
            .key(format!("header:{key}"))
            .w_full()
            .h(44.0)
            .px(14.0)
            .gap(8.0)
            .items_center()
            .hover_group()
            .on_press(move |s: &mut State| s.toggle_collapsed(&toggle))
            .child(s.form_chevron(k, 16.0, collapsed))
            .child(
                text(section.title.clone())
                    .font(k.ty.ui_medium)
                    .color(k.c.text_strong)
                    .truncate()
                    .shrink(),
            )
            .child(s.mod_mono(k, section.subtitle.clone()).truncate().shrink())
            .child(s.mod_spacer())
            .child(s.mod_faint(k, format!("{configured} configured")));
        if let Some(remove) = &section.remove {
            let pointer = remove.clone();
            header = header.child(
                IconButton::new(&icons::OUTLINE_TRASH)
                    .variant(IconButtonVariant::GhostDanger)
                    .help("Remove payload")
                    .on_press(move |s: &mut State| s.remove_at(&pointer))
                    .build(k)
                    .group_opacity(0.0, 1.0),
            );
        }
        header
    }
    fn form_footer_row(&self, k: &Kit, key: &str, label: &str, show_all: bool, empty: bool) -> El {
        let s = self;
        let toggle = key.to_owned();
        let mut footer = row()
            .key(format!("footer:{key}"))
            .w_full()
            .min_h(40.0)
            .px(14.0)
            .gap(8.0)
            .items_center()
            .hover(k.c.hover)
            .on_press(move |s: &mut State| s.toggle_show_all(&toggle));
        if empty {
            footer = footer.child(s.mod_faint(k, "No settings configured"));
        }
        footer
            .child(s.mod_spacer())
            .child(s.mod_muted(k, label.to_owned()))
            .child(s.form_chevron(k, 14.0, !show_all))
    }
    fn form_chevron(&self, k: &Kit, size: f32, collapsed: bool) -> El {
        icon(&icons::OUTLINE_CHEVRON_RIGHT, size)
            .color(k.c.icon_muted)
            .icon_rotation(if collapsed { 0.0 } else { FRAC_PI_2 })
    }
    fn form_focus_press(&self, pointer: &str) -> impl Fn(&mut State) + 'static {
        let pointer = pointer.to_owned();
        move |s: &mut State| s.focus_pointer(&pointer)
    }
    fn form_slot(&self, k: &Kit, control: Option<El>, error: Option<String>) -> El {
        let mut slot = col().w(240.0).gap(4.0).items_end();
        if let Some(control) = control {
            slot = slot.child(control);
        }
        if let Some(error) = error {
            slot = slot.child(text(error).font(k.ty.text_xsmall).color(k.c.danger.fg));
        }
        slot
    }
    fn form_actions_row(&self) -> El {
        row()
            .w(76.0)
            .gap(2.0)
            .justify_end()
            .items_center()
            .group_opacity(0.0, 1.0)
    }
    fn form_setting_actions(&self, k: &Kit, pointer: &str, set: bool) -> El {
        let s = self;
        let mut actions = s.form_actions_row();
        if set {
            let clear = pointer.to_owned();
            actions = actions.child(
                IconButton::new(&icons::OUTLINE_RESET)
                    .variant(IconButtonVariant::GhostMuted)
                    .help("Clear value")
                    .on_press(move |s: &mut State| s.clear_value(&clear))
                    .build(k)
                    .key("clear"),
            );
        }
        let inspect = pointer.to_owned();
        actions.child(
            IconButton::new(&icons::INFO)
                .variant(IconButtonVariant::GhostMuted)
                .help("Show details")
                .on_press(move |s: &mut State| s.inspect(&inspect))
                .build(k)
                .key("inspect"),
        )
    }
    fn form_remove_action(&self, k: &Kit, pointer: &str) -> El {
        let s = self;
        let remove = pointer.to_owned();
        s.form_actions_row().child(
            IconButton::new(&icons::OUTLINE_XMARK)
                .variant(IconButtonVariant::GhostDanger)
                .help("Remove item")
                .on_press(move |s: &mut State| s.remove_at(&remove))
                .build(k),
        )
    }
    fn form_title_text(&self, k: &Kit, label: &str, set: bool) -> El {
        text(label.to_owned())
            .font(k.ty.text_small_medium)
            .color(if set { k.c.text_base } else { k.c.text_weak })
            .truncate()
    }
    fn form_label_block(&self, k: &Kit, label: &str, description: Option<&str>, set: bool) -> El {
        let s = self;
        let mut block = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(s.form_title_text(k, label, set));
        if let Some(paragraph) = description
            .and_then(|description| description.split("\n\n").next())
            .map(str::trim)
            .filter(|paragraph| !paragraph.is_empty())
        {
            block = block.child(ui::docs_markdown(
                k,
                paragraph,
                true,
                &format!("description:{label}"),
            ));
        }
        block
    }
    fn form_bool_control(&self, k: &Kit, pointer: &str, label: &str, value: Option<&Value>) -> El {
        let on = value.and_then(Value::as_bool).unwrap_or(false);
        let toggle = pointer.to_owned();
        Switch::new(on)
            .label(label.to_owned())
            .hide_label()
            .on_toggle(move |s: &mut State| s.toggle_bool(&toggle))
            .build(k)
    }
    fn form_guide(&self, k: &Kit, children: El) -> El {
        row()
            .w_full()
            .pl(22.0)
            .items_stretch()
            .child(el().w(1.0).fill(k.c.border_weak))
            .child(col().grow(1.0).min_w(0.0).child(children))
    }
}
