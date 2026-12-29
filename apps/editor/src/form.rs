//! The form: one section per payload or definition a document uses, with a
//! control for each setting, and the rows for keys no definition describes.

use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;
use std::sync::OnceLock;

use mttx_definitions::{Definition, DefinitionKind, Setting, ValueType};
use mttx_policy::{Catalog, DocumentKind};
use rune::{Curve, Easing, El, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Select, Switch,
    TextInput,
};
use rune_theme_opencode::icons;
use serde_json::{Map, Value};

use crate::edits::child;
use crate::state::State;
use crate::ui;
use crate::view::Ctx;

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
    let k = ctx.k;
    let mut body = col()
        .w_full()
        .max_w(760.0)
        .self_center()
        .px(20.0)
        .py(24.0)
        .gap(16.0);
    if s.form.is_empty() {
        body = body.child(ui::empty(
            k,
            "No settings yet",
            "Add a payload from the library, or switch to Source.",
        ));
    }
    let none = Value::Null;
    let json = s.doc.as_ref().map_or(&none, |doc| &doc.json);
    for section in &s.form {
        body = body.child(section_view(s, ctx, json, section));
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

fn section_key(section: &Section) -> String {
    format!("section:{}:{}", section.base, section.subtitle)
}

fn group_key(pointer: &str) -> String {
    format!("group:{pointer}")
}

pub fn visible<'a>(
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

pub fn configured_count(section: &Section, json: &Value) -> usize {
    section
        .rows
        .iter()
        .filter(|setting| json.pointer(&child(&section.base, &setting.key)).is_some())
        .count()
        + section.raw.len()
}

fn footer_label(unset: usize, show_all: bool) -> Option<String> {
    match (unset, show_all) {
        (0, _) => None,
        (_, true) => Some("Hide unset settings".to_owned()),
        (1, false) => Some("Show 1 more setting".to_owned()),
        (count, false) => Some(format!("Show {count} more settings")),
    }
}

fn section_view(s: &State, ctx: &mut Ctx, json: &Value, section: &Section) -> El {
    let k = ctx.k;
    let key = section_key(section);
    let collapsed = s.collapsed.contains(&key);
    let show_all = s.show_all.contains(&key);
    let (shown, unset) = visible(section, json, show_all);
    let mut card = col()
        .key(key.clone())
        .w_full()
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .child(section_header(
            k,
            section,
            &key,
            configured_count(section, json),
            collapsed,
        ));
    if !collapsed {
        let empty = shown.is_empty() && section.raw.is_empty();
        let mut body = col().key(format!("body:{key}")).w_full();
        for setting in shown {
            let pointer = child(&section.base, &setting.key);
            body = body.child(ui::hairline(k)).child(field(
                s,
                ctx,
                &pointer,
                &label_of(setting),
                setting,
            ));
        }
        for raw_key in &section.raw {
            let pointer = child(&section.base, raw_key);
            body = body.child(ui::hairline(k)).child(field(
                s,
                ctx,
                &pointer,
                raw_key,
                &raw_setting(raw_key),
            ));
        }
        if let Some(label) = footer_label(unset, show_all) {
            body = body
                .child(ui::hairline(k))
                .child(footer_row(k, &key, &label, show_all, empty));
        }
        card = card.child(body);
    }
    card
}

fn section_header(k: &Kit, section: &Section, key: &str, configured: usize, collapsed: bool) -> El {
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
        .child(chevron(k, 16.0, collapsed))
        .child(
            text(section.title.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_strong)
                .truncate()
                .shrink(),
        )
        .child(ui::mono(k, section.subtitle.clone()).truncate().shrink())
        .child(ui::spacer())
        .child(ui::faint(k, format!("{configured} configured")));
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

fn footer_row(k: &Kit, key: &str, label: &str, show_all: bool, empty: bool) -> El {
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
        footer = footer.child(ui::faint(k, "No settings configured"));
    }
    footer
        .child(ui::spacer())
        .child(ui::muted(k, label.to_owned()))
        .child(chevron(k, 14.0, !show_all))
}

fn chevron(k: &Kit, size: f32, collapsed: bool) -> El {
    icon(&icons::OUTLINE_CHEVRON_RIGHT, size)
        .color(k.c.icon_muted)
        .icon_rotation(if collapsed { 0.0 } else { FRAC_PI_2 })
}

pub fn field(s: &State, ctx: &mut Ctx, pointer: &str, label: &str, setting: &Setting) -> El {
    let value = s.value(pointer);
    match (setting.value_type, value) {
        (ValueType::Array, _) | (_, Some(Value::Array(_))) => {
            array_field(s, ctx, pointer, label, setting, value)
        }
        (ValueType::Dict, _) | (_, Some(Value::Object(_))) => {
            dict_field(s, ctx, pointer, label, setting, value)
        }
        _ => scalar_row(s, ctx, pointer, label, setting, value),
    }
}

fn scalar_row(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    label: &str,
    setting: &Setting,
    value: Option<&Value>,
) -> El {
    let k = ctx.k;
    let (control, error) = scalar_control(s, ctx, pointer, label, setting, value);
    let left = row().grow(1.0).min_w(0.0).child(label_block(
        k,
        label,
        setting.description.as_deref(),
        value.is_some(),
    ));
    row_frame(
        s,
        k,
        pointer,
        48.0,
        focus_press(pointer),
        [
            left,
            slot(k, Some(control), error),
            setting_actions(k, pointer, value.is_some()),
        ],
    )
}

fn scalar_control(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    label: &str,
    setting: &Setting,
    value: Option<&Value>,
) -> (El, Option<String>) {
    let k = ctx.k;
    if !setting.values.is_empty() {
        return (select_control(s, ctx, pointer, label, setting, value), None);
    }
    match setting.value_type {
        ValueType::Bool => (bool_control(k, pointer, label, value), None),
        _ => text_control(s, k, pointer, label, setting),
    }
}

fn row_frame(
    s: &State,
    k: &Kit,
    pointer: &str,
    min_h: f32,
    press: impl Fn(&mut State) + 'static,
    cells: [El; 3],
) -> El {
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

fn focus_press(pointer: &str) -> impl Fn(&mut State) + 'static {
    let pointer = pointer.to_owned();
    move |s: &mut State| s.focus_pointer(&pointer)
}

fn slot(k: &Kit, control: Option<El>, error: Option<String>) -> El {
    let mut slot = col().w(240.0).gap(4.0).items_end();
    if let Some(control) = control {
        slot = slot.child(control);
    }
    if let Some(error) = error {
        slot = slot.child(text(error).font(k.ty.text_xsmall).color(k.c.danger.fg));
    }
    slot
}

fn actions_row() -> El {
    row()
        .w(76.0)
        .gap(2.0)
        .justify_end()
        .items_center()
        .group_opacity(0.0, 1.0)
}

fn setting_actions(k: &Kit, pointer: &str, set: bool) -> El {
    let mut actions = actions_row();
    if set {
        let clear = pointer.to_owned();
        actions = actions.child(
            IconButton::new(&icons::OUTLINE_RESET)
                .variant(IconButtonVariant::GhostMuted)
                .help("Clear value")
                .on_press(move |s: &mut State| s.clear_value(&clear))
                .build(k),
        );
    }
    let inspect = pointer.to_owned();
    actions.child(
        IconButton::new(&icons::INFO)
            .variant(IconButtonVariant::GhostMuted)
            .help("Show details")
            .on_press(move |s: &mut State| s.inspect(&inspect))
            .build(k),
    )
}

fn remove_action(k: &Kit, pointer: &str) -> El {
    let remove = pointer.to_owned();
    actions_row().child(
        IconButton::new(&icons::OUTLINE_XMARK)
            .variant(IconButtonVariant::GhostDanger)
            .help("Remove item")
            .on_press(move |s: &mut State| s.remove_at(&remove))
            .build(k),
    )
}

fn title_text(k: &Kit, label: &str, set: bool) -> El {
    text(label.to_owned())
        .font(k.ty.text_small_medium)
        .color(if set { k.c.text_base } else { k.c.text_weak })
        .truncate()
}

fn label_block(k: &Kit, label: &str, description: Option<&str>, set: bool) -> El {
    let mut block = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(title_text(k, label, set));
    if let Some(line) = description
        .and_then(|description| description.lines().next())
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        block = block.child(
            text(line.to_owned())
                .font(k.ty.text_xsmall)
                .color(k.c.text_weak)
                .truncate(),
        );
    }
    block
}

