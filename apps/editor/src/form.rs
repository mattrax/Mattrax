//! The form: one section per payload or definition a document uses, with a
//! control for each setting, and the rows for keys no definition describes.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use mttx_definitions::{Definition, DefinitionKind, Setting, ValueType};
use mttx_policy::{Catalog, DocumentKind};
use rune::tok::type_;
use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Field, Select, Switch, TextInput};
use serde_json::{Map, Value};

use crate::edits::child;
use crate::state::State;
use crate::view::{Ctx, muted};

const APPLE_PAYLOAD_KEYS: &[&str] = &[
    "PayloadType",
    "PayloadVersion",
    "PayloadIdentifier",
    "PayloadUUID",
    "PayloadDisplayName",
    "PayloadDescription",
    "PayloadOrganization",
    "PayloadEnabled",
];

pub struct Section {
    pub title: String,
    pub subtitle: String,
    /// The JSON pointer of the map whose keys these settings are.
    pub base: String,
    /// The pointer removed by the section's Remove button.
    pub remove: Option<String>,
    pub rows: Vec<Setting>,
    pub raw: Vec<String>,
    pub definition: Option<Definition>,
}

/// A setting for a key no definition describes: any value, shown as text.
pub fn raw_setting(key: &str) -> Setting {
    Setting {
        key: key.to_owned(),
        value_type: ValueType::Any,
        title: None,
        description: None,
        required: false,
        default: None,
        min: None,
        max: None,
        min_length: None,
        max_length: None,
        pattern: None,
        values: Vec::new(),
        items: None,
        settings: Vec::new(),
        windows: None,
        availability: Default::default(),
    }
}

pub fn label_of(setting: &Setting) -> String {
    setting.title.clone().unwrap_or_else(|| setting.key.clone())
}

pub fn build(
    kind: DocumentKind,
    json: &Value,
    catalog: &Catalog,
    extra: &[String],
) -> Vec<Section> {
    match kind {
        DocumentKind::AppleYaml => apple_yaml(json, catalog),
        DocumentKind::AppleProfile => apple_profile(json, catalog),
        DocumentKind::AppleDeclaration => declaration(json, catalog),
        DocumentKind::WindowsPolicy => windows(json, catalog, extra),
        DocumentKind::AndroidPolicy => android(json, catalog, extra),
    }
}

/// The form of `mattrax.yaml`: its settings at the document root.
pub fn config(json: &Value) -> Vec<Section> {
    static DEFINITION: OnceLock<Definition> = OnceLock::new();
    let definition = DEFINITION.get_or_init(mttx_config_schema::config_definition);
    let rows = definition.settings.clone();
    let raw = unmatched(object_keys(Some(json), &[]), &rows);
    vec![Section {
        title: definition.title.clone(),
        subtitle: "mattrax.yaml".to_owned(),
        base: String::new(),
        remove: None,
        rows,
        raw,
        definition: Some(definition.clone()),
    }]
}

fn apple_yaml(json: &Value, catalog: &Catalog) -> Vec<Section> {
    let mut sections = vec![profile_section("Profile", json, &["payloads"])];
    for (index, item) in items(json.get("payloads")).iter().enumerate() {
        let target = text_of(item.get("type"));
        let title = item.get("name").and_then(Value::as_str).map(str::to_owned);
        sections.push(section(
            catalog,
            DefinitionKind::ApplePayload,
            &target,
            title,
            format!("/payloads/{index}/settings"),
            Some(format!("/payloads/{index}")),
            object_keys(item.get("settings"), &[]),
        ));
    }
    sections
}

fn apple_profile(json: &Value, catalog: &Catalog) -> Vec<Section> {
    let mut sections = vec![profile_section("Profile", json, &["PayloadContent"])];
    for (index, item) in items(json.get("PayloadContent")).iter().enumerate() {
        let target = text_of(item.get("PayloadType"));
        let title = item
            .get("PayloadDisplayName")
            .and_then(Value::as_str)
            .map(str::to_owned);
        sections.push(section(
            catalog,
            DefinitionKind::ApplePayload,
            &target,
            title,
            format!("/PayloadContent/{index}"),
            Some(format!("/PayloadContent/{index}")),
            object_keys(Some(item), APPLE_PAYLOAD_KEYS),
        ));
    }
    sections
}

fn declaration(json: &Value, catalog: &Catalog) -> Vec<Section> {
    let target = text_of(json.get("Type"));
    vec![
        profile_section("Declaration", json, &["Payload"]),
        section(
            catalog,
            DefinitionKind::AppleDeclaration,
            &target,
            None,
            "/Payload".to_owned(),
            None,
            object_keys(json.get("Payload"), &[]),
        ),
    ]
}

