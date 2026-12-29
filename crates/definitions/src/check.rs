//! Structural checks on definitions that serde can't express.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::model::{
    AndroidSupport, AppleSupport, Availability, Definition, DefinitionKind, FORMAT, Manifest,
    Setting, ValueType, WindowsFormat, WindowsNode, WindowsSupport,
};

/// A problem with a definition source, located by JSON pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// Stable machine-readable code, such as `duplicate-id`.
    pub code: &'static str,
    /// JSON pointer into the definition (or manifest) the problem is about.
    pub pointer: String,
    pub message: String,
}

/// Checks one definition on its own.
pub fn check_definition(definition: &Definition) -> Vec<Problem> {
    let mut problems = Vec::new();
    check_id(&definition.id, &mut problems);
    check_non_empty(
        &definition.target,
        Pointer::name("target"),
        "target",
        &mut problems,
    );
    check_non_empty(
        &definition.title,
        Pointer::name("title"),
        "title",
        &mut problems,
    );
    check_availability(
        &definition.availability,
        definition.kind,
        Pointer::name("availability"),
        &mut problems,
    );

    if definition.kind == DefinitionKind::WindowsCsp {
        let settings = Pointer::name("settings");
        for (index, setting) in definition.settings.iter().enumerate() {
            if setting.windows.is_none() {
                problems.push(problem(
                    "definition-missing-windows",
                    settings.child(Segment::Index(index)),
                    format!(
                        "setting `{}` needs `windows` details, as every setting of a Windows CSP definition does",
                        setting.key
                    ),
                ));
            }
        }
    }

    let context = Context {
        kind: definition.kind,
        platforms: platform_names(&definition.availability),
    };
    check_settings(
        &definition.settings,
        Pointer::name("settings"),
        &context,
        &mut problems,
    );
    problems
}

/// Checks the manifest and everything that spans definitions, such as
/// duplicate ids. Returns each problem with the index of the definition it is
/// about, or `None` for the manifest.
pub fn check_source(
    manifest: &Manifest,
    definitions: &[Definition],
) -> Vec<(Option<usize>, Problem)> {
    let mut problems: Vec<(Option<usize>, Problem)> = check_manifest(manifest)
        .into_iter()
        .map(|problem| (None, problem))
        .collect();

    let mut seen = BTreeSet::new();
    for (index, definition) in definitions.iter().enumerate() {
        if !seen.insert(definition.id.as_str()) {
            problems.push((
                Some(index),
                problem(
                    "definition-duplicate-id",
                    Pointer::name("id"),
                    format!("another definition already uses the id `{}`", definition.id),
                ),
            ));
        }
    }
    problems
}

struct Context {
    kind: DefinitionKind,
    /// Platforms the definition lists. Empty means no restriction is known.
    platforms: Vec<&'static str>,
}

#[derive(Clone, Copy)]
struct Pointer<'a> {
    parent: Option<&'a Pointer<'a>>,
    segment: Segment,
}

#[derive(Clone, Copy)]
enum Segment {
    Name(&'static str),
    Index(usize),
}

impl Pointer<'_> {
    fn name(name: &'static str) -> Self {
        Self {
            parent: None,
            segment: Segment::Name(name),
        }
    }

    fn child(&self, segment: Segment) -> Pointer<'_> {
        Pointer {
            parent: Some(self),
            segment,
        }
    }

    fn render(&self) -> String {
        let mut text = String::new();
        self.write_to(&mut text);
        text
    }

    fn write_to(&self, text: &mut String) {
        if let Some(parent) = self.parent {
            parent.write_to(text);
        }
        text.push('/');
        match self.segment {
            Segment::Name(name) => text.push_str(name),
            Segment::Index(index) => text.push_str(&index.to_string()),
        }
    }
}

fn problem(code: &'static str, pointer: Pointer<'_>, message: impl Into<String>) -> Problem {
    Problem {
        code,
        pointer: pointer.render(),
        message: message.into(),
    }
}

