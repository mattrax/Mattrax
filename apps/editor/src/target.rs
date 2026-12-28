//! The target a policy is linted for: the devices it is meant to reach.

use mttx_definitions::Scope;
use mttx_policy::{DocumentKind, Platform, Target};
use rune::{El, TextEdit, Tx, col, row};
use rune_kit::{Field, Select, TextInput};
use serde_json::Value;

use crate::document::Kind;
use crate::state::State;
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

pub fn bar(s: &State, ctx: &mut Ctx) -> El {
    let fields: &[&str] = match s.document_kind() {
        Some(Kind::Policy(
            DocumentKind::AppleProfile | DocumentKind::AppleYaml | DocumentKind::AppleDeclaration,
        )) => APPLE_FIELDS,
        Some(Kind::Policy(DocumentKind::WindowsPolicy)) => WINDOWS_FIELDS,
        Some(Kind::Policy(DocumentKind::AndroidPolicy)) => ANDROID_FIELDS,
        Some(Kind::Config) | None => return col(),
    };
    let mut bar = col().w_full().gap(8.0).padding(8.0);
    for chunk in fields.chunks(3) {
        let mut line = row().w_full().gap(12.0).items_center();
        for field in chunk {
            let control = if *field == "os_version" {
                os_version(s, ctx)
            } else {
                select(s, ctx, field)
            };
            line = line.child(
                Field::new()
                    .label(label(field))
                    .control(control)
                    .build(ctx.k)
                    .grow(1.0),
            );
        }
        bar = bar.child(line);
    }
    bar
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
    Select::new(field.clone(), options(&field))
        .current(Some(s.target.value(&field)))
        .open(open)
        .on_toggle(move |s: &mut State| s.toggle_select(&toggle))
        .on_close(|s: &mut State| s.open_select = None)
        .on_choose(move |s: &mut State, picked: &str, _tx: &mut Tx| s.set_target(&choose, picked))
        .build(ctx.k, &mut *ctx.layer)
}
