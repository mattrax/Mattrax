//! Android device management policies.
//!
//! This crate owns the policy document format, the setting registry, typed
//! condition predicates and the merge rules that combine active
//! configurations. It contains no I/O and is shared by the configuration
//! resolver, the server, the CLI and the on-device engine.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use mttx_domain::Sha256;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod conditions;
pub mod registry;

pub use conditions::{
    ActivationResult, Conditions, DeviceFacts, FactValue, VersionConstraint, predicates_disjoint,
};
pub use registry::{
    ManagementMode, MergeError, Scope, SettingArea, SettingSpec, SettingValue, get as setting,
    merge_settings, registry,
};

/// A policy document, as written in a tenant's configuration repository.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyDocument {
    /// The management platform this policy targets.
    #[serde(rename = "type")]
    pub platform: PolicyPlatform,
    /// Explicit stable identity for this policy. When absent the policy's path
    /// relative to the configuration root is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The facts under which this policy's settings are active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<Conditions>,
    /// The settings this policy declares.
    pub payload: PolicyPayload,
}

/// The platforms supported by the configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyPlatform {
    Android,
}

/// The typed payload of a policy.
///
/// Settings are named by the registry in `android-dm-policy`. Both flat names
/// (for example `cameraDisabled`) and area-grouped objects (for example
/// `deviceRestrictions: { cameraDisabled: true }`) are accepted; grouped keys
/// are normalised to `area.key`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct PolicyPayload {
    #[serde(flatten)]
    pub settings: BTreeMap<String, Value>,
}

/// A validation issue found while checking a policy document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyIssue {
    /// Stable issue code.
    pub code: String,
    /// JSON pointer into the policy document.
    pub pointer: String,
    /// Human readable explanation.
    pub message: String,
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

/// A validated, canonical policy.
#[derive(Clone, Debug, PartialEq)]
pub struct ValidatedPolicy {
    pub document: PolicyDocument,
    /// Settings normalised to canonical registry keys.
    pub settings: BTreeMap<String, SettingValue>,
    /// Canonical JSON bytes of the policy content.
    pub canonical: Vec<u8>,
    /// Content token (SHA-256 of the canonical bytes).
    pub token: Sha256,
}

impl PolicyDocument {
    /// Parse a policy document from YAML or JSON.
    #[cfg(feature = "parse")]
    pub fn parse(text: &str, json: bool) -> Result<Self, PolicyIssue> {
        let value: Value = if json {
            serde_json::from_str(text)
                .map_err(|error| PolicyIssue::new("parse", "", format!("invalid JSON: {error}")))?
        } else {
            let yaml: serde_norway::Value = serde_norway::from_str(text)
                .map_err(|error| PolicyIssue::new("parse", "", format!("invalid YAML: {error}")))?;
            serde_json::to_value(yaml).map_err(|error| {
                PolicyIssue::new("parse", "", format!("could not convert YAML: {error}"))
            })?
        };
        serde_json::from_value(value)
            .map_err(|error| PolicyIssue::new("schema", "", format!("invalid policy: {error}")))
    }

    /// Validate this policy against the setting registry and condition parser.
    pub fn validate(&self) -> Result<ValidatedPolicy, Vec<PolicyIssue>> {
        let mut issues = Vec::new();
        if self.platform != PolicyPlatform::Android {
            issues.push(PolicyIssue::new(
                "unsupported-platform",
                "/type",
                "only android policies are supported",
            ));
        }
        if let Some(id) = &self.id
            && (id.trim().is_empty() || id.len() > 128)
        {
            issues.push(PolicyIssue::new(
                "invalid-id",
                "/id",
                "policy id must be 1-128 characters",
            ));
        }
        if let Some(conditions) = &self.conditions {
            issues.extend(conditions.validate("/conditions"));
        }

        let mut settings = BTreeMap::new();
        for (key, value) in &self.settings_or_grouped() {
            let pointer = format!("/payload/{}", escape_pointer(key));
            match registry::normalize_key(key) {
                None => issues.push(PolicyIssue::new(
                    "unknown-setting",
                    pointer,
                    format!("unknown Android policy setting '{key}'"),
                )),
                Some(canonical) => {
                    let Some(spec) = registry::get(&canonical) else {
                        issues.push(PolicyIssue::new(
                            "unknown-setting",
                            pointer,
                            format!("unknown Android policy setting '{key}'"),
                        ));
                        continue;
                    };
                    match spec.parse(value) {
                        Ok(parsed) => {
                            if let Some(existing) = settings.get(&canonical) {
                                match merge_settings(&canonical, existing, &parsed) {
                                    Ok(merged) => {
                                        settings.insert(canonical, merged);
                                    }
                                    Err(error) => issues.push(PolicyIssue::new(
                                        "conflicting-setting",
                                        pointer,
                                        error.to_string(),
                                    )),
                                }
                            } else {
                                settings.insert(canonical, parsed);
                            }
                        }
                        Err(message) => issues.push(PolicyIssue::new(
                            "invalid-setting",
                            pointer,
                            format!("{key}: {message}"),
                        )),
                    }
                }
            }
        }

        if settings.get("kiosk.lockTask") == Some(&SettingValue::Bool(true))
            && !settings.contains_key("kiosk.allowedPackages")
        {
            issues.push(PolicyIssue::new(
                "missing-setting",
                "/payload/kiosk.lockTask",
                "kiosk.lockTask needs kiosk.allowedPackages in the same policy",
            ));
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

    /// Return payload settings with nested area objects flattened to `area.key`.
    fn settings_or_grouped(&self) -> BTreeMap<String, Value> {
        let mut out = BTreeMap::new();
        for (key, value) in &self.payload.settings {
            match value {
                Value::Object(map) if is_area_key(key) => {
                    for (child, child_value) in map {
                        // App restriction maps are values of a known setting, not groups.
                        if key == "appRestrictions" {
                            out.insert(key.to_owned(), value.clone());
                            break;
                        }
                        out.insert(format!("{key}.{child}"), child_value.clone());
                    }
                }
                _ => {
                    out.insert(key.to_owned(), value.clone());
                }
            }
        }
        out
    }
}

fn is_area_key(key: &str) -> bool {
    matches!(
        key,
        "deviceRestrictions"
            | "passwords"
            | "biometrics"
            | "storage"
            | "connectivity"
            | "workProfile"
            | "updates"
            | "kiosk"
            | "management"
            | "appRestrictions"
            | "certificates"
            | "delegatedGrants"
            | "allowedApps"
            | "blockedApps"
            | "wifi"
            | "vpn"
            | "proxy"
    )
}

fn escape_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// Canonical JSON encoding: object keys are sorted (serde_json's default map is
/// a BTreeMap), values are normalised by the caller.
pub fn canonical_json<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

/// A policy as supplied by the configuration resolver: a source key and document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConfigPolicy {
    /// Relative source path or explicit policy id.
    pub source: String,
    /// The parsed policy document.
    pub document: PolicyDocument,
}

/// Report used when validating a set of policies together before publication.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PolicySetAudit {
    /// Conflicting settings, values, policies and conditions.
    pub conflicts: Vec<PolicyConflict>,
}