fn bool_control(k: &Kit, pointer: &str, label: &str, value: Option<&Value>) -> El {
    let on = value.and_then(Value::as_bool).unwrap_or(false);
    let toggle = pointer.to_owned();
    Switch::new(on)
        .label(label.to_owned())
        .hide_label()
        .on_toggle(move |s: &mut State| s.toggle_bool(&toggle))
        .build(k)
}

fn text_control(
    s: &State,
    k: &Kit,
    pointer: &str,
    label: &str,
    setting: &Setting,
) -> (El, Option<String>) {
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
        .on_edit(move |s: &mut State| {
            s.editing = Some(edit_pointer.clone());
            s.buffers
                .entry(edit_pointer.clone())
                .or_insert_with(|| TextEdit::new(""))
        })
        .on_change(move |s: &mut State, _tx: &mut Tx| {
            s.commit_text(&change_pointer, &change_setting)
        })
        .build(k);
    (input, error)
}

fn select_control(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    label: &str,
    setting: &Setting,
    value: Option<&Value>,
) -> El {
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
        .on_close(|s: &mut State| s.open_select = None)
        .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| {
            s.choose(&choose, &choose_labels, &choose_values, picked);
        })
        .build(k, &mut *ctx.layer)
        .w_full()
}

fn guide(k: &Kit, children: El) -> El {
    row()
        .w_full()
        .pl(22.0)
        .items_stretch()
        .child(el().w(1.0).fill(k.c.border_weak))
        .child(col().grow(1.0).min_w(0.0).child(children))
}

