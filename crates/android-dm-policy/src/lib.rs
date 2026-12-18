use mttx_domain::Sha256;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
pub mod conditions;
pub mod registry;
pub use conditions::{
    ActivationResult, Conditions, DeviceFacts, VersionConstraint, predicates_disjoint,
};
pub use registry::{
    ManagementMode, MergeError, Scope, SettingSpec, SettingValue, get as setting, merge_settings,
    registry,
};
#[macro_export]
macro_rules! table_structs {
    ($(
        $(#[$meta:meta])*
        pub struct $name:ident { $($(#[$field_meta:meta])* pub $field:ident: $ty:ty),* $(,)? }
    )*) => {
        $(
            $(#[$meta])*
            pub struct $name {
                $($(#[$field_meta])* pub $field: $ty),*
            }
        )*
    };
}
#[macro_export]
macro_rules! table_enums {
    ($(
        $(#[$meta:meta])*
        pub enum $name:ident {
            $(
                $variant:ident
                $( { $($(#[$field_meta:meta])* $field:ident: $field_ty:ty),* $(,)? } )?
                $( ( $($tuple_ty:ty),* $(,)? ) )?
            ),* $(,)?
        }
    )*) => {
        $(
            $(#[$meta])*
            pub enum $name {
                $(
                    $variant
                    $( { $($(#[$field_meta])* $field: $field_ty),* } )?
                    $( ( $($tuple_ty),* ) )?
                ),*
            }
        )*
    };
}
crate::table_structs! {
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct PolicyDocument { #[serde(rename = "type")] pub platform: PolicyPlatform, #[serde(default)] pub id: Option<String>, #[serde(default)] pub conditions: Option<Conditions>, pub payload: PolicyPayload }
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
    pub struct PolicyPayload { #[serde(flatten)] pub settings: BTreeMap<String, Value> }
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct PolicyIssue { pub code: String, pub pointer: String, pub message: String }
    #[derive(Clone, Debug, PartialEq)]
    pub struct ValidatedPolicy { pub document: PolicyDocument, pub settings: BTreeMap<String, SettingValue>, pub canonical: Vec<u8>, pub token: Sha256 }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct PolicyConflict { pub setting: String, pub first_policy: String, pub second_policy: String, pub message: String }
}
crate::table_enums! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum PolicyPlatform { Android }
}
impl PolicyIssue {
    pub fn new(
        code: impl Into<String>,
        pointer: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            pointer: pointer.into(),
            message: message.into(),
        }
    }
}
macro_rules! issue {
    ($issues:ident, $code:literal, $pointer:expr, $message:expr) => {{
        $issues.push(PolicyIssue::new($code, $pointer, $message));
    }};
}
impl PolicyDocument {
    #[cfg(feature = "parse")]
    pub fn parse(text: &str, json: bool) -> Result<Self, PolicyIssue> {
        let parse_error = |kind: &str, error: String| {
            PolicyIssue::new("parse", "", format!("invalid {kind}: {error}"))
        };
        let value: Value = if json {
            serde_json::from_str(text).map_err(|e| parse_error("JSON", e.to_string()))?
        } else {
            let yaml: serde_norway::Value =
                serde_norway::from_str(text).map_err(|e| parse_error("YAML", e.to_string()))?;
            serde_json::to_value(yaml).map_err(|e| {
                PolicyIssue::new("parse", "", format!("could not convert YAML: {e}"))
            })?
        };
        serde_json::from_value(value)
            .map_err(|e| PolicyIssue::new("schema", "", format!("invalid policy: {e}")))
    }
    pub fn validate(&self) -> Result<ValidatedPolicy, Vec<PolicyIssue>> {
        let mut issues = Vec::new();
        if self.platform != PolicyPlatform::Android {
            issue!(
                issues,
                "unsupported-platform",
                "/type",
                "only android policies are supported"
            );
        }
        if let Some(id) = &self.id
            && (id.trim().is_empty() || id.len() > 128)
        {
            issue!(
                issues,
                "invalid-id",
                "/id",
                "policy id must be 1-128 characters"
            );
        }
        if let Some(conditions) = &self.conditions {
            issues.extend(conditions.validate("/conditions"));
        }
        let mut settings = BTreeMap::new();
        for (key, value) in &self.settings_or_grouped() {
            let pointer = format!("/payload/{}", escape_pointer(key));
            let Some(canonical) = registry::normalize_key(key) else {
                issue!(
                    issues,
                    "unknown-setting",
                    &pointer,
                    format!("unknown Android policy setting '{key}'")
                );
                continue;
            };
            let spec = registry::get(&canonical).expect("normalized keys exist in registry");
            let parsed = match spec.parse(value) {
                Ok(parsed) => parsed,
                Err(message) => {
                    issue!(
                        issues,
                        "invalid-setting",
                        &pointer,
                        format!("{key}: {message}")
                    );
                    continue;
                }
            };
            match settings.entry(canonical) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(parsed);
                }
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    match merge_settings(slot.key(), slot.get(), &parsed) {
                        Ok(merged) => {
                            slot.insert(merged);
                        }
                        Err(error) => {
                            issue!(issues, "conflicting-setting", &pointer, error.to_string())
                        }
                    }
                }
            }
        }
        if !issues.is_empty() {
            return Err(issues);
        }
        let mut canonical_policy = self.clone();
        canonical_policy.payload.settings = settings
            .iter()
            .map(|(key, value)| (key.clone(), value.to_json()))
            .collect();
        if let Some(conditions) = &mut canonical_policy.conditions {
            conditions.canonicalize();
        }
        let canonical = canonical_json(&canonical_policy);
        let token = Sha256::from_bytes(&canonical);
        Ok(ValidatedPolicy {
            document: canonical_policy,
            settings,
            canonical,
            token,
        })
    }
    fn settings_or_grouped(&self) -> BTreeMap<String, Value> {
        let mut out = BTreeMap::new();
        for (key, value) in &self.payload.settings {
            match (value, is_area_key(key)) {
                (Value::Object(map), true) if key == "appRestrictions" => {
                    if !map.is_empty() {
                        out.insert(key.clone(), value.clone());
                    }
                }
                (Value::Object(map), true) => {
                    for (child, child_value) in map {
                        out.insert(format!("{key}.{child}"), child_value.clone());
                    }
                }
                _ => {
                    out.insert(key.clone(), value.clone());
                }
            }
        }
        out
    }
}
fn is_area_key(key: &str) -> bool {
    const AREA_KEYS: &str = "deviceRestrictions passwords biometrics storage connectivity workProfile updates kiosk management appRestrictions certificates delegatedGrants allowedApps blockedApps wifi vpn proxy";
    AREA_KEYS.split_whitespace().any(|area| area == key)
}
fn escape_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}
pub fn canonical_json<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}
impl fmt::Display for PolicyConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "setting '{}' conflicts between '{}' and '{}': {}",
            self.setting, self.first_policy, self.second_policy, self.message
        )
    }
}
pub fn audit_policy_set(policies: &[(&str, &ValidatedPolicy)]) -> Vec<PolicyConflict> {
    let mut conflicts = Vec::new();
    let mut by_setting: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, (_, policy)) in policies.iter().enumerate() {
        for key in policy.settings.keys() {
            by_setting.entry(key.as_str()).or_default().push(index);
        }
    }
    for (setting, indices) in by_setting {
        let spec = registry::get(setting);
        for (offset, &a) in indices.iter().enumerate() {
            for &b in &indices[offset + 1..] {
                let (a_name, a_policy) = &policies[a];
                let (b_name, b_policy) = &policies[b];
                if let (Some(ac), Some(bc)) =
                    (&a_policy.document.conditions, &b_policy.document.conditions)
                    && predicates_disjoint(&ac.compile_predicate(), &bc.compile_predicate())
                {
                    continue;
                }
                let first = a_policy.settings.get(setting).expect("index recorded");
                let second = b_policy.settings.get(setting).expect("index recorded");
                if spec.is_some()
                    && let Err(error) = merge_settings(setting, first, second)
                {
                    conflicts.push(PolicyConflict {
                        setting: setting.to_owned(),
                        first_policy: (*a_name).to_owned(),
                        second_policy: (*b_name).to_owned(),
                        message: error.to_string(),
                    });
                }
            }
        }
    }
    conflicts
}
pub use registry::MergeRule;
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn sample() -> PolicyDocument {
        PolicyDocument {
            platform: PolicyPlatform::Android,
            id: None,
            conditions: None,
            payload: PolicyPayload {
                settings: BTreeMap::from([
                    ("cameraDisabled".to_owned(), Value::Bool(true)),
                    ("statusBarDisabled".to_owned(), Value::Bool(true)),
                    (
                        "encryptionPolicy".to_owned(),
                        Value::String("ENABLED".to_owned()),
                    ),
                ]),
            },
        }
    }
    #[test]
    fn hello_android_policy_validates_and_is_stable() {
        let doc = sample();
        let validated = doc.validate().expect("valid");
        assert_eq!(validated.settings.len(), 3);
        assert_eq!(validated.token, doc.validate().unwrap().token);
        let other = PolicyDocument {
            id: Some("x".to_owned()),
            ..doc.clone()
        };
        assert_eq!(other.validate().unwrap().settings, validated.settings);
    }
    #[test]
    fn unknown_setting_is_rejected() {
        let mut doc = sample();
        doc.payload
            .settings
            .insert("launchMissiles".to_owned(), Value::Bool(true));
        assert_eq!(doc.validate().unwrap_err()[0].code, "unknown-setting");
    }
    #[test]
    fn grouped_payload_normalises_to_registry_keys() {
        let doc = PolicyDocument {
            platform: PolicyPlatform::Android,
            id: None,
            conditions: None,
            payload: PolicyPayload {
                settings: BTreeMap::from([(
                    "passwords".to_owned(),
                    serde_json::json!({ "minimumLength": 8 }),
                )]),
            },
        };
        let validated = doc.validate().expect("valid");
        assert!(validated.settings.contains_key("passwords.minimumLength"));
    }
}