fn check_manifest(manifest: &Manifest) -> Vec<Problem> {
    let mut problems = Vec::new();

    match manifest.format {
        0 => problems.push(problem(
            "definition-unsupported-format",
            Pointer::name("format"),
            "`format` must be a number starting at 1, not 0",
        )),
        format if format > FORMAT => problems.push(problem(
            "definition-unsupported-format",
            Pointer::name("format"),
            format!(
                "this source uses format {format}, newer than the format {FORMAT} this mttx reads; use a newer mttx"
            ),
        )),
        format if format < FORMAT => problems.push(problem(
            "definition-unsupported-format",
            Pointer::name("format"),
            format!("this source uses format {format}, which this mttx no longer reads"),
        )),
        _ => {}
    }

    check_non_empty(&manifest.name, Pointer::name("name"), "name", &mut problems);

    if !is_semver(&manifest.version) {
        problems.push(problem(
            "definition-invalid-version",
            Pointer::name("version"),
            format!(
                "`version` must be a semantic version such as `1.4.2`, not `{}`",
                manifest.version
            ),
        ));
    }

    problems
}

fn check_id(id: &str, problems: &mut Vec<Problem>) {
    let valid = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
        && !id.starts_with('/')
        && !id.ends_with('/')
        && !id.contains("//");
    if !valid {
        problems.push(problem(
            "definition-invalid-id",
            Pointer::name("id"),
            format!(
                "id `{id}` must use only letters, digits, `.`, `_`, `-` and `/`, without a leading or trailing `/` or a `//`"
            ),
        ));
    }
}

fn check_non_empty(value: &str, pointer: Pointer, field: &str, problems: &mut Vec<Problem>) {
    if value.trim().is_empty() {
        problems.push(problem(
            "definition-empty-field",
            pointer,
            format!("`{field}` must not be empty"),
        ));
    }
}

fn is_semver(text: &str) -> bool {
    let (rest, build) = match text.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (text, None),
    };
    if build.is_some_and(|build| !identifiers_valid(build, false)) {
        return false;
    }
    let (core, prerelease) = match rest.split_once('-') {
        Some((core, prerelease)) => (core, Some(prerelease)),
        None => (rest, None),
    };
    if prerelease.is_some_and(|prerelease| !identifiers_valid(prerelease, true)) {
        return false;
    }
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| is_numeric(part) && !has_leading_zero(part))
}

fn identifiers_valid(text: &str, numeric_strict: bool) -> bool {
    text.split('.').all(|identifier| {
        !identifier.is_empty()
            && identifier
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !(numeric_strict && is_numeric(identifier) && has_leading_zero(identifier))
    })
}

