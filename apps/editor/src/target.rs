//! The target a policy is linted for: the devices it is meant to reach.

use mttx_definitions::Scope;
use mttx_policy::{DocumentKind, Platform, Target};
use rune::{El, TextEdit, Tx, col, icon, row};
use rune_kit::{Button, ButtonVariant, Popover, Select, TextInput};
use rune_theme_opencode::icons;
use serde_json::Value;

use crate::state::{Popup, State};
use crate::ui;
use crate::view::Ctx;

pub struct TargetForm {
    pub platform: String,
    pub os_version: TextEdit,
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
            os_version: TextEdit::new(""),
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
            os_version: TextEdit::new(
                target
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
                os_version: self.os_version.text.trim().parse().ok(),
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

pub fn control(s: &State, ctx: &mut Ctx, kind: DocumentKind) -> El {
    let k = ctx.k;
    let chip = Button::new(s.target.summary(kind))
        .variant(ButtonVariant::Ghost)
        .leading(icon(&icons::MONITOR, 16.0).color(k.c.icon_muted))
        .trailing(icon(&icons::OUTLINE_CHEVRON_DOWN, 16.0).color(k.c.icon_muted))
        .on_press(|s: &mut State| s.toggle_popup(Popup::Target))
        .build(k);
    let body = popover_body(s, ctx, fields_for(kind));
    Popover::new("target")
        .trigger(chip)
        .title("Target")
        .open(s.open_popup == Some(Popup::Target))
        .on_close(|s: &mut State| s.close_popup())
        .min_width(346.0)
        .child(body)
        .build(k, &mut *ctx.layer)
}

fn popover_body(s: &State, ctx: &mut Ctx, fields: &[&str]) -> El {
    let k = ctx.k;
    let mut body = col().w_full().gap(8.0);
    for field in fields {
        let control = if *field == "os_version" {
            os_version(s, ctx)
        } else {
            select(s, ctx, field)
        };
        body = body.child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(ui::label(k, label(field)).w(140.0))
                .child(control.w(170.0)),
        );
    }
    body
}

fn os_version(s: &State, ctx: &mut Ctx) -> El {
    TextInput::new(&s.target.os_version)
        .placeholder("15.0 or >=14")
        .on_edit(|s: &mut State| &mut s.target.os_version)
        .on_change(|s: &mut State, _tx: &mut Tx| s.recheck())
        .build(ctx.k)
}

fn select(s: &State, ctx: &mut Ctx, field: &str) -> El {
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
        .on_close(|s: &mut State| s.open_select = None)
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

impl TargetForm {
    pub fn summary(&self, kind: DocumentKind) -> String {
        let mut parts: Vec<String> = Vec::new();
        match kind {
            DocumentKind::AppleProfile
            | DocumentKind::AppleYaml
            | DocumentKind::AppleDeclaration => {
                if let Some(platform) = apple_platform_label(&self.platform) {
                    let version = self.os_version.text.trim();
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
