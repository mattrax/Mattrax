//! The form model: one section per payload or definition a document uses.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use mttx_definitions::{Definition, DefinitionKind, Setting, ValueType};
use mttx_policy::{Catalog, DocumentKind};
use serde_json::{Map, Value};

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
    let definition = DEFINITION.get_or_init(|| {
        let mut definition = mttx_config_schema::config_definition();
        humanize_settings(&mut definition.settings);
        if let Some(policies) = setting_mut(&mut definition.settings, "policies") {
            policies.required = true;
        }
        if let Some(definitions) = setting_mut(&mut definition.settings, "definitions") {
            definitions.required = true;
        }
        if let Some(tenant) = setting_mut(&mut definition.settings, "tenant") {
            for key in ["icon", "providers", "access", "apple", "android"] {
                if let Some(setting) = setting_mut(&mut tenant.settings, key) {
                    setting.required = true;
                }
            }
            if let Some(roles) = setting_mut(&mut tenant.settings, "roles") {
                roles.title = Some("Custom roles".to_owned());
            }
        }
        definition
    });
    let mut definitions = definition.settings.clone();
    let policies = take_setting(&mut definitions, "policies");
    let definition_rows = take_setting(&mut definitions, "definitions");
    let mut tenant = take_setting(&mut definitions, "tenant");
    let tenant_json = json.get("tenant");
    let mut sections = Vec::new();
    if let Some(tenant) = &mut tenant {
        let mut tenant_settings = std::mem::take(&mut tenant.settings);
        let sso: Vec<Setting> = ["providers", "roles", "access"]
            .into_iter()
            .filter_map(|key| take_setting(&mut tenant_settings, key))
            .collect();
        let apple = take_setting(&mut tenant_settings, "apple")
            .into_iter()
            .collect::<Vec<_>>();
        let android = take_setting(&mut tenant_settings, "android")
            .into_iter()
            .collect::<Vec<_>>();
        let known: Vec<String> = tenant_settings
            .iter()
            .chain(sso.iter())
            .chain(apple.iter())
            .chain(android.iter())
            .map(|setting| setting.key.clone())
            .collect();
        let raw = object_keys(
            tenant_json,
            &known.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        sections.push(config_section(
            "Tenant",
            "tenant",
            "/tenant",
            tenant_settings,
            raw,
            definition,
        ));
        if !sso.is_empty() {
            sections.push(config_section(
                "Sign-in & access",
                "SSO",
                "/tenant",
                sso,
                Vec::new(),
                definition,
            ));
        }
        if !apple.is_empty() {
            sections.push(config_section(
                "Apple management",
                "tenant.apple",
                "/tenant",
                apple,
                Vec::new(),
                definition,
            ));
        }
        if !android.is_empty() {
            sections.push(config_section(
                "Android management",
                "tenant.android",
                "/tenant",
                android,
                Vec::new(),
                definition,
            ));
        }
    }
    if let Some(policies) = policies {
        sections.push(config_section(
            "Policies",
            "policies",
            "",
            vec![policies],
            Vec::new(),
            definition,
        ));
    }
    if let Some(definition_rows) = definition_rows {
        sections.push(config_section(
            "Definitions",
            "definitions",
            "",
            vec![definition_rows],
            Vec::new(),
            definition,
        ));
    }
    let raw = unmatched(object_keys(Some(json), &[]), &definition.settings);
    if !raw.is_empty() || sections.is_empty() {
        sections.push(config_section(
            "Other settings",
            "mattrax.yaml",
            "",
            definitions,
            raw,
            definition,
        ));
    }
    sections
}

fn config_section(
    title: &str,
    subtitle: &str,
    base: &str,
    rows: Vec<Setting>,
    raw: Vec<String>,
    definition: &Definition,
) -> Section {
    Section {
        title: title.to_owned(),
        subtitle: subtitle.to_owned(),
        base: base.to_owned(),
        remove: None,
        rows,
        raw,
        definition: Some(definition.clone()),
    }
}

fn setting_mut<'a>(settings: &'a mut [Setting], key: &str) -> Option<&'a mut Setting> {
    settings.iter_mut().find(|setting| setting.key == key)
}

fn take_setting(settings: &mut Vec<Setting>, key: &str) -> Option<Setting> {
    settings
        .iter()
        .position(|setting| setting.key == key)
        .map(|index| settings.remove(index))
}

fn humanize_settings(settings: &mut [Setting]) {
    for setting in settings {
        if setting.title.is_none() && !setting.key.is_empty() {
            setting.title = Some(humanize_key(&setting.key));
        }
        humanize_settings(&mut setting.settings);
        if let Some(items) = setting.items.as_mut() {
            humanize_settings(std::slice::from_mut(items.as_mut()));
        }
    }
}

fn humanize_key(key: &str) -> String {
    match key {
        "id" => return "ID".to_owned(),
        "url" => return "URL".to_owned(),
        "oidc" => return "OIDC".to_owned(),
        "saml" => return "SAML".to_owned(),
        "providers" => return "Identity providers".to_owned(),
        "roles" => return "Roles".to_owned(),
        "access" => return "Access rules".to_owned(),
        "apple" => return "Apple device management".to_owned(),
        "android" => return "Android device management".to_owned(),
        "management_host" => return "Management host".to_owned(),
        "max_devices" => return "Maximum devices".to_owned(),
        "client_id" => return "Client ID".to_owned(),
        "client_secret" => return "Client secret".to_owned(),
        "metadata_url" => return "Metadata URL".to_owned(),
        "subject" => return "Subject".to_owned(),
        "email" => return "Email".to_owned(),
        "email_domain" => return "Email domain".to_owned(),
        "claims" => return "Claims".to_owned(),
        _ => {}
    }
    let mut out = String::new();
    for (index, part) in key.split('_').enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.extend(chars);
        }
    }
    out
}

pub fn item_label(label: &str, index: usize, value: Option<&Value>) -> String {
    if let Some(Value::Object(map)) = value {
        if let Some(path) = map
            .get("path")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
        {
            return path.to_owned();
        }
        for key in ["github", "git", "name", "id"] {
            if let Some(value) = map
                .get(key)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
            {
                return value.to_owned();
            }
        }
        let provider = map.get("provider").and_then(Value::as_str);
        let who = ["email", "email_domain", "subject", "role"]
            .into_iter()
            .find_map(|key| {
                map.get(key)
                    .and_then(Value::as_str)
                    .filter(|v| !v.is_empty())
            });
        if let Some(provider) = provider {
            return match who {
                Some(who) => format!("{provider} · {who}"),
                None => provider.to_owned(),
            };
        }
    }
    format!("{label} {}", index + 1)
}

pub fn is_asset_setting(setting: &Setting) -> bool {
    setting.settings.iter().any(|child| {
        child.key == "$file" && child.settings.iter().any(|field| field.key == "sha256")
    })
}

pub fn file_ref_path(value: &Value) -> Option<&str> {
    let map = value.as_object()?;
    (map.len() == 1)
        .then(|| map.get("$file").and_then(Value::as_str))
        .flatten()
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

pub fn items(value: Option<&Value>) -> &[Value] {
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

pub fn placeholder(setting: &Setting) -> String {
    match (setting.value_type, setting.min, setting.max) {
        (ValueType::Int | ValueType::Real, Some(min), Some(max)) => format!("{min} to {max}"),
        (ValueType::Int, _, _) => "Whole number".to_owned(),
        (ValueType::Real, _, _) => "Number".to_owned(),
        _ => String::new(),
    }
}