fn is_numeric(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn has_leading_zero(text: &str) -> bool {
    text.len() > 1 && text.starts_with('0')
}

fn check_availability(
    availability: &Availability,
    kind: DefinitionKind,
    pointer: Pointer,
    problems: &mut Vec<Problem>,
) {
    let apple = [
        ("ios", availability.ios.as_ref()),
        ("ipados", availability.ipados.as_ref()),
        ("macos", availability.macos.as_ref()),
        ("tvos", availability.tvos.as_ref()),
        ("visionos", availability.visionos.as_ref()),
        ("watchos", availability.watchos.as_ref()),
    ];
    for (platform, support) in apple {
        let Some(support) = support else {
            continue;
        };
        let pointer = pointer.child(Segment::Name(platform));
        check_platform(platform, kind, pointer, problems);
        if !support.supported
            && **support
                != (AppleSupport {
                    supported: false,
                    ..AppleSupport::default()
                })
        {
            push_unsupported(pointer, platform, problems);
        }
        let versions = parse_versions(
            [
                ("introduced", support.introduced.as_deref()),
                ("deprecated", support.deprecated.as_deref()),
                ("removed", support.removed.as_deref()),
            ],
            pointer,
            problems,
        );
        check_order(versions, pointer, problems);
    }

    if let Some(support) = &availability.windows {
        let pointer = pointer.child(Segment::Name("windows"));
        check_platform("windows", kind, pointer, problems);
        if !support.supported
            && **support
                != (WindowsSupport {
                    supported: false,
                    ..WindowsSupport::default()
                })
        {
            push_unsupported(pointer, "windows", problems);
        }
        let versions = parse_versions(
            [
                ("introduced", support.introduced.as_deref()),
                ("deprecated", support.deprecated.as_deref()),
                ("removed", support.removed.as_deref()),
            ],
            pointer,
            problems,
        );
        check_order(versions, pointer, problems);
    }

    if let Some(support) = &availability.android {
        let pointer = pointer.child(Segment::Name("android"));
        check_platform("android", kind, pointer, problems);
        if !support.supported
            && **support
                != (AndroidSupport {
                    supported: false,
                    ..AndroidSupport::default()
                })
        {
            push_unsupported(pointer, "android", problems);
        }
        let versions = [support.introduced, support.deprecated, support.removed]
            .map(|version| version.map(|version| [u64::from(version), 0, 0, 0]));
        check_order(versions, pointer, problems);
    }
}

fn check_platform(
    platform: &str,
    kind: DefinitionKind,
    pointer: Pointer,
    problems: &mut Vec<Problem>,
) {
    if !allowed_platforms(kind).contains(&platform) {
        problems.push(problem(
            "definition-availability-platform",
            pointer,
            format!(
                "`{platform}` availability doesn't apply to `{}` definitions",
                kind_name(kind)
            ),
        ));
    }
}

fn push_unsupported(pointer: Pointer, platform: &str, problems: &mut Vec<Problem>) {
    problems.push(problem(
        "definition-unsupported-with-details",
        pointer,
        format!("`supported: false` on `{platform}` can't be combined with other details"),
    ));
}

fn allowed_platforms(kind: DefinitionKind) -> &'static [&'static str] {
    match kind {
        DefinitionKind::ApplePayload | DefinitionKind::AppleDeclaration => {
            &["ios", "ipados", "macos", "tvos", "visionos", "watchos"]
        }
        DefinitionKind::WindowsCsp => &["windows"],
        DefinitionKind::AndroidSetting | DefinitionKind::AndroidAppConfig => &["android"],
        DefinitionKind::MattraxConfig => &[],
    }
}

fn platform_names(availability: &Availability) -> Vec<&'static str> {
    [
        ("ios", availability.ios.is_some()),
        ("ipados", availability.ipados.is_some()),
        ("macos", availability.macos.is_some()),
        ("tvos", availability.tvos.is_some()),
        ("visionos", availability.visionos.is_some()),
        ("watchos", availability.watchos.is_some()),
        ("windows", availability.windows.is_some()),
        ("android", availability.android.is_some()),
    ]
    .into_iter()
    .filter(|(_, listed)| *listed)
    .map(|(platform, _)| platform)
    .collect()
}

/// A dotted version as four numbers, missing parts counting as zero.
type Version = [u64; 4];

fn parse_version(text: &str) -> Option<Version> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() > 4 || !parts.iter().all(|part| is_numeric(part)) {
        return None;
    }
    let mut version = [0; 4];
    for (slot, part) in version.iter_mut().zip(parts) {
        *slot = part.parse().ok()?;
    }
    Some(version)
}

