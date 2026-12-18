use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagementMode {
    WorkProfile,
    DeviceOwner,
}

impl ManagementMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkProfile => "work_profile",
            Self::DeviceOwner => "device_owner",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Device,
    Profile,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Bool,
    Enum,
    UInt,
    Strings,
    Networks,
    Grants,
    Map,
    Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeRule {
    FlagTrueWins,
    Minimum,
    Maximum,
    EnumRank,
    EqualOrConflict,
    Union,
    WifiUnion,
    GrantUnion,
    IntersectNonEmpty,
    MapConflict,
}

#[derive(Clone, Debug)]
pub struct SettingSpec {
    pub key: &'static str,
    pub kind: SettingKind,
    pub scope: Scope,
    pub modes: &'static [ManagementMode],
    pub min_api: u32,
    pub releasable: bool,
    pub disruptive: bool,
    pub requires_capability: Option<&'static str>,
    pub merge: MergeRule,
    pub values: &'static [&'static str],
    pub range: Option<(u64, u64)>,
    pub description: &'static str,
}

const BOTH: &[ManagementMode] = &[ManagementMode::DeviceOwner, ManagementMode::WorkProfile];
const DO: &[ManagementMode] = &[ManagementMode::DeviceOwner];
const PO: &[ManagementMode] = &[ManagementMode::WorkProfile];

const REGISTRY_TABLE: &str = include_str!("../assets/settings.psv");

fn build_registry() -> Vec<SettingSpec> {
    const KINDS: &[SettingKind] = &[
        SettingKind::Bool,
        SettingKind::Enum,
        SettingKind::UInt,
        SettingKind::Strings,
        SettingKind::Networks,
        SettingKind::Grants,
        SettingKind::Map,
        SettingKind::Json,
    ];
    const SCOPES: &[Scope] = &[Scope::Device, Scope::Profile, Scope::Both];
    const MODES: &[&[ManagementMode]] = &[BOTH, DO, PO];
    const MERGES: &[MergeRule] = &[
        MergeRule::FlagTrueWins,
        MergeRule::Minimum,
        MergeRule::Maximum,
        MergeRule::EnumRank,
        MergeRule::EqualOrConflict,
        MergeRule::Union,
        MergeRule::WifiUnion,
        MergeRule::GrantUnion,
        MergeRule::IntersectNonEmpty,
        MergeRule::MapConflict,
    ];
    let index = |value: &str| value.parse::<usize>().expect("registry table index");
    let parse_u32 = |value: &str| value.parse::<u32>().expect("registry min_api");
    let parse_u64 = |value: &str| value.parse::<u64>().expect("registry range");
    REGISTRY_TABLE
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let cols: Vec<&'static str> = line.split('|').collect();
            let col = |i: usize| cols[i];
            let values: &'static [&'static str] = if col(9) == "-" {
                &[]
            } else {
                Box::leak(col(9).split(',').collect::<Vec<_>>().into_boxed_slice())
            };
            let range = (col(10) != "-").then(|| {
                let (min, max) = col(10).split_once('-').expect("invalid registry range");
                (parse_u64(min), parse_u64(max))
            });
            SettingSpec {
                key: col(0),
                kind: KINDS[index(col(1))],
                scope: SCOPES[index(col(2))],
                modes: MODES[index(col(3))],
                min_api: parse_u32(col(4)),
                releasable: col(5) == "true",
                disruptive: col(6) == "true",
                requires_capability: (col(7) != "-").then_some(col(7)),
                merge: MERGES[index(col(8))],
                values,
                range,
                description: col(11),
            }
        })
        .collect()
}

