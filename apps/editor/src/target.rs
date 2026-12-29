//! The target a policy is linted for: the devices it is meant to reach.

use apple_dm_policy::VersionConstraint;
use mttx_definitions::Scope;
use mttx_policy::{DocumentKind, Platform, Target};
use rune::TextEdit;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VersionMode {
    #[default]
    Any,
    Exact,
    AtLeast,
    Newer,
    AtMost,
    Older,
    Between,
    Custom,
}

impl VersionMode {
    pub const ALL: &'static [VersionMode] = &[
        VersionMode::Any,
        VersionMode::Exact,
        VersionMode::AtLeast,
        VersionMode::Newer,
        VersionMode::AtMost,
        VersionMode::Older,
        VersionMode::Between,
        VersionMode::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            VersionMode::Any => "Any version",
            VersionMode::Exact => "Exactly",
            VersionMode::AtLeast => "At least",
            VersionMode::Newer => "Newer than",
            VersionMode::AtMost => "At most",
            VersionMode::Older => "Older than",
            VersionMode::Between => "Between",
            VersionMode::Custom => "Custom rule",
        }
    }

    pub fn from_label(label: &str) -> Option<VersionMode> {
        Self::ALL.iter().copied().find(|mode| mode.label() == label)
    }
}

#[derive(Clone)]
pub struct VersionRangeForm {
    pub mode: VersionMode,
    pub min: TextEdit,
    pub max: TextEdit,
    pub raw: TextEdit,
}

impl Default for VersionRangeForm {
    fn default() -> Self {
        Self {
            mode: VersionMode::Any,
            min: TextEdit::new(""),
            max: TextEdit::new(""),
            raw: TextEdit::new(""),
        }
    }
}

impl VersionRangeForm {
    pub fn from_constraint(text: &str) -> Self {
        let mut form = VersionRangeForm::default();
        let text = text.trim();
        if text.is_empty() {
            return form;
        }
        let Ok(constraint) = VersionConstraint::parse(text) else {
            form.mode = VersionMode::Custom;
            form.raw = TextEdit::new(text.to_owned());
            return form;
        };
        let normalized = constraint.to_string();
        let clauses: Vec<&str> = normalized.split(", ").collect();
        if clauses.len() == 1 {
            let clause = clauses[0];
            let parsed = if let Some(value) = clause.strip_prefix(">= ") {
                Some((VersionMode::AtLeast, value))
            } else if let Some(value) = clause.strip_prefix("<= ") {
                Some((VersionMode::AtMost, value))
            } else if let Some(value) = clause.strip_prefix("> ") {
                Some((VersionMode::Newer, value))
            } else if let Some(value) = clause.strip_prefix("< ") {
                Some((VersionMode::Older, value))
            } else {
                clause
                    .strip_prefix("== ")
                    .or_else(|| clause.strip_prefix("= "))
                    .map(|value| (VersionMode::Exact, value))
            };
            if let Some((mode, value)) = parsed {
                form.mode = mode;
                form.min = TextEdit::new(value.to_owned());
                return form;
            }
        } else if clauses.len() == 2
            && let (Some(low), Some(high)) = (
                clauses[0].strip_prefix(">= "),
                clauses[1].strip_prefix("<= "),
            )
        {
            form.mode = VersionMode::Between;
            form.min = TextEdit::new(low.to_owned());
            form.max = TextEdit::new(high.to_owned());
            return form;
        }
        form.mode = VersionMode::Custom;
        form.raw = TextEdit::new(normalized);
        form
    }

    pub fn constraint(&self) -> Result<Option<String>, String> {
        match self.mode {
            VersionMode::Any => Ok(None),
            VersionMode::Custom => {
                let raw = self.raw.text.trim();
                if raw.is_empty() {
                    return Ok(None);
                }
                VersionConstraint::parse(raw)?;
                Ok(Some(raw.to_owned()))
            }
            VersionMode::Between => {
                let low = self.min.text.trim();
                let high = self.max.text.trim();
                if low.is_empty() && high.is_empty() {
                    return Ok(None);
                }
                if low.is_empty() {
                    return Err("Enter the lowest version".to_owned());
                }
                if high.is_empty() {
                    return Err("Enter the highest version".to_owned());
                }
                let expression = format!(">= {low}, <= {high}");
                VersionConstraint::parse(&expression)?;
                Ok(Some(expression))
            }
            mode => {
                let value = self.min.text.trim();
                if value.is_empty() {
                    return Ok(None);
                }
                let operator = match mode {
                    VersionMode::Exact => "=",
                    VersionMode::AtLeast => ">=",
                    VersionMode::Newer => ">",
                    VersionMode::AtMost => "<=",
                    VersionMode::Older => "<",
                    VersionMode::Any | VersionMode::Between | VersionMode::Custom => unreachable!(),
                };
                let expression = format!("{operator} {value}");
                VersionConstraint::parse(&expression)?;
                Ok(Some(expression))
            }
        }
    }