fn parse_versions(
    fields: [(&'static str, Option<&str>); 3],
    pointer: Pointer,
    problems: &mut Vec<Problem>,
) -> [Option<Version>; 3] {
    let mut versions = [None; 3];
    for (slot, (field, text)) in versions.iter_mut().zip(fields) {
        let Some(text) = text else {
            continue;
        };
        match parse_version(text) {
            Some(version) => *slot = Some(version),
            None => problems.push(problem(
                "definition-invalid-version",
                pointer.child(Segment::Name(field)),
                format!("`{field}` must be dot-separated numbers such as `17.4`, not `{text}`"),
            )),
        }
    }
    versions
}

fn check_order(versions: [Option<Version>; 3], pointer: Pointer, problems: &mut Vec<Problem>) {
    let [introduced, deprecated, removed] = versions;
    if before(deprecated, introduced) {
        problems.push(problem(
            "definition-version-order",
            pointer.child(Segment::Name("deprecated")),
            "`deprecated` can't be before `introduced`",
        ));
    }
    if before(removed, deprecated) || before(removed, introduced) {
        problems.push(problem(
            "definition-version-order",
            pointer.child(Segment::Name("removed")),
            "`removed` can't be before `introduced` or `deprecated`",
        ));
    }
}

fn before(later: Option<Version>, earlier: Option<Version>) -> bool {
    matches!((later, earlier), (Some(later), Some(earlier)) if later < earlier)
}

fn check_settings(
    settings: &[Setting],
    pointer: Pointer,
    context: &Context,
    problems: &mut Vec<Problem>,
) {
    let mut keys = BTreeSet::new();
    for (index, setting) in settings.iter().enumerate() {
        let pointer = pointer.child(Segment::Index(index));
        if !setting.key.is_empty() && !keys.insert(setting.key.as_str()) {
            problems.push(problem(
                "definition-duplicate-key",
                pointer.child(Segment::Name("key")),
                format!(
                    "key `{}` is already used by another setting in this list",
                    setting.key
                ),
            ));
        }
        check_setting(setting, pointer, false, context, problems);
    }
}

fn check_setting(
    setting: &Setting,
    pointer: Pointer,
    in_items: bool,
    context: &Context,
    problems: &mut Vec<Problem>,
) {
    if in_items {
        if !setting.key.is_empty() {
            problems.push(problem(
                "definition-unexpected-key",
                pointer.child(Segment::Name("key")),
                "array items don't have a `key`",
            ));
        }
    } else if setting.key.is_empty() {
        problems.push(problem(
            "definition-missing-key",
            pointer,
            "setting needs a `key`",
        ));
    }

    check_constraints(setting, pointer, problems);
    check_values(setting, pointer, problems);
    check_default(setting, pointer, problems);

    if !setting.availability.is_empty() {
        let availability_pointer = pointer.child(Segment::Name("availability"));
        check_availability(
            &setting.availability,
            context.kind,
            availability_pointer,
            problems,
        );
        if !context.platforms.is_empty() {
            for platform in platform_names(&setting.availability) {
                if !context.platforms.contains(&platform) {
                    problems.push(problem(
                        "definition-availability-platform",
                        availability_pointer.child(Segment::Name(platform)),
                        format!(
                            "`{platform}` isn't listed on the definition's availability, so this setting can't apply there"
                        ),
                    ));
                }
            }
        }
    }

    if let Some(windows) = &setting.windows {
        if context.kind == DefinitionKind::WindowsCsp {
            check_windows_format(setting, windows, pointer, problems);
        } else {
            problems.push(problem(
                "definition-unexpected-windows",
                pointer.child(Segment::Name("windows")),
                "`windows` details only apply to `windows_csp` definitions",
            ));
        }
    }

    check_settings(
        &setting.settings,
        pointer.child(Segment::Name("settings")),
        context,
        problems,
    );
    if let Some(items) = &setting.items {
        check_setting(
            items,
            pointer.child(Segment::Name("items")),
            true,
            context,
            problems,
        );
    }
}

fn check_constraints(setting: &Setting, pointer: Pointer, problems: &mut Vec<Problem>) {
    let value_type = setting.value_type;
    let applicable = [
        (
            "min",
            setting.min.is_some(),
            &[ValueType::Int, ValueType::Real][..],
        ),
        (
            "max",
            setting.max.is_some(),
            &[ValueType::Int, ValueType::Real][..],
        ),
        (
            "min_length",
            setting.min_length.is_some(),
            &[ValueType::String, ValueType::Data, ValueType::Array][..],
        ),
        (
            "max_length",
            setting.max_length.is_some(),
            &[ValueType::String, ValueType::Data, ValueType::Array][..],
        ),
        (
            "pattern",
            setting.pattern.is_some(),
            &[ValueType::String][..],
        ),
        (
            "values",
            !setting.values.is_empty(),
            &[ValueType::Int, ValueType::Real, ValueType::String][..],
        ),
        ("items", setting.items.is_some(), &[ValueType::Array][..]),
        (
            "settings",
            !setting.settings.is_empty(),
            &[ValueType::Dict][..],
        ),
    ];
    for (field, present, types) in applicable {
        if present && !types.contains(&value_type) {
            problems.push(problem(
                "definition-constraint-type",
                pointer.child(Segment::Name(field)),
                format!(
                    "`{field}` only applies to {} settings, not `{}`",
                    join_types(types),
                    type_name(value_type)
                ),
            ));
        }
    }

    if value_type == ValueType::Array && setting.items.is_none() {
        problems.push(problem(
            "definition-missing-items",
            pointer,
            "`array` settings need `items` describing each element",
        ));
    }

    if let Some((min, max)) = setting.min.zip(setting.max).filter(|(min, max)| min > max) {
        problems.push(problem(
            "definition-invalid-range",
            pointer.child(Segment::Name("max")),
            format!("`min` ({min}) is larger than `max` ({max})"),
        ));
    }

    if let Some((min, max)) = setting
        .min_length
        .zip(setting.max_length)
        .filter(|(min, max)| min > max)
    {
        problems.push(problem(
            "definition-invalid-range",
            pointer.child(Segment::Name("max_length")),
            format!("`min_length` ({min}) is larger than `max_length` ({max})"),
        ));
    }

    if value_type == ValueType::Int {
        for (field, bound) in [("min", setting.min), ("max", setting.max)] {
            if let Some(bound) = bound.filter(|bound| bound.fract() != 0.0) {
                problems.push(problem(
                    "definition-invalid-range",
                    pointer.child(Segment::Name(field)),
                    format!("`{field}` of an `int` setting must be a whole number, not {bound}"),
                ));
            }
        }
    }

    if let Some(Err(_)) = setting.pattern.as_deref().map(regex::Regex::new) {
        problems.push(problem(
            "definition-invalid-pattern",
            pointer.child(Segment::Name("pattern")),
            "`pattern` isn't a valid regular expression",
        ));
    }
}

fn check_values(setting: &Setting, pointer: Pointer, problems: &mut Vec<Problem>) {
    for (index, choice) in setting.values.iter().enumerate() {
        let values = pointer.child(Segment::Name("values"));
        let item = values.child(Segment::Index(index));
        let value_pointer = item.child(Segment::Name("value"));
        if let Some(message) = value_error(setting, &choice.value) {
            problems.push(problem("definition-invalid-value", value_pointer, message));
        }
        if setting.values[..index]
            .iter()
            .any(|earlier| same_value(&earlier.value, &choice.value))
        {
            problems.push(problem(
                "definition-duplicate-value",
                value_pointer,
                format!("`{}` is listed more than once in `values`", choice.value),
            ));
        }
    }
}

fn check_default(setting: &Setting, pointer: Pointer, problems: &mut Vec<Problem>) {
    let Some(value) = &setting.default else {
        return;
    };
    let pointer = pointer.child(Segment::Name("default"));
    if let Some(message) = value_error(setting, value) {
        problems.push(problem("definition-invalid-default", pointer, message));
    } else if !setting.values.is_empty()
        && !setting
            .values
            .iter()
            .any(|choice| same_value(&choice.value, value))
    {
        problems.push(problem(
            "definition-invalid-default",
            pointer,
            "`default` must be one of `values`",
        ));
    }
}

fn check_windows_format(
    setting: &Setting,
    windows: &WindowsNode,
    pointer: Pointer,
    problems: &mut Vec<Problem>,
) {
    let formats = windows_formats(setting.value_type);
    if !formats.contains(&windows.format) {
        let expected = formats
            .iter()
            .map(|format| format!("`{}`", format_name(*format)))
            .collect::<Vec<_>>()
            .join(" or ");
        problems.push(problem(
            "definition-windows-format",
            pointer
                .child(Segment::Name("windows"))
                .child(Segment::Name("format")),
            format!(
                "`{}` format doesn't fit `{}` settings; use {expected}",
                format_name(windows.format),
                type_name(setting.value_type)
            ),
        ));
    }
}

fn windows_formats(value_type: ValueType) -> &'static [WindowsFormat] {
    match value_type {
        ValueType::Int => &[WindowsFormat::Int],
        ValueType::Bool => &[WindowsFormat::Bool],
        ValueType::Real => &[WindowsFormat::Float],
        ValueType::String => &[WindowsFormat::Chr, WindowsFormat::Xml],
        ValueType::Date => &[WindowsFormat::Chr],
        ValueType::Data => &[WindowsFormat::B64],
        ValueType::Array | ValueType::Dict => &[WindowsFormat::Chr, WindowsFormat::Xml],
        ValueType::Any => &[WindowsFormat::Null],
    }
}

/// Describes why `value` doesn't fit `setting`'s type and constraints, or
/// `None` when it fits.
pub(crate) fn value_error(setting: &Setting, value: &Value) -> Option<String> {
    match setting.value_type {
        ValueType::Any => None,
        ValueType::Bool => {
            (!value.is_boolean()).then(|| format!("expected a boolean, found {}", describe(value)))
        }
        ValueType::Int => {
            if !(value.is_i64() || value.is_u64()) {
                return Some(format!(
                    "expected a whole number, found {}",
                    describe(value)
                ));
            }
            numeric_error(setting, value)
        }
        ValueType::Real => {
            if !value.is_number() {
                return Some(format!("expected a number, found {}", describe(value)));
            }
            numeric_error(setting, value)
        }
        ValueType::String | ValueType::Date | ValueType::Data => {
            let Some(text) = value.as_str() else {
                return Some(format!("expected a string, found {}", describe(value)));
            };
            length_error(setting, text.chars().count() as u64)
                .or_else(|| pattern_error(setting, text))
        }
        ValueType::Array => {
            let Some(items) = value.as_array() else {
                return Some(format!("expected a list, found {}", describe(value)));
            };
            if let Some(message) = length_error(setting, items.len() as u64) {
                return Some(message);
            }
            let item_setting = setting.items.as_deref()?;
            items.iter().enumerate().find_map(|(index, item)| {
                value_error(item_setting, item).map(|message| format!("item {index} {message}"))
            })
        }
        ValueType::Dict => {
            let Some(object) = value.as_object() else {
                return Some(format!("expected an object, found {}", describe(value)));
            };
            setting.settings.iter().find_map(|child| {
                let child_value = object.get(&child.key)?;
                value_error(child, child_value)
                    .map(|message| format!("key `{}` {message}", child.key))
            })
        }
    }
}

fn numeric_error(setting: &Setting, value: &Value) -> Option<String> {
    let number = value.as_f64()?;
    if let Some(min) = setting.min.filter(|min| number < *min) {
        return Some(format!("is below `min` ({min})"));
    }
    if let Some(max) = setting.max.filter(|max| number > *max) {
        return Some(format!("is above `max` ({max})"));
    }
    None
}

fn length_error(setting: &Setting, length: u64) -> Option<String> {
    if let Some(min) = setting.min_length.filter(|min| length < *min) {
        return Some(format!("is shorter than `min_length` ({min})"));
    }
    if let Some(max) = setting.max_length.filter(|max| length > *max) {
        return Some(format!("is longer than `max_length` ({max})"));
    }
    None
}

fn pattern_error(setting: &Setting, text: &str) -> Option<String> {
    let pattern = setting.pattern.as_deref()?;
    let regex = regex::Regex::new(pattern).ok()?;
    (!regex.is_match(text)).then(|| format!("doesn't match `pattern` {pattern}"))
}

pub(crate) fn same_value(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

fn join_types(types: &[ValueType]) -> String {
    let names: Vec<String> = types
        .iter()
        .map(|value_type| format!("`{}`", type_name(*value_type)))
        .collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn kind_name(kind: DefinitionKind) -> &'static str {
    match kind {
        DefinitionKind::ApplePayload => "apple_payload",
        DefinitionKind::AppleDeclaration => "apple_declaration",
        DefinitionKind::WindowsCsp => "windows_csp",
        DefinitionKind::AndroidSetting => "android_setting",
        DefinitionKind::AndroidAppConfig => "android_app_config",
        DefinitionKind::MattraxConfig => "mattrax_config",
    }
}

fn type_name(value_type: ValueType) -> &'static str {
    match value_type {
        ValueType::Bool => "bool",
        ValueType::Int => "int",
        ValueType::Real => "real",
        ValueType::String => "string",
        ValueType::Data => "data",
        ValueType::Date => "date",
        ValueType::Array => "array",
        ValueType::Dict => "dict",
        ValueType::Any => "any",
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::check_definition;
    use crate::model::{
        AppleSupport, Availability, Definition, DefinitionKind, Setting, ValueType,
    };

    fn setting(key: &str, value_type: ValueType) -> Setting {
        Setting {
            key: key.to_owned(),
            value_type,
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
            availability: Availability::default(),
        }
    }

    fn definition(
        kind: DefinitionKind,
        availability: Availability,
        settings: Vec<Setting>,
    ) -> Definition {
        Definition {
            id: "test/definition".to_owned(),
            kind,
            target: "com.example.target".to_owned(),
            title: "Test".to_owned(),
            description: None,
            documentation: None,
            availability,
            settings,
        }
    }

    #[tear_pbt::test]
    fn default_within_bounds_is_accepted(bytes: Vec<u8>) {
        if bytes.len() < 3 {
            return;
        }
        let offset = u16::from(bytes[2]) % (u16::from(bytes[1]) + 1);
        let mut int = setting("count", ValueType::Int);
        int.min = Some(f64::from(bytes[0]));
        int.max = Some(f64::from(bytes[0]) + f64::from(bytes[1]));
        int.default = Some(json!(i64::from(bytes[0]) + i64::from(offset)));
        let problems = check_definition(&definition(
            DefinitionKind::MattraxConfig,
            Availability::default(),
            vec![int],
        ));
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[tear_pbt::test]
    fn removal_is_never_before_introduction(bytes: Vec<u8>) {
        if bytes.len() < 3 {
            return;
        }
        let support = AppleSupport {
            supported: true,
            introduced: Some(format!("{}.{}", bytes[0], bytes[1])),
            removed: Some(format!(
                "{}.{}",
                bytes[0],
                u16::from(bytes[1]) + u16::from(bytes[2])
            )),
            ..Default::default()
        };
        let availability = Availability {
            ios: Some(Box::new(support)),
            ..Default::default()
        };
        let problems = check_definition(&definition(
            DefinitionKind::ApplePayload,
            availability,
            Vec::new(),
        ));
        assert!(
            !problems
                .iter()
                .any(|problem| problem.code == "definition-version-order"
                    || problem.code == "definition-invalid-version"),
            "{problems:?}"
        );
    }
}
