//! Windows YAML policies compiled into SyncML commands or a declared
//! configuration document.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mttx_definitions::{Scope, WindowsFormat};
use mttx_source::{MapEntry, Node, NodeKind};
use sha2::{Digest as _, Sha256};

use super::{
    Invalid, WindowsCommand, WindowsPolicy, child, field, hex, invalid, map_entries, text,
    unknown_keys, uuid,
};
use crate::catalog::Catalog;

const TOP_LEVEL_KEYS: &[&str] = &["scope", "settings", "declared"];

type Written = (String, WindowsFormat, String);

pub(super) fn compile(
    document: &Node,
    catalog: &Catalog,
    id: &str,
) -> Result<WindowsPolicy, Vec<Invalid>> {
    let mut errors = Vec::new();
    let Some(entries) = map_entries(document, "", &mut errors) else {
        return Err(errors);
    };
    unknown_keys(entries, "", TOP_LEVEL_KEYS, &mut errors);

    let scope = match field(entries, "scope") {
        None => Scope::Device,
        Some(entry) => {
            let pointer = child("", "scope");
            match text(&entry.value, &pointer, &mut errors) {
                Some("user") => Scope::User,
                Some("device") => Scope::Device,
                Some(_) => {
                    errors.push(invalid(&pointer, "scope must be `device` or `user`"));
                    Scope::Device
                }
                None => Scope::Device,
            }
        }
    };

    let settings_pointer = child("", "settings");
    let settings: &[MapEntry] = match field(entries, "settings") {
        Some(entry) => {
            map_entries(&entry.value, &settings_pointer, &mut errors).unwrap_or_default()
        }
        None => {
            errors.push(invalid("", "`settings` is required"));
            &[]
        }
    };

    let declared = field(entries, "declared")
        .map(|entry| declared_scenario(&entry.value, &child("", "declared"), &mut errors));

    let mut written: Vec<Written> = Vec::new();
    for entry in settings {
        let pointer = child(&settings_pointer, &entry.key);
        if let Some(message) = path_error(&entry.key) {
            errors.push(invalid(&pointer, message));
            continue;
        }
        let declared_format = catalog
            .windows_setting(&entry.key)
            .and_then(|(_, setting)| setting)
            .and_then(|setting| setting.windows.as_ref())
            .map(|windows| windows.format);
        let format = match declared_format {
            Some(format) => Ok(format),
            None => infer(&entry.value),
        };
        let format = match format {
            Ok(format) => format,
            Err(message) => {
                errors.push(invalid(&pointer, message));
                continue;
            }
        };
        match windows_value(&entry.value, format) {
            Ok(value) => written.push((entry.key.clone(), format, value)),
            Err(message) => errors.push(invalid(&pointer, message)),
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let declared = declared.flatten();
    Ok(match declared {
        Some(scenario) => WindowsPolicy {
            scope,
            commands: Vec::new(),
            declared: Some(declared_configuration(scope, id, &scenario, &written)),
        },
        None => WindowsPolicy {
            scope,
            commands: commands(scope, &written),
            declared: None,
        },
    })
}

fn commands(scope: Scope, written: &[Written]) -> Vec<WindowsCommand> {
    written
        .iter()
        .map(|(path, format, value)| WindowsCommand {
            uri: format!("./{}/Vendor/MSFT/{path}", scope_name(scope)),
            format: *format,
            value: value.clone(),
        })
        .collect()
}

fn declared_scenario(node: &Node, pointer: &str, errors: &mut Vec<Invalid>) -> Option<String> {
    let entries = map_entries(node, pointer, errors)?;
    unknown_keys(entries, pointer, &["scenario"], errors);
    match field(entries, "scenario") {
        Some(entry) => text(&entry.value, &child(pointer, "scenario"), errors).map(str::to_owned),
        None => {
            errors.push(invalid(pointer, "`scenario` is required"));
            None
        }
    }
}

fn infer(node: &Node) -> Result<WindowsFormat, String> {
    match &node.kind {
        NodeKind::Bool(_) => Ok(WindowsFormat::Bool),
        NodeKind::Int(_) => Ok(WindowsFormat::Int),
        NodeKind::Float(_) => Ok(WindowsFormat::Float),
        NodeKind::String(_) => Ok(WindowsFormat::Chr),
        NodeKind::Tagged { tag, .. } => match tag.as_str() {
            "!b64" => Ok(WindowsFormat::B64),
            "!xml" => Ok(WindowsFormat::Xml),
            _ => Err(format!("unknown tag `{tag}`")),
        },
        NodeKind::Null => Err("null values are not allowed".to_owned()),
        NodeKind::Seq(_) | NodeKind::Map(_) => {
            Err("write lists and objects as `!xml` or a string".to_owned())
        }
    }
}

fn windows_value(node: &Node, format: WindowsFormat) -> Result<String, String> {
    let mismatch = || format!("value does not fit the `{}` format", format_name(format));
    match (&node.kind, format) {
        (NodeKind::Null, _) => Err("null values are not allowed".to_owned()),
        (NodeKind::Seq(_) | NodeKind::Map(_), _) => {
            Err("write lists and objects as `!xml` or a string".to_owned())
        }
        (_, WindowsFormat::Null) => Err("this node takes no value".to_owned()),
        (NodeKind::Tagged { tag, value }, _) => tagged(tag, value, format),
        (NodeKind::Bool(value), WindowsFormat::Bool | WindowsFormat::Chr) => Ok(value.to_string()),
        (NodeKind::Int(value), WindowsFormat::Int | WindowsFormat::Chr) => Ok(value.to_string()),
        (NodeKind::Int(value), WindowsFormat::Float) => Ok((*value as f64).to_string()),
        (NodeKind::Float(value), WindowsFormat::Float | WindowsFormat::Chr) => {
            Ok(value.to_string())
        }
        (NodeKind::Float(value), WindowsFormat::Int)
            if value.fract() == 0.0 && value.abs() < 9.0e15 =>
        {
            Ok((*value as i64).to_string())
        }
        (NodeKind::String(value), WindowsFormat::Chr | WindowsFormat::Xml) => Ok(value.clone()),
        (NodeKind::String(value), WindowsFormat::Bool) if value == "true" || value == "false" => {
            Ok(value.clone())
        }
        (NodeKind::String(value), WindowsFormat::Int) => value
            .parse::<i64>()
            .map(|number| number.to_string())
            .map_err(|_| mismatch()),
        (NodeKind::String(value), WindowsFormat::Float) => value
            .parse::<f64>()
            .map(|number| number.to_string())
            .map_err(|_| mismatch()),
        (NodeKind::String(value), WindowsFormat::B64) => {
            base64_text(value).map_err(|()| "value must be base64".to_owned())
        }
        _ => Err(mismatch()),
    }
}

fn tagged(tag: &str, node: &Node, format: WindowsFormat) -> Result<String, String> {
    let Some(string) = node.as_string() else {
        return Err(format!("`{tag}` must be text"));
    };
    match (tag, format) {
        ("!b64", WindowsFormat::B64) => {
            base64_text(string).map_err(|()| "`!b64` must be base64".to_owned())
        }
        ("!xml", WindowsFormat::Xml) => Ok(string.to_owned()),
        ("!b64" | "!xml", _) => Err(format!("`{tag}` needs a `{}` node", format_name(format))),
        _ => Err(format!("unknown tag `{tag}`")),
    }
}

fn base64_text(value: &str) -> Result<String, ()> {
    STANDARD
        .decode(value)
        .map(|_| value.to_owned())
        .map_err(|_| ())
}

fn declared_configuration(scope: Scope, id: &str, scenario: &str, written: &[Written]) -> String {
    let mut groups: Vec<&str> = Vec::new();
    for (path, _, _) in written {
        let (group, _) = split_path(path);
        if !groups.contains(&group) {
            groups.push(group);
        }
    }

    let mut csps = String::new();
    for group in groups {
        csps.push_str(&format!(
            "<CSP name=\"./Vendor/MSFT/{}\">",
            xml_escape(group)
        ));
        for (path, format, value) in written {
            let (member, rest) = split_path(path);
            if member != group {
                continue;
            }
            csps.push_str(&format!(
                "<URI path=\"{}\" type=\"{}\">{}</URI>",
                xml_escape(rest),
                format_name(*format),
                xml_escape(value)
            ));
        }
        csps.push_str("</CSP>");
    }

    let checksum = hex(&Sha256::digest(csps.as_bytes()));
    format!(
        "<DeclaredConfiguration context=\"{}\" schema=\"1.0\" id=\"{}\" osdefinedscenario=\"{}\" checksum=\"{checksum}\">{csps}</DeclaredConfiguration>",
        scope_name(scope),
        uuid(id),
        xml_escape(scenario),
    )
}

fn split_path(path: &str) -> (&str, &str) {
    path.split_once('/').unwrap_or((path, ""))
}

fn scope_name(scope: Scope) -> &'static str {
    match scope {
        Scope::Device => "Device",
        Scope::User => "User",
    }
}

fn format_name(format: WindowsFormat) -> &'static str {
    match format {
        WindowsFormat::Int => "int",
        WindowsFormat::Chr => "chr",
        WindowsFormat::Bool => "bool",
        WindowsFormat::B64 => "b64",
        WindowsFormat::Xml => "xml",
        WindowsFormat::Float => "float",
        WindowsFormat::Null => "null",
    }
}