    pub fn error(&self) -> Option<String> {
        self.constraint().err()
    }

    pub fn summary(&self) -> String {
        if self.constraint().is_err() {
            return String::new();
        }
        let bound = |text: &TextEdit| text.text.trim().to_owned();
        match self.mode {
            VersionMode::Any => String::new(),
            VersionMode::Exact => bound(&self.min),
            VersionMode::AtLeast => {
                let value = bound(&self.min);
                if value.is_empty() {
                    String::new()
                } else {
                    format!("≥ {value}")
                }
            }
            VersionMode::Newer => {
                let value = bound(&self.min);
                if value.is_empty() {
                    String::new()
                } else {
                    format!("> {value}")
                }
            }
            VersionMode::AtMost => {
                let value = bound(&self.min);
                if value.is_empty() {
                    String::new()
                } else {
                    format!("≤ {value}")
                }
            }
            VersionMode::Older => {
                let value = bound(&self.min);
                if value.is_empty() {
                    String::new()
                } else {
                    format!("< {value}")
                }
            }
            VersionMode::Between => {
                let low = bound(&self.min);
                let high = bound(&self.max);
                if low.is_empty() || high.is_empty() {
                    String::new()
                } else {
                    format!("{low}–{high}")
                }
            }
            VersionMode::Custom => self.raw.text.trim().to_owned(),
        }
    }

    pub fn set_mode(&mut self, mode: VersionMode) {
        if mode == self.mode {
            return;
        }
        let previous = self.constraint().ok().flatten();
        if mode == VersionMode::Custom && self.raw.text.trim().is_empty() {
            if let Some(constraint) = previous {
                self.raw = TextEdit::new(constraint);
            }
        } else if self.mode == VersionMode::Custom
            && let Some(constraint) = previous
        {
            *self = VersionRangeForm::from_constraint(&constraint);
        }
        self.mode = mode;
    }
}

#[derive(Clone)]
pub struct TargetForm {
    pub platform: String,
    pub version: VersionRangeForm,
    pub supervised: String,
    pub automated: String,
    pub user_enrollment: String,
    pub scope: String,
    pub edition: String,
    pub android_mode: String,
}

impl Default for TargetForm {
    fn default() -> Self {
        Self {
            platform: "unknown".to_owned(),
            version: VersionRangeForm::default(),
            supervised: "unknown".to_owned(),
            automated: "unknown".to_owned(),
            user_enrollment: "unknown".to_owned(),
            scope: "device".to_owned(),
            edition: "unknown".to_owned(),
            android_mode: "unknown".to_owned(),
        }
    }
}

/// The picker's fields for each kind of document, in the order they appear.
pub const APPLE_FIELDS: &[&str] = &[
    "platform",
    "os_version",
    "supervised",
    "automated",
    "user_enrollment",
    "scope",
];
pub const WINDOWS_FIELDS: &[&str] = &["edition", "scope"];
pub const ANDROID_FIELDS: &[&str] = &["android_mode"];

pub fn label(field: &str) -> &'static str {
    match field {
        "platform" => "Platform",
        "os_version" => "OS version",
        "supervised" => "Supervised",
        "automated" => "Automated enrollment",
        "user_enrollment" => "User enrollment",
        "scope" => "Scope",
        "edition" => "Edition",
        "android_mode" => "Android mode",
        _ => "",
    }
}