fn array_field(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    label: &str,
    setting: &Setting,
    value: Option<&Value>,
) -> El {
    let k = ctx.k;
    let item = setting
        .items
        .as_deref()
        .cloned()
        .unwrap_or_else(|| raw_setting(""));
    let count = items(value).len();
    let key = group_key(pointer);
    let collapsed = s.collapsed.contains(&key);
    let add_pointer = pointer.to_owned();
    let default = default_value(&item);
    let add = Button::new("Add")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .leading(icon(&icons::PLUS_SMALL, 14.0).color(k.c.icon_muted))
        .on_press(move |s: &mut State| s.push_item(&add_pointer, default.clone()))
        .build(k);
    let toggle = key.clone();
    let left = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(chevron(k, 14.0, collapsed))
        .child(title_text(k, label, value.is_some()).shrink())
        .child(ui::count(k, count, ui::Tone::Neutral));
    let header = row_frame(
        s,
        k,
        pointer,
        48.0,
        move |s: &mut State| s.toggle_collapsed(&toggle),
        [
            left,
            slot(k, Some(add), None),
            setting_actions(k, pointer, value.is_some()),
        ],
    );
    let mut group = col().key(format!("list:{pointer}")).w_full().child(header);
    if !collapsed && count > 0 {
        let mut list = col().w_full();
        for index in 0..count {
            let item_pointer = child(pointer, &index.to_string());
            list = list.child(item_row(s, ctx, &item_pointer, index, label, &item));
        }
        group = group.child(guide(k, list));
    }
    group
}

fn item_row(
    s: &State,
    ctx: &mut Ctx,
    pointer: &str,
    index: usize,
    label: &str,
    item: &Setting,
) -> El {
    let k = ctx.k;
    let name = format!("{label} {}", index + 1);
    let value = s.value(pointer);
    if matches!(item.value_type, ValueType::Array | ValueType::Dict)
        || value.is_some_and(|value| value.is_object() || value.is_array())
    {
        return field(s, ctx, pointer, &name, item);
    }
    let (control, error) = scalar_control(s, ctx, pointer, &name, item, value);
    let left = row()
        .grow(1.0)
        .min_w(0.0)
        .child(ui::faint(k, (index + 1).to_string()));
    row_frame(
        s,
        k,
        pointer,
        36.0,
        focus_press(pointer),
        [
            left,
            slot(k, Some(control), error),
            remove_action(k, pointer),
        ],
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
    let k = ctx.k;
    let key = group_key(pointer);
    let collapsed = s.collapsed.contains(&key);
    let toggle = key.clone();
    let left = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(chevron(k, 14.0, collapsed))
        .child(title_text(k, label, value.is_some()).shrink());
    let header = row_frame(
        s,
        k,
        pointer,
        48.0,
        move |s: &mut State| s.toggle_collapsed(&toggle),
        [
            left,
            slot(k, None, None),
            setting_actions(k, pointer, value.is_some()),
        ],
    );
    let mut group = col().key(format!("dict:{pointer}")).w_full().child(header);
    if !collapsed {
        let mut children = col().w_full();
        for child_setting in &setting.settings {
            let child_pointer = child(pointer, &child_setting.key);
            children = children.child(field(
                s,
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
                children = children.child(field(s, ctx, &name_pointer, name, &raw_setting(name)));
            }
        }
        group = group.child(guide(k, children));
    }
    group
}