fn xml_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Why a settings key isn't a CSP path relative to the scope's `Vendor/MSFT` root.
fn path_error(key: &str) -> Option<String> {
    let relative = [
        "./Device/Vendor/MSFT/",
        "./User/Vendor/MSFT/",
        "./Vendor/MSFT/",
        "Vendor/MSFT/",
    ]
    .iter()
    .find_map(|prefix| key.strip_prefix(prefix));
    if let Some(relative) = relative {
        return Some(format!(
            "write the CSP path without the scope prefix, as `{relative}`; `scope` decides between ./Device and ./User"
        ));
    }
    if key.is_empty()
        || key.starts_with('.')
        || key.starts_with('/')
        || key.ends_with('/')
        || key.contains("//")
    {
        return Some(format!(
            "`{key}` isn't a CSP path such as `Policy/Config/DeviceLock/MinDevicePasswordLength`"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::path::Path;

    use super::*;
    use crate::compile_windows;

    const PATHS: [&str; 4] = [
        "Policy/Config/DeviceLock/MinDevicePasswordLength",
        "Policy/Config/DeviceLock/Note",
        "Policy/Config/Browser/AllowCookies",
        "Vendor/Setting",
    ];
    const VALUES: [&str; 6] = ["8", "true", "'text'", "!b64 aGk=", "!xml '<a/>'", "8.5"];

    fn catalog() -> Catalog {
        let source = serde_json::from_value(serde_json::json!({
            "manifest": {"format": 1, "name": "test", "version": "1.0.0"},
            "definitions": [{
                "id": "windows/devicelock",
                "kind": "windows_csp",
                "target": "Policy/Config/DeviceLock",
                "title": "Device lock",
                "settings": [
                    {"key": "MinDevicePasswordLength", "type": "int", "windows": {"format": "int"}},
                    {"key": "Note", "type": "string", "windows": {"format": "chr"}}
                ]
            }]
        }))
        .unwrap();
        Catalog::new([source])
    }

    fn parse(yaml: &str) -> Node {
        let mut diagnostics = Vec::new();
        mttx_source::parse_document(Path::new("policy.yaml"), yaml, &mut diagnostics).unwrap()
    }

    #[tear_pbt::test]
    fn each_setting_becomes_one_command_under_the_scope_root(bytes: Vec<u8>, user: bool) {
        let (scope, root) = if user {
            ("user", "User")
        } else {
            ("device", "Device")
        };
        let mut yaml = format!("scope: {scope}\nsettings:");
        let mut expected = Vec::new();
        for (position, path) in PATHS.iter().enumerate() {
            let byte = bytes.get(position).copied().unwrap_or(0);
            if byte % 2 == 0 {
                continue;
            }
            let value = VALUES[usize::from(byte) % VALUES.len()];
            yaml.push_str(&format!("\n  {path}: {value}"));
            expected.push(format!("./{root}/Vendor/MSFT/{path}"));
        }
        if expected.is_empty() {
            yaml.push_str(" {}");
        }
        let policy = compile_windows(&parse(&yaml), &Catalog::default(), "policy").expect("valid");
        assert!(policy.declared.is_none());
        let uris: Vec<String> = policy
            .commands
            .into_iter()
            .map(|command| command.uri)
            .collect();
        assert_eq!(uris, expected);
    }

    #[test]
    fn a_full_uri_key_is_invalid_and_names_the_relative_path() {
        let errors = compile_windows(
            &parse("settings:\n  ./Device/Vendor/MSFT/Policy/Config/DeviceLock/MinDevicePasswordLength: 8\n"),
            &Catalog::default(),
            "policy",
        )
        .expect_err("a full URI isn't a CSP path");
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0]
                .message
                .contains("`Policy/Config/DeviceLock/MinDevicePasswordLength`")
        );
    }

    #[test]
    fn a_chr_setting_takes_an_integer_written_value_as_text() {
        let policy = compile_windows(
            &parse("settings:\n  Policy/Config/DeviceLock/Note: 8\n"),
            &catalog(),
            "policy",
        )
        .expect("valid");
        assert_eq!(
            policy.commands,
            vec![WindowsCommand {
                uri: "./Device/Vendor/MSFT/Policy/Config/DeviceLock/Note".to_owned(),
                format: WindowsFormat::Chr,
                value: "8".to_owned(),
            }]
        );
    }

    #[test]
    fn declared_configuration_names_the_scenario_and_groups_csp_nodes() {
        let policy = compile_windows(
            &parse(
                "declared:\n  scenario: MSFTVPN\nsettings:\n  Policy/Config/DeviceLock/MinDevicePasswordLength: 8\n  Policy/Config/DeviceLock/Note: a&b\n  Vendor/Setting: true\n",
            ),
            &catalog(),
            "policy",
        )
        .expect("valid");
        assert!(policy.commands.is_empty());
        let declared = policy.declared.expect("declared");
        assert!(declared.contains("osdefinedscenario=\"MSFTVPN\""));
        assert!(declared.contains("<CSP name=\"./Vendor/MSFT/Policy\">"));
        assert!(declared.contains("<CSP name=\"./Vendor/MSFT/Vendor\">"));
        assert!(
            declared.contains("<URI path=\"Config/DeviceLock/Note\" type=\"chr\">a&amp;b</URI>")
        );
    }
}