pub fn option_label(value: &str) -> String {
    let named = match value {
        "unknown" => "Any",
        "macos" => "macOS",
        "ios" => "iOS",
        "ipados" => "iPadOS",
        "tvos" => "tvOS",
        "visionos" => "visionOS",
        "se" => "SE",
        "iot_enterprise" => "IoT Enterprise",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_owned();
    }
    let spaced = value.replace('_', " ");
    let mut chars = spaced.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

pub fn options(field: &str) -> &'static [&'static str] {
    match field {
        "platform" => &["unknown", "macos", "ios", "ipados", "tvos", "visionos"],
        "supervised" | "automated" | "user_enrollment" => &["unknown", "yes", "no"],
        "scope" => &["device", "user"],
        "edition" => &[
            "unknown",
            "home",
            "pro",
            "pro_education",
            "enterprise",
            "education",
            "iot_enterprise",
            "se",
            "holographic",
            "team",
        ],
        "android_mode" => &["unknown", "work_profile", "device_owner"],
        _ => &[],
    }
}

impl TargetForm {
    /// The picker's fields for `target`, so a file's entry in `mattrax.yaml` sets them.
    pub fn from_target(target: &Target) -> Self {
        let tri = |value: Option<bool>| match value {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        };
        Self {
            platform: target.platform.map_or("unknown", platform_name).to_owned(),
            version: VersionRangeForm::from_constraint(
                &target
                    .os_version
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            ),
            supervised: tri(target.supervised).to_owned(),
            automated: tri(target.automated_enrollment).to_owned(),
            user_enrollment: tri(target.user_enrollment).to_owned(),
            scope: match target.scope {
                Scope::Device => "device",
                Scope::User => "user",
            }
            .to_owned(),
            edition: enum_name(&target.windows_edition).unwrap_or_else(|| "unknown".to_owned()),
            android_mode: enum_name(&target.android_mode).unwrap_or_else(|| "unknown".to_owned()),
        }
    }

    pub fn value(&self, field: &str) -> &str {
        match field {
            "platform" => &self.platform,
            "supervised" => &self.supervised,
            "automated" => &self.automated,
            "user_enrollment" => &self.user_enrollment,
            "scope" => &self.scope,
            "edition" => &self.edition,
            "android_mode" => &self.android_mode,
            _ => "unknown",
        }
    }

    pub fn set(&mut self, field: &str, value: &str) {
        let value = value.to_owned();
        match field {
            "platform" => self.platform = value,
            "supervised" => self.supervised = value,
            "automated" => self.automated = value,
            "user_enrollment" => self.user_enrollment = value,
            "scope" => self.scope = value,
            "edition" => self.edition = value,
            "android_mode" => self.android_mode = value,
            _ => {}
        }
    }

    pub fn version_mode(&self) -> VersionMode {
        self.version.mode
    }

    pub fn set_version_mode(&mut self, mode: VersionMode) {
        self.version.set_mode(mode);
    }

    pub fn version_min_mut(&mut self) -> &mut TextEdit {
        &mut self.version.min
    }

    pub fn version_max_mut(&mut self) -> &mut TextEdit {
        &mut self.version.max
    }

    pub fn version_raw_mut(&mut self) -> &mut TextEdit {
        &mut self.version.raw
    }

    pub fn target(&self, kind: DocumentKind) -> Target {
        let tri = |value: &str| match value {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        };
        let scope = if self.scope == "user" {
            Scope::User
        } else {
            Scope::Device
        };
        match kind {
            DocumentKind::AppleProfile
            | DocumentKind::AppleYaml
            | DocumentKind::AppleDeclaration => Target {
                platform: apple_platform(&self.platform),
                os_version: self
                    .version
                    .constraint()
                    .ok()
                    .flatten()
                    .and_then(|constraint| constraint.parse().ok()),
                supervised: tri(&self.supervised),
                automated_enrollment: tri(&self.automated),
                user_enrollment: tri(&self.user_enrollment),
                scope,
                ..Target::default()
            },
            DocumentKind::WindowsPolicy => Target {
                platform: Some(Platform::Windows),
                windows_edition: serde_json::from_value(Value::String(self.edition.clone())).ok(),
                scope,
                ..Target::default()
            },
            DocumentKind::AndroidPolicy => Target {
                platform: Some(Platform::Android),
                android_mode: serde_json::from_value(Value::String(self.android_mode.clone())).ok(),
                ..Target::default()
            },
        }
    }
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Macos => "macos",
        Platform::Ios => "ios",
        Platform::Ipados => "ipados",
        Platform::Tvos => "tvos",
        Platform::Visionos => "visionos",
        Platform::Watchos | Platform::Windows | Platform::Android => "unknown",
    }
}