fn windows(json: &Value, catalog: &Catalog, extra: &[String]) -> Vec<Section> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut other = Vec::new();
    for key in object_keys(json.get("settings"), &[]) {
        match catalog.windows_setting(&key) {
            Some((definition, _)) => groups
                .entry(definition.target.clone())
                .or_default()
                .push(key),
            None => other.push(key),
        }
    }
    for target in extra {
        groups.entry(target.clone()).or_default();
    }
    let mut sections = Vec::new();
    for (target, present) in groups {
        let Some(definition) = catalog
            .definition(DefinitionKind::WindowsCsp, &target)
            .cloned()
        else {
            other.extend(present);
            continue;
        };
        let rows: Vec<Setting> = definition
            .settings
            .iter()
            .map(|setting| Setting {
                key: format!("{target}/{}", setting.key),
                ..setting.clone()
            })
            .collect();
        let raw = unmatched(present, &rows);
        sections.push(Section {
            title: definition.title.clone(),
            subtitle: target,
            base: "/settings".to_owned(),
            remove: None,
            rows,
            raw,
            definition: Some(definition),
        });
    }
    if !other.is_empty() {
        sections.push(Section {
            title: "Other settings".to_owned(),
            subtitle: "No definition describes these keys".to_owned(),
            base: "/settings".to_owned(),
            remove: None,
            rows: Vec::new(),
            raw: other,
            definition: None,
        });
    }
    sections
}

fn android(json: &Value, catalog: &Catalog, extra: &[String]) -> Vec<Section> {
    let mut extra_sections = Vec::new();
    let mut defined = Vec::new();
    for target in extra {
        let definition = catalog
            .definition(DefinitionKind::AndroidSetting, target)
            .or_else(|| catalog.definition(DefinitionKind::AndroidAppConfig, target))
            .cloned();
        let Some(definition) = definition else {
            continue;
        };
        let rows = definition.settings.clone();
        defined.extend(rows.iter().map(|row| row.key.clone()));
        extra_sections.push(Section {
            title: definition.title.clone(),
            subtitle: target.clone(),
            base: String::new(),
            remove: None,
            rows,
            raw: Vec::new(),
            definition: Some(definition),
        });
    }
    let raw = object_keys(Some(json), &[])
        .into_iter()
        .filter(|key| !defined.contains(key))
        .collect();
    let mut sections = vec![Section {
        title: "Policy".to_owned(),
        subtitle: "Top-level keys".to_owned(),
        base: String::new(),
        remove: None,
        rows: Vec::new(),
        raw,
        definition: None,
    }];
    sections.extend(extra_sections);
    sections
}

fn profile_section(title: &str, json: &Value, structural: &[&str]) -> Section {
    Section {
        title: title.to_owned(),
        subtitle: "Top-level keys".to_owned(),
        base: String::new(),
        remove: None,
        rows: Vec::new(),
        raw: object_keys(Some(json), structural),
        definition: None,
    }
}

fn section(
    catalog: &Catalog,
    kind: DefinitionKind,
    target: &str,
    title: Option<String>,
    base: String,
    remove: Option<String>,
    present: Vec<String>,
) -> Section {
    let definition = catalog.definition(kind, target).cloned();
    let rows: Vec<Setting> = definition
        .as_ref()
        .map(|definition| definition.settings.clone())
        .unwrap_or_default();
    let raw = unmatched(present, &rows);
    let title = title
        .or_else(|| {
            definition
                .as_ref()
                .map(|definition| definition.title.clone())
        })
        .unwrap_or_else(|| target.to_owned());
    Section {
        title,
        subtitle: target.to_owned(),
        base,
        remove,
        rows,
        raw,
        definition,
    }
}

fn unmatched(present: Vec<String>, rows: &[Setting]) -> Vec<String> {
    present
        .into_iter()
        .filter(|key| !rows.iter().any(|row| &row.key == key))
        .collect()
}