pub fn registry() -> &'static [SettingSpec] {
    static REGISTRY: std::sync::OnceLock<Vec<SettingSpec>> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(build_registry)
}
pub fn get(key: &str) -> Option<&'static SettingSpec> {
    registry().iter().find(|spec| spec.key == key)
}
pub fn normalize_key(key: &str) -> Option<String> {
    let canonical = match key.trim() {
        "deviceRestrictions.cameraDisabled" => "cameraDisabled",
        "deviceRestrictions.statusBarDisabled" => "statusBarDisabled",
        "deviceRestrictions.usbFileTransferDisabled" => "usbFileTransferDisabled",
        "deviceRestrictions.bluetoothDisabled" => "bluetoothDisabled",
        "deviceRestrictions.wifiDisabled" => "wifiDisabled",
        "deviceRestrictions.tetheringDisabled" => "tetheringDisabled",
        "deviceRestrictions.keyguardDisabledFeatures" => "keyguardDisabledFeatures",
        "passwordMinimumLength" | "passwords.minimum_length" => "passwords.minimumLength",
        "passwordQuality" => "passwords.quality",
        "passwordExpirationTimeout" => "passwords.expirationTimeout",
        "passwordHistoryLength" => "passwords.historyLength",
        "maximumFailedPasswordsForWipe" => "passwords.maxFailedAttempts",
        "biometricsDisabled" => "biometrics.disabled",
        "storageEncryption" => "encryptionPolicy",
        "failedPasswordWipe" => "storage.failedPasswordWipe",
        "wifiNetworks" => "wifi.networks",
        "alwaysOnVpn" => "vpn.alwaysOn",
        "globalHttpProxy" => "proxy.global",
        "caCertificates" => "certificates.caCertificates",
        other => other,
    };
    get(canonical).map(|_| canonical.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum SettingValue {
    Bool(bool),
    Enum(String),
    UInt(u64),
    Strings(Vec<String>),
    Networks(Vec<WifiNetwork>),
    Grants(Vec<DelegatedGrant>),
    Map(BTreeMap<String, Value>),
    Json(Value),
}

impl SettingValue {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Bool(value) => Value::Bool(*value),
            Self::Enum(value) => Value::String(value.clone()),
            Self::UInt(value) => Value::from(*value),
            Self::Json(value) => value.clone(),
            Self::Strings(values) => serde_json::json!(values),
            Self::Networks(values) => serde_json::to_value(values).unwrap_or(Value::Null),
            Self::Grants(values) => serde_json::to_value(values).unwrap_or(Value::Null),
            Self::Map(map) => serde_json::to_value(map).unwrap_or(Value::Null),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiNetwork {
    pub ssid: String,
    pub security: String,
    #[serde(default)]
    pub config: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DelegatedGrant {
    pub package: String,
    pub scope: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeError {
    pub message: String,
}

impl MergeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}
impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for MergeError {}

fn json_array<'a>(value: &'a Value, message: &str) -> Result<&'a Vec<Value>, String> {
    value.as_array().ok_or_else(|| message.to_owned())
}

fn sorted_unique<T: Ord>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut items: Vec<T> = items.into_iter().collect();
    items.sort();
    items.dedup();
    items
}

impl SettingSpec {
    pub fn parse(&self, value: &Value) -> Result<SettingValue, String> {
        match self.kind {
            SettingKind::Bool => value
                .as_bool()
                .map(SettingValue::Bool)
                .ok_or_else(|| "expected a boolean".to_owned()),
            SettingKind::Enum => {
                let text = value
                    .as_str()
                    .ok_or_else(|| "expected an enum string".to_owned())?;
                if !self.values.contains(&text) {
                    return Err(format!("expected one of {}", self.values.join(", ")));
                }
                Ok(SettingValue::Enum(text.to_owned()))
            }
            SettingKind::UInt => {
                let number = value
                    .as_u64()
                    .ok_or_else(|| "expected a non-negative integer".to_owned())?;
                if let Some((min, max)) = self.range
                    && !(min..=max).contains(&number)
                {
                    return Err(format!("must be between {min} and {max}"));
                }
                Ok(SettingValue::UInt(number))
            }
            SettingKind::Strings => {
                let array = json_array(value, "expected an array of strings")?;
                let strings = array
                    .iter()
                    .map(|item| {
                        let text = item
                            .as_str()
                            .ok_or_else(|| "expected an array of strings".to_owned())?;
                        if text.is_empty() {
                            return Err("entries must not be empty".to_owned());
                        }
                        Ok(text.to_owned())
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(SettingValue::Strings(sorted_unique(strings)))
            }
            SettingKind::Networks => {
                let array = json_array(value, "expected an array of Wi-Fi networks")?;
                let networks = array
                    .iter()
                    .map(|item| {
                        let network: WifiNetwork = serde_json::from_value(item.clone())
                            .map_err(|error| format!("invalid Wi-Fi network: {error}"))?;
                        if network.ssid.is_empty() || network.security.is_empty() {
                            return Err("Wi-Fi networks need ssid and security".to_owned());
                        }
                        Ok(network)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut networks = networks;
                networks.sort_by(|a, b| (&a.ssid, &a.security).cmp(&(&b.ssid, &b.security)));
                Ok(SettingValue::Networks(networks))
            }
            SettingKind::Grants => {
                let array = json_array(value, "expected an array of delegated grants")?;
                let grants = array
                    .iter()
                    .map(|item| {
                        let grant: DelegatedGrant = serde_json::from_value(item.clone())
                            .map_err(|error| format!("invalid delegated grant: {error}"))?;
                        if grant.package.is_empty() || grant.scope.is_empty() {
                            return Err("delegated grants need package and scope".to_owned());
                        }
                        Ok(grant)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(SettingValue::Grants(sorted_unique(grants)))
            }
            SettingKind::Map => {
                let object = value
                    .as_object()
                    .ok_or_else(|| "expected an object".to_owned())?;
                if object.keys().any(|key| key.is_empty()) {
                    return Err("keys must not be empty".to_owned());
                }
                Ok(SettingValue::Map(
                    object.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                ))
            }
            SettingKind::Json if !value.is_null() => Ok(SettingValue::Json(value.clone())),
            SettingKind::Json => Err("expected a non-null value".to_owned()),
        }
    }
}

pub fn merge_settings(
    key: &str,
    left: &SettingValue,
    right: &SettingValue,
) -> Result<SettingValue, MergeError> {
    let spec = get(key).ok_or_else(|| MergeError::new(format!("unknown setting '{key}'")))?;
    let mismatched =
        |expected: &str| MergeError::new(format!("setting '{key}' expects {expected}"));
    match spec.merge {
        MergeRule::FlagTrueWins => match (left, right) {
            (SettingValue::Bool(a), SettingValue::Bool(b)) => Ok(SettingValue::Bool(*a || *b)),
            _ => Err(mismatched("boolean values")),
        },
        MergeRule::Minimum => match (left, right) {
            (SettingValue::UInt(a), SettingValue::UInt(b)) => Ok(SettingValue::UInt(*a.min(b))),
            _ => Err(mismatched("integer values")),
        },
        MergeRule::Maximum => match (left, right) {
            (SettingValue::UInt(a), SettingValue::UInt(b)) => Ok(SettingValue::UInt(*a.max(b))),
            _ => Err(mismatched("integer values")),
        },
        MergeRule::EnumRank => match (left, right) {
            (SettingValue::Enum(a), SettingValue::Enum(b)) => {
                let rank = |value: &str| {
                    spec.values
                        .iter()
                        .position(|candidate| *candidate == value)
                        .unwrap_or(0)
                };
                if rank(a) >= rank(b) {
                    Ok(SettingValue::Enum(a.clone()))
                } else {
                    Ok(SettingValue::Enum(b.clone()))
                }
            }
            _ => Err(mismatched("enum values")),
        },
        MergeRule::EqualOrConflict => {
            if left == right {
                Ok(left.clone())
            } else {
                Err(MergeError::new(format!(
                    "setting '{key}' has differing values that cannot both apply"
                )))
            }
        }
        MergeRule::Union => match (left, right) {
            (SettingValue::Strings(a), SettingValue::Strings(b)) => Ok(SettingValue::Strings(
                sorted_unique(a.iter().chain(b).cloned()),
            )),
            _ => Err(mismatched("string sets")),
        },
        MergeRule::IntersectNonEmpty => match (left, right) {
            (SettingValue::Strings(a), SettingValue::Strings(b)) => {
                let merged = sorted_unique(a.iter().filter(|value| b.contains(value)).cloned());
                if merged.is_empty() {
                    Err(MergeError::new(format!(
                        "the allowlist intersection for '{key}' is empty"
                    )))
                } else {
                    Ok(SettingValue::Strings(merged))
                }
            }
            _ => Err(mismatched("string allowlists")),
        },
        MergeRule::WifiUnion => match (left, right) {
            (SettingValue::Networks(a), SettingValue::Networks(b)) => {
                let mut merged: BTreeMap<(String, String), WifiNetwork> = BTreeMap::new();
                for network in a.iter().chain(b) {
                    let identity = (network.ssid.clone(), network.security.clone());
                    if let Some(existing) = merged.get(&identity) {
                        if existing.config != network.config {
                            return Err(MergeError::new(format!(
                                "Wi-Fi network '{}' ({}) is configured differently by two policies",
                                network.ssid, network.security
                            )));
                        }
                    } else {
                        merged.insert(identity, network.clone());
                    }
                }
                Ok(SettingValue::Networks(merged.into_values().collect()))
            }
            _ => Err(mismatched("Wi-Fi network lists")),
        },
        MergeRule::GrantUnion => match (left, right) {
            (SettingValue::Grants(a), SettingValue::Grants(b)) => Ok(SettingValue::Grants(
                sorted_unique(a.iter().chain(b).cloned()),
            )),
            _ => Err(mismatched("delegated grant lists")),
        },
        MergeRule::MapConflict => match (left, right) {
            (SettingValue::Map(a), SettingValue::Map(b)) => {
                let mut merged = a.clone();
                for (key, value) in b {
                    if merged.get(key).is_some_and(|existing| existing != value) {
                        return Err(MergeError::new(format!(
                            "key '{}' has differing values in two active policies",
                            key
                        )));
                    }
                    merged.insert(key.clone(), value.clone());
                }
                Ok(SettingValue::Map(merged))
            }
            _ => Err(mismatched("maps")),
        },
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[rustfmt::skip]
    #[test]
    fn every_setting_has_a_declared_classification() {
        for spec in registry() { assert!(!spec.description.is_empty(), "{}", spec.key); assert!(!spec.modes.is_empty(), "{}", spec.key); assert!(normalize_key(spec.key).is_some()); let _ = spec.merge; }
    }
    #[rustfmt::skip]
    #[test]
    fn joins_are_commutative_associative_and_idempotent() {
        let cases: Vec<(&str, SettingValue, SettingValue, SettingValue)> = vec![ ("cameraDisabled", SettingValue::Bool(false), SettingValue::Bool(true), SettingValue::Bool(true)), ("passwords.minimumLength", SettingValue::UInt(6), SettingValue::UInt(10), SettingValue::UInt(14)), ("passwords.expirationTimeout", SettingValue::UInt(3600), SettingValue::UInt(600), SettingValue::UInt(1800)), ("blockedApps", SettingValue::Strings(vec!["a".into()]), SettingValue::Strings(vec!["b".into()]), SettingValue::Strings(vec!["c".into()])), ("allowedApps", SettingValue::Strings(vec!["a".into(), "b".into(), "c".into()]), SettingValue::Strings(vec!["b".into(), "c".into(), "d".into()]), SettingValue::Strings(vec!["c".into(), "b".into()])), ]; for (key, a, b, c) in cases { let ab = merge_settings(key, &a, &b).unwrap(); assert_eq!(ab, merge_settings(key, &b, &a).unwrap(), "commutativity {key}"); assert_eq!(merge_settings(key, &a, &a).unwrap(), a, "idempotence {key}"); assert_eq!(merge_settings(key, &ab, &c).unwrap(), merge_settings(key, &a, &merge_settings(key, &b, &c).unwrap()).unwrap(), "associativity {key}"); }
    }
    #[rustfmt::skip]
    #[test]
    fn allowlist_empty_intersection_conflicts() {
        let error = merge_settings("allowedApps", &SettingValue::Strings(vec!["a".into()]), &SettingValue::Strings(vec!["b".into()])).unwrap_err(); assert!(error.message.contains("empty"));
    }
    #[rustfmt::skip]
    #[test]
    fn non_join_rules_report_conflicts() {
        let a = SettingValue::Json(serde_json::json!({"start": "02:00"})); let b = SettingValue::Json(serde_json::json!({"start": "03:00"})); assert!(merge_settings("updates.freezePeriods", &a, &b).is_err()); assert_eq!(merge_settings("updates.freezePeriods", &a, &a).unwrap(), a);
    }
    #[rustfmt::skip]
    #[test]
    fn wifi_conflicts_on_same_identity_with_different_config() {
        let one = SettingValue::Networks(vec![WifiNetwork { ssid: "corp".into(), security: "WPA2".into(), config: serde_json::json!({"password": "a"}) }]); let two = SettingValue::Networks(vec![WifiNetwork { ssid: "corp".into(), security: "WPA2".into(), config: serde_json::json!({"password": "b"}) }]); assert!(merge_settings("wifi.networks", &one, &two).is_err());
    }
}