fn enum_name<T: serde::Serialize>(value: &Option<T>) -> Option<String> {
    serde_json::to_value(value.as_ref()?)
        .ok()?
        .as_str()
        .map(str::to_owned)
}

fn apple_platform(value: &str) -> Option<Platform> {
    match value {
        "macos" => Some(Platform::Macos),
        "ios" => Some(Platform::Ios),
        "ipados" => Some(Platform::Ipados),
        "tvos" => Some(Platform::Tvos),
        "visionos" => Some(Platform::Visionos),
        _ => None,
    }
}

pub fn fields_for(kind: DocumentKind) -> &'static [&'static str] {
    match kind {
        DocumentKind::AppleProfile | DocumentKind::AppleYaml | DocumentKind::AppleDeclaration => {
            APPLE_FIELDS
        }
        DocumentKind::WindowsPolicy => WINDOWS_FIELDS,
        DocumentKind::AndroidPolicy => ANDROID_FIELDS,
    }
}

impl TargetForm {
    pub fn summary(&self, kind: DocumentKind) -> String {
        let mut parts: Vec<String> = Vec::new();
        match kind {
            DocumentKind::AppleProfile
            | DocumentKind::AppleYaml
            | DocumentKind::AppleDeclaration => {
                if let Some(platform) = apple_platform_label(&self.platform) {
                    let version = self.version.summary();
                    parts.push(if version.is_empty() {
                        platform.to_owned()
                    } else {
                        format!("{platform} {version}")
                    });
                }
                match self.supervised.as_str() {
                    "yes" => parts.push("Supervised".to_owned()),
                    "no" => parts.push("Unsupervised".to_owned()),
                    _ => {}
                }
            }
            DocumentKind::WindowsPolicy if self.edition != "unknown" => {
                parts.push(words(&self.edition));
            }
            DocumentKind::AndroidPolicy if self.android_mode != "unknown" => {
                parts.push(words(&self.android_mode));
            }
            DocumentKind::WindowsPolicy | DocumentKind::AndroidPolicy => {}
        }
        if self.scope == "user" {
            parts.push("User".to_owned());
        } else if !parts.is_empty() {
            parts.push("Device".to_owned());
        }
        if parts.is_empty() {
            "Any device".to_owned()
        } else {
            parts.join(" · ")
        }
    }
}

fn apple_platform_label(value: &str) -> Option<&'static str> {
    match value {
        "macos" => Some("macOS"),
        "ios" => Some("iOS"),
        "ipados" => Some("iPadOS"),
        "tvos" => Some("tvOS"),
        "visionos" => Some("visionOS"),
        _ => None,
    }
}

fn words(value: &str) -> String {
    value
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_range_forms_parse_and_emit_constraints() {
        let between = VersionRangeForm::from_constraint(">= 14, <= 18");
        assert_eq!(between.mode, VersionMode::Between);
        assert_eq!(between.min.text, "14");
        assert_eq!(between.max.text, "18");
        assert_eq!(
            between.constraint().unwrap().as_deref(),
            Some(">= 14, <= 18")
        );
        assert_eq!(between.summary(), "14–18");

        let exact = VersionRangeForm::from_constraint("15.0");
        assert_eq!(exact.mode, VersionMode::Exact);
        assert_eq!(exact.min.text, "15.0");
        assert_eq!(exact.summary(), "15.0");

        let at_least = VersionRangeForm::from_constraint(">= 17");
        assert_eq!(at_least.mode, VersionMode::AtLeast);
        assert_eq!(at_least.summary(), "≥ 17");

        let custom = VersionRangeForm {
            mode: VersionMode::Custom,
            raw: TextEdit::new(">= 14, < 18"),
            ..VersionRangeForm::default()
        };
        assert_eq!(custom.constraint().unwrap().as_deref(), Some(">= 14, < 18"));
    }

    #[test]
    fn between_requires_both_bounds() {
        let mut form = VersionRangeForm::default();
        form.set_mode(VersionMode::Between);
        form.min = TextEdit::new("14");
        assert!(form.error().is_some());
        form.max = TextEdit::new("18");
        assert_eq!(form.constraint().unwrap().as_deref(), Some(">= 14, <= 18"));
    }
}