fn items(value: Option<&Value>) -> &[Value] {
    value
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn object_keys(value: Option<&Value>, skip: &[&str]) -> Vec<String> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.keys()
                .filter(|key| !skip.contains(&key.as_str()))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn text_of(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().to_owned()
}

pub fn display_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn default_value(setting: &Setting) -> Value {
    match setting.value_type {
        ValueType::Bool => Value::Bool(false),
        ValueType::Int | ValueType::Real => Value::from(0),
        ValueType::Array => Value::Array(Vec::new()),
        ValueType::Dict => Value::Object(Map::new()),
        _ => Value::String(String::new()),
    }
}

/// The value typed into a setting's field, or `None` when the field is empty.
pub fn parse_text(setting: &Setting, text: &str) -> Result<Option<Value>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let trimmed = text.trim();
    match setting.value_type {
        ValueType::Int => {
            let number: i64 = trimmed
                .parse()
                .map_err(|_| "Enter a whole number".to_owned())?;
            check_range(setting, number as f64)?;
            Ok(Some(Value::from(number)))
        }
        ValueType::Real => {
            let number: f64 = trimmed.parse().map_err(|_| "Enter a number".to_owned())?;
            check_range(setting, number)?;
            serde_json::Number::from_f64(number)
                .map(|number| Some(Value::Number(number)))
                .ok_or_else(|| "Enter a finite number".to_owned())
        }
        ValueType::Any => Ok(Some(
            serde_json::from_str(trimmed).unwrap_or_else(|_| Value::String(text.to_owned())),
        )),
        _ => Ok(Some(Value::String(text.to_owned()))),
    }
}

fn check_range(setting: &Setting, number: f64) -> Result<(), String> {
    if let Some(min) = setting.min
        && number < min
    {
        return Err(format!("Must be at least {min}"));
    }
    if let Some(max) = setting.max
        && number > max
    {
        return Err(format!("Must be at most {max}"));
    }
    Ok(())
}

fn placeholder(setting: &Setting) -> String {
    match (setting.value_type, setting.min, setting.max) {
        (ValueType::Int | ValueType::Real, Some(min), Some(max)) => format!("{min} to {max}"),
        (ValueType::Int, _, _) => "Whole number".to_owned(),
        (ValueType::Real, _, _) => "Number".to_owned(),
        _ => String::new(),
    }
}