impl PolicySetAudit {
    pub fn is_ok(&self) -> bool {
        self.conflicts.is_empty()
    }
}

/// One conflict between two policies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyConflict {
    pub setting: String,
    pub first_policy: String,
    pub second_policy: String,
    pub message: String,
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

/// Check a set of validated policies for combinations that cannot both apply.
///
/// Conditions that are provably disjoint are allowed to set different values.
/// Otherwise each setting uses its registry merge rule; rules that have no
/// most-restrictive result report a conflict. Allowlist intersections are
/// checked for emptiness.
pub fn audit_policy_set(policies: &[(&str, &ValidatedPolicy)]) -> PolicySetAudit {
    let mut conflicts = Vec::new();
    let mut by_setting: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, (_, policy)) in policies.iter().enumerate() {
        for key in policy.settings.keys() {
            by_setting.entry(key.as_str()).or_default().push(index);
        }
    }

    for (setting, indices) in by_setting {
        let spec = registry::get(setting);
        for (i, &a) in indices.iter().enumerate() {
            for &b in &indices[i + 1..] {
                let (a_name, a_policy) = &policies[a];
                let (b_name, b_policy) = &policies[b];
                let disjoint = match (&a_policy.document.conditions, &b_policy.document.conditions)
                {
                    (Some(ac), Some(bc)) => {
                        predicates_disjoint(&ac.compile_predicate(), &bc.compile_predicate())
                    }
                    _ => false,
                };
                if disjoint {
                    continue;
                }
                let first = a_policy.settings.get(setting).expect("index recorded");
                let second = b_policy.settings.get(setting).expect("index recorded");
                if let Some(spec) = spec {
                    match merge_settings(setting, first, second) {
                        Ok(_) => {
                            if matches!(spec.merge, MergeRule::IntersectNonEmpty) {
                                // An empty allowlist intersection is a conflict,
                                // not a setting that silently blocks everything.
                                if let Ok(SettingValue::Strings(values)) =
                                    merge_settings(setting, first, second)
                                    && values.is_empty()
                                {
                                    conflicts.push(PolicyConflict {
                                        setting: setting.to_owned(),
                                        first_policy: (*a_name).to_owned(),
                                        second_policy: (*b_name).to_owned(),
                                        message: "the allowlist intersection is empty".to_owned(),
                                    });
                                }
                            }
                        }
                        Err(error) => conflicts.push(PolicyConflict {
                            setting: setting.to_owned(),
                            first_policy: (*a_name).to_owned(),
                            second_policy: (*b_name).to_owned(),
                            message: error.to_string(),
                        }),
                    }
                }
            }
        }
    }

    PolicySetAudit { conflicts }
}

/// The combination of a policy's compiled declarations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyRevision {
    pub groups: BTreeSet<String>,
}

impl PolicyRevision {
    pub fn new<I: IntoIterator<Item = String>>(tokens: I) -> Self {
        Self {
            groups: tokens.into_iter().collect(),
        }
    }

    pub fn key(&self) -> String {
        self.groups.iter().cloned().collect::<Vec<_>>().join(",")
    }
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
        // A token hashes canonical declaration content; the explicit identity
        // is part of the document but changing only the id keeps settings.
        assert_eq!(other.validate().unwrap().settings, validated.settings);
    }

    #[test]
    fn unknown_setting_is_rejected() {
        let mut doc = sample();
        doc.payload
            .settings
            .insert("launchMissiles".to_owned(), Value::Bool(true));
        let issues = doc.validate().unwrap_err();
        assert_eq!(issues[0].code, "unknown-setting");
    }

    #[test]
    fn grouped_payload_normalises_to_registry_keys() {
        let mut settings = BTreeMap::new();
        settings.insert(
            "passwords".to_owned(),
            serde_json::json!({ "minimumLength": 8 }),
        );
        let doc = PolicyDocument {
            platform: PolicyPlatform::Android,
            id: None,
            conditions: None,
            payload: PolicyPayload { settings },
        };
        let validated = doc.validate().expect("valid");
        assert!(validated.settings.contains_key("passwords.minimumLength"));
    }
}