pub fn view(s: &State, ctx: &mut Ctx) -> El {
    let mut body = col().gap(12.0).padding(12.0).w_full();
    if s.form.is_empty() {
        body = body.child(muted(
            ctx,
            "No settings yet. Add a payload from the library, or edit the document in Source.",
        ));
    }
    for section in &s.form {
        body = body.child(section_view(s, ctx, section));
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

fn section_view(s: &State, ctx: &mut Ctx, section: &Section) -> El {
    let t = ctx.t;
    let mut header = row().gap(8.0).items_center().child(
        col()
            .grow(1.0)
            .gap(2.0)
            .child(
                text(section.title.clone())
                    .font(type_::SECTION)
                    .color(t.text),
            )
            .child(
                text(section.subtitle.clone())
                    .font(type_::MONO_CAPTION)
                    .color(t.text_secondary),
            ),
    );
    if let Some(remove) = &section.remove {
        let pointer = remove.clone();
        header = header.child(
            Button::new("Remove")
                .variant(ButtonVariant::Outline)
                .on_press(move |s: &mut State| s.remove_at(&pointer))
                .build(ctx.k),
        );
    }
    let mut card = col()
        .gap(10.0)
        .padding(12.0)
        .radius(8.0)
        .fill(t.card)
        .border(1.0, t.card_border)
        .w_full()
        .child(header);
    for setting in &section.rows {
        let pointer = child(&section.base, &setting.key);
        card = card.child(field(s, ctx, &pointer, &label_of(setting), setting));
    }
    for key in &section.raw {
        let pointer = child(&section.base, key);
        card = card.child(field(s, ctx, &pointer, key, &raw_setting(key)));
    }
    card
}

pub fn field(s: &State, ctx: &mut Ctx, pointer: &str, label: &str, setting: &Setting) -> El {
    let value = s.value(pointer);
    match setting.value_type {
        ValueType::Array => array_field(s, ctx, pointer, label, setting, value),
        ValueType::Dict => dict_field(s, ctx, pointer, label, setting, value),
        _ if !setting.values.is_empty() => select_field(s, ctx, pointer, label, setting, value),
        _ if value.is_some_and(|value| value.is_object() || value.is_array()) => {
            readonly_field(ctx, pointer, label, value)
        }
        ValueType::Bool => bool_field(ctx, pointer, label, value),
        _ => text_field(s, ctx, pointer, label, setting, value),
    }
}

fn frame(ctx: &mut Ctx, pointer: &str, control: El, set: bool) -> El {
    let focus = pointer.to_owned();
    let clear_pointer = pointer.to_owned();
    let clear = Button::new("Clear")
        .variant(ButtonVariant::Ghost)
        .disabled(!set)
        .on_press(move |s: &mut State| s.clear_value(&clear_pointer))
        .build(ctx.k);
    row()
        .w_full()
        .gap(8.0)
        .items_center()
        .key(format!("field:{pointer}"))
        .on_press(move |s: &mut State| s.focus_pointer(&focus))
        .child(control.grow(1.0))
        .child(clear)
}

fn bool_field(ctx: &mut Ctx, pointer: &str, label: &str, value: Option<&Value>) -> El {
    let on = value.and_then(Value::as_bool).unwrap_or(false);
    let toggle = pointer.to_owned();
    let control = Switch::new(on)
        .label(label.to_owned())
        .on_toggle(move |s: &mut State| s.toggle_bool(&toggle))
        .build(ctx.k);
    frame(ctx, pointer, control, value.is_some())
}

fn text_field(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    label: &str,
    setting: &Setting,
    value: Option<&Value>,
) -> El {
    let empty = TextEdit::new("");
    let edit = s.buffers.get(pointer).unwrap_or(&empty);
    let error = parse_text(setting, &edit.text).err();
    let edit_pointer = pointer.to_owned();
    let change_pointer = pointer.to_owned();
    let change_setting = setting.clone();
    let input = TextInput::new(edit)
        .placeholder(placeholder(setting))
        .on_edit(move |s: &mut State| {
            s.editing = Some(edit_pointer.clone());
            s.buffers
                .entry(edit_pointer.clone())
                .or_insert_with(|| TextEdit::new(""))
        })
        .on_change(move |s: &mut State, _tx: &mut Tx| {
            s.commit_text(&change_pointer, &change_setting)
        })
        .build(ctx.k);
    let control = Field::new()
        .label(label.to_owned())
        .control(input)
        .error_opt(error)
        .build(ctx.k);
    frame(ctx, pointer, control, value.is_some())
}

fn select_field(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    label: &str,
    setting: &Setting,
    value: Option<&Value>,
) -> El {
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
    let select = Select::new(pointer.to_owned(), labels.as_slice())
        .current(current.as_deref())
        .open(open)
        .on_toggle(move |s: &mut State| s.toggle_select(&toggle))
        .on_close(|s: &mut State| s.open_select = None)
        .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| {
            s.choose(&choose, &choose_labels, &choose_values, picked);
        })
        .build(ctx.k, &mut *ctx.layer);
    let control = Field::new()
        .label(label.to_owned())
        .control(select)
        .build(ctx.k);
    frame(ctx, pointer, control, value.is_some())
}

fn readonly_field(ctx: &mut Ctx, pointer: &str, label: &str, value: Option<&Value>) -> El {
    let json = value.map(Value::to_string).unwrap_or_default();
    let control = text(json)
        .font(type_::BODY.mono())
        .color(ctx.t.text_secondary);
    let control = Field::new()
        .label(label.to_owned())
        .control(control)
        .build(ctx.k);
    frame(ctx, pointer, control, value.is_some())
}

fn array_field(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    label: &str,
    setting: &Setting,
    value: Option<&Value>,
) -> El {
    let item = setting
        .items
        .as_deref()
        .cloned()
        .unwrap_or_else(|| raw_setting(""));
    let count = items(value).len();
    let t = ctx.t;
    let header = row()
        .gap(8.0)
        .items_center()
        .child(text(label.to_owned()).font(type_::BODY).color(t.text))
        .child(
            text(format!("{count} items"))
                .font(type_::MONO_CAPTION)
                .color(t.text_secondary),
        );
    let mut list = col().gap(8.0).w_full().child(header);
    for index in 0..count {
        let item_pointer = child(pointer, &index.to_string());
        list = list.child(field(
            s,
            ctx,
            &item_pointer,
            &format!("{label} {}", index + 1),
            &item,
        ));
    }
    let add_pointer = pointer.to_owned();
    let default = default_value(&item);
    list.child(
        Button::new("Add item")
            .variant(ButtonVariant::Outline)
            .on_press(move |s: &mut State| s.push_item(&add_pointer, default.clone()))
            .build(ctx.k),
    )
}

fn dict_field(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    label: &str,
    setting: &Setting,
    value: Option<&Value>,
) -> El {
    let t = ctx.t;
    let mut group = col()
        .gap(8.0)
        .w_full()
        .child(text(label.to_owned()).font(type_::BODY).color(t.text));
    for child_setting in &setting.settings {
        let child_pointer = child(pointer, &child_setting.key);
        group = group.child(field(
            s,
            ctx,
            &child_pointer,
            &label_of(child_setting),
            child_setting,
        ));
    }
    if let Some(map) = value.and_then(Value::as_object) {
        for key in map
            .keys()
            .filter(|key| !setting.settings.iter().any(|known| &known.key == *key))
        {
            let key_pointer = child(pointer, key);
            group = group.child(field(s, ctx, &key_pointer, key, &raw_setting(key)));
        }
    }
    group
}
