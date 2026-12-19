//! The Android management setting registry.
//!
//! Every setting has an explicit scope, supported management modes, minimum
//! API level, capability requirement, releasability, disruptiveness and a
//! merge rule. The server uses the registry to validate and preview policies;
//! the engine is the only place that turns a setting into DPM actions.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a device is managed by Mattrax.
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

/// Where a setting applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Applies to the whole device (device owner).
    Device,
    /// Applies to the managed profile or user.
    Profile,
    /// Valid in both scopes.
    Both,
}

/// The broad area a setting belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingArea {
    DeviceRestrictions,
    PasswordsBiometrics,
    EncryptionStorage,
    Connectivity,
    WorkProfile,
    AppRestrictionsPermissions,
    Updates,
    Kiosk,
    Wifi,
    VpnProxy,
    Certificates,
    DelegatedGrants,
    Management,
}

/// The shape of a setting's value.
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

/// The explicit rule for combining two active values of a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeRule {
    /// A restrictive `true` value beats `false`.
    FlagTrueWins,
    /// The smaller value is more restrictive.
    Minimum,
    /// The larger value is more restrictive.
    Maximum,
    /// The most restrictive enum value by declared rank wins.
    EnumRank,
    /// Values must be equal; differing values conflict.
    EqualOrConflict,
    /// Union of sets.
    Union,
    /// Union keyed by (`ssid`, `security`); differing config for one network conflicts.
    WifiUnion,
    /// Union of (package, scope) grants.
    GrantUnion,
    /// Intersection of allowlists; an empty intersection is a conflict.
    IntersectNonEmpty,
    /// Map union where differing values for the same key conflict.
    MapConflict,
}

/// Metadata for one registry setting.
#[derive(Clone, Debug)]
pub struct SettingSpec {
    pub key: &'static str,
    pub area: SettingArea,
    pub kind: SettingKind,
    pub scope: Scope,
    pub modes: &'static [ManagementMode],
    pub min_api: u32,
    pub releasable: bool,
    pub disruptive: bool,
    pub requires_capability: Option<&'static str>,
    pub merge: MergeRule,
    /// Ordered enum values from least to most restrictive.
    pub values: &'static [&'static str],
    /// Allowed numeric range for `UInt`.
    pub range: Option<(u64, u64)>,
    pub description: &'static str,
}

const BOTH: &[ManagementMode] = &[ManagementMode::DeviceOwner, ManagementMode::WorkProfile];
const DO: &[ManagementMode] = &[ManagementMode::DeviceOwner];
const PO: &[ManagementMode] = &[ManagementMode::WorkProfile];

macro_rules! spec {
    ($key:literal, $area:ident, $kind:ident, $scope:ident, $modes:expr, $api:literal, $rel:literal, $disrupt:literal, $cap:expr, $merge:ident, $values:expr, $range:expr, $desc:literal) => {
        SettingSpec {
            key: $key,
            area: SettingArea::$area,
            kind: SettingKind::$kind,
            scope: Scope::$scope,
            modes: $modes,
            min_api: $api,
            releasable: $rel,
            disruptive: $disrupt,
            requires_capability: $cap,
            merge: MergeRule::$merge,
            values: $values,
            range: $range,
            description: $desc,
        }
    };
}

static REGISTRY: &[SettingSpec] = &[
    // Device restrictions
    spec!(
        "cameraDisabled",
        DeviceRestrictions,
        Bool,
        Both,
        BOTH,
        14,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable the device cameras."
    ),
    spec!(
        "statusBarDisabled",
        DeviceRestrictions,
        Bool,
        Device,
        DO,
        23,
        true,
        true,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable the status bar."
    ),
    spec!(
        "usbFileTransferDisabled",
        DeviceRestrictions,
        Bool,
        Both,
        BOTH,
        12,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable USB file transfer."
    ),
    spec!(
        "bluetoothDisabled",
        DeviceRestrictions,
        Bool,
        Device,
        DO,
        18,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable Bluetooth."
    ),
    spec!(
        "wifiDisabled",
        DeviceRestrictions,
        Bool,
        Device,
        DO,
        18,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable Wi-Fi."
    ),
    spec!(
        "tetheringDisabled",
        DeviceRestrictions,
        Bool,
        Device,
        DO,
        28,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable tethering and hotspot."
    ),
    spec!(
        "keyguardDisabledFeatures",
        DeviceRestrictions,
        Strings,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        Union,
        &[],
        None,
        "Keyguard features to disable."
    ),
    // Passwords and biometrics
    spec!(
        "passwords.minimumLength",
        PasswordsBiometrics,
        UInt,
        Both,
        BOTH,
        14,
        true,
        false,
        None,
        Maximum,
        &[],
        Some((4, 64)),
        "Minimum password length."
    ),
    spec!(
        "passwords.quality",
        PasswordsBiometrics,
        Enum,
        Both,
        BOTH,
        14,
        true,
        false,
        None,
        EnumRank,
        &[
            "UNSPECIFIED",
            "SOMETHING",
            "NUMERIC",
            "ALPHABETIC",
            "ALPHANUMERIC",
            "COMPLEX"
        ],
        None,
        "Required password quality."
    ),
    spec!(
        "passwords.expirationTimeout",
        PasswordsBiometrics,
        UInt,
        Both,
        BOTH,
        14,
        true,
        false,
        None,
        Minimum,
        &[],
        Some((60, 31_536_000)),
        "Password expiry in seconds; shorter is stricter."
    ),
    spec!(
        "passwords.historyLength",
        PasswordsBiometrics,
        UInt,
        Both,
        BOTH,
        14,
        true,
        false,
        None,
        Maximum,
        &[],
        Some((0, 100)),
        "Number of previous passwords remembered."
    ),
    spec!(
        "passwords.maxFailedAttempts",
        PasswordsBiometrics,
        UInt,
        Both,
        BOTH,
        14,
        true,
        false,
        None,
        Minimum,
        &[],
        Some((1, 100)),
        "Failed attempts before lockout."
    ),
    spec!(
        "biometrics.disabled",
        PasswordsBiometrics,
        Bool,
        Both,
        BOTH,
        16,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable biometric authentication."
    ),
    // Encryption and storage
    spec!(
        "encryptionPolicy",
        EncryptionStorage,
        Enum,
        Both,
        BOTH,
        21,
        false,
        true,
        None,
        EnumRank,
        &["ENABLED", "REQUIRED"],
        None,
        "Storage encryption requirement."
    ),
    spec!(
        "storage.failedPasswordWipe",
        EncryptionStorage,
        UInt,
        Both,
        BOTH,
        14,
        true,
        false,
        None,
        Minimum,
        &[],
        Some((1, 100)),
        "Failed passwords before wiping data."
    ),
    spec!(
        "storage.disableDownload",
        EncryptionStorage,
        Bool,
        Both,
        BOTH,
        14,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable downloads in managed context."
    ),
    // Connectivity
    spec!(
        "connectivity.usbFileTransferDisabled",
        Connectivity,
        Bool,
        Both,
        BOTH,
        12,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable USB file transfer (connectivity area)."
    ),
    spec!(
        "connectivity.bluetoothDisabled",
        Connectivity,
        Bool,
        Device,
        DO,
        18,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable Bluetooth (connectivity area)."
    ),
    spec!(
        "connectivity.wifiDisabled",
        Connectivity,
        Bool,
        Device,
        DO,
        18,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable Wi-Fi (connectivity area)."
    ),
    // Work profile
    spec!(
        "workProfile.passwordQuality",
        WorkProfile,
        Enum,
        Profile,
        PO,
        24,
        true,
        false,
        None,
        EnumRank,
        &[
            "UNSPECIFIED",
            "SOMETHING",
            "NUMERIC",
            "ALPHABETIC",
            "ALPHANUMERIC",
            "COMPLEX"
        ],
        None,
        "Work profile password quality."
    ),
    spec!(
        "workProfile.passwordExpirationTimeout",
        WorkProfile,
        UInt,
        Profile,
        PO,
        24,
        true,
        false,
        None,
        Minimum,
        &[],
        Some((60, 31_536_000)),
        "Work profile password expiry in seconds."
    ),
    spec!(
        "workProfile.maximumFailedPasswordsForWipe",
        WorkProfile,
        UInt,
        Profile,
        PO,
        24,
        true,
        false,
        None,
        Minimum,
        &[],
        Some((1, 100)),
        "Work profile failed passwords before wipe."
    ),
    spec!(
        "workProfile.crossProfileDataSharingDisabled",
        WorkProfile,
        Bool,
        Device,
        DO,
        28,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Disable cross-profile data sharing."
    ),
    // App restrictions and permissions
    spec!(
        "appRestrictions",
        AppRestrictionsPermissions,
        Map,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        MapConflict,
        &[],
        None,
        "Managed application configuration keyed by package and key."
    ),
    spec!(
        "allowedApps",
        AppRestrictionsPermissions,
        Strings,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        IntersectNonEmpty,
        &[],
        None,
        "Allowlisted packages; intersected across policies."
    ),
    spec!(
        "blockedApps",
        AppRestrictionsPermissions,
        Strings,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        Union,
        &[],
        None,
        "Blocked packages; unioned across policies."
    ),
    spec!(
        "permissions.deny",
        AppRestrictionsPermissions,
        Strings,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        Union,
        &[],
        None,
        "Denied permissions keyed by package.permission."
    ),
    spec!(
        "permissions.grant",
        AppRestrictionsPermissions,
        Strings,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        IntersectNonEmpty,
        &[],
        None,
        "Explicitly granted permissions; intersected across policies."
    ),
    // Update controls
    spec!(
        "updates.freezePeriods",
        Updates,
        Json,
        Device,
        DO,
        24,
        false,
        true,
        None,
        EqualOrConflict,
        &[],
        None,
        "OS update freeze periods; schedules cannot differ."
    ),
    spec!(
        "updates.installWindow",
        Updates,
        Json,
        Device,
        DO,
        24,
        false,
        true,
        None,
        EqualOrConflict,
        &[],
        None,
        "OS update install window; schedules cannot differ."
    ),
    // Kiosk controls
    spec!(
        "kiosk.allowedPackages",
        Kiosk,
        Strings,
        Device,
        DO,
        21,
        true,
        true,
        None,
        IntersectNonEmpty,
        &[],
        None,
        "Kiosk allowlisted packages; intersected across policies."
    ),
    spec!(
        "kiosk.lockTask",
        Kiosk,
        Bool,
        Device,
        DO,
        21,
        true,
        true,
        None,
        FlagTrueWins,
        &[],
        None,
        "Enable lock task kiosk mode."
    ),
    // Wi-Fi configurations
    spec!(
        "wifi.networks",
        Wifi,
        Networks,
        Both,
        BOTH,
        21,
        false,
        false,
        None,
        WifiUnion,
        &[],
        None,
        "Wi-Fi network configurations keyed by SSID and security."
    ),
    // Always-on VPN and global HTTP proxy
    spec!(
        "vpn.alwaysOn",
        VpnProxy,
        Json,
        Device,
        DO,
        24,
        false,
        false,
        None,
        EqualOrConflict,
        &[],
        None,
        "Always-on VPN configuration; one per device."
    ),
    spec!(
        "proxy.global",
        VpnProxy,
        Json,
        Both,
        BOTH,
        21,
        false,
        false,
        None,
        EqualOrConflict,
        &[],
        None,
        "Global HTTP proxy configuration; one per scope."
    ),
    // CA certificates
    spec!(
        "certificates.caCertificates",
        Certificates,
        Strings,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        Union,
        &[],
        None,
        "Installed CA certificate anchors; unioned across policies."
    ),
    // Delegated DPM grants
    spec!(
        "delegatedGrants",
        DelegatedGrants,
        Grants,
        Device,
        DO,
        26,
        true,
        false,
        None,
        GrantUnion,
        &[],
        None,
        "Delegated DPM (package, scope) grants; unioned across policies."
    ),
    // Management declaration settings
    spec!(
        "management.maximumSyncIntervalMinutes",
        Management,
        UInt,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        Minimum,
        &[],
        Some((1, 10_080)),
        "Maximum interval between sync attempts."
    ),
    spec!(
        "management.requireStrongBox",
        Management,
        Bool,
        Both,
        BOTH,
        28,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Require StrongBox-backed device keys."
    ),
    spec!(
        "management.playIntegrityEnabled",
        Management,
        Bool,
        Both,
        BOTH,
        21,
        true,
        false,
        Some("play_services"),
        FlagTrueWins,
        &[],
        None,
        "Enable Play Integrity checks where Play Services is present."
    ),
    spec!(
        "management.userUnenrollDisabled",
        Management,
        Bool,
        Both,
        BOTH,
        21,
        true,
        false,
        None,
        FlagTrueWins,
        &[],
        None,
        "Prevent the device user from unenrolling from the Mattrax app; allowed when unset."
    ),
];

/// The complete setting registry.
pub fn registry() -> &'static [SettingSpec] {
    REGISTRY
}

/// Look up a registry setting by canonical key.
pub fn get(key: &str) -> Option<&'static SettingSpec> {
    REGISTRY.iter().find(|spec| spec.key == key)
}

/// Normalise flat aliases and area-grouped names to canonical registry keys.
pub fn normalize_key(key: &str) -> Option<String> {
    let key = key.trim();
    let canonical = match key {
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
    if get(canonical).is_some() {
        Some(canonical.to_owned())
    } else {
        None
    }
}

/// A typed policy setting value.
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
            Self::Strings(values) => serde_json::json!(values),
            Self::Networks(networks) => serde_json::to_value(networks).unwrap_or(Value::Null),
            Self::Grants(grants) => serde_json::to_value(grants).unwrap_or(Value::Null),
            Self::Map(map) => Value::Object(map.clone().into_iter().collect()),
            Self::Json(value) => value.clone(),
        }
    }
}

/// One Wi-Fi network configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiNetwork {
    pub ssid: String,
    pub security: String,
    #[serde(default)]
    pub config: Value,
}

/// One delegated DPM grant.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DelegatedGrant {
    pub package: String,
    pub scope: String,
}

/// A conflict detected when merging two setting values.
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

impl SettingSpec {
    pub fn supported_in(&self, mode: ManagementMode, sdk_int: u32) -> bool {
        self.modes.contains(&mode) && sdk_int >= self.min_api
    }

    /// Parse and validate a raw JSON value against this setting's kind.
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
                    && (number < min || number > max)
                {
                    return Err(format!("must be between {min} and {max}"));
                }
                Ok(SettingValue::UInt(number))
            }
            SettingKind::Strings => {
                let array = value
                    .as_array()
                    .ok_or_else(|| "expected an array of strings".to_owned())?;
                let mut strings = Vec::new();
                for item in array {
                    let text = item
                        .as_str()
                        .ok_or_else(|| "expected an array of strings".to_owned())?;
                    if text.is_empty() {
                        return Err("entries must not be empty".to_owned());
                    }
                    strings.push(text.to_owned());
                }
                strings.sort();
                strings.dedup();
                Ok(SettingValue::Strings(strings))
            }
            SettingKind::Networks => {
                let array = value
                    .as_array()
                    .ok_or_else(|| "expected an array of Wi-Fi networks".to_owned())?;
                let mut networks = Vec::new();
                for item in array {
                    let network: WifiNetwork = serde_json::from_value(item.clone())
                        .map_err(|error| format!("invalid Wi-Fi network: {error}"))?;
                    if network.ssid.is_empty() || network.security.is_empty() {
                        return Err("Wi-Fi networks need ssid and security".to_owned());
                    }
                    networks.push(network);
                }
                networks.sort_by(|a, b| (&a.ssid, &a.security).cmp(&(&b.ssid, &b.security)));
                Ok(SettingValue::Networks(networks))
            }
            SettingKind::Grants => {
                let array = value
                    .as_array()
                    .ok_or_else(|| "expected an array of delegated grants".to_owned())?;
                let mut grants = Vec::new();
                for item in array {
                    let grant: DelegatedGrant = serde_json::from_value(item.clone())
                        .map_err(|error| format!("invalid delegated grant: {error}"))?;
                    if grant.package.is_empty() || grant.scope.is_empty() {
                        return Err("delegated grants need package and scope".to_owned());
                    }
                    grants.push(grant);
                }
                grants.sort();
                grants.dedup();
                Ok(SettingValue::Grants(grants))
            }
            SettingKind::Map => {
                let object = value
                    .as_object()
                    .ok_or_else(|| "expected an object".to_owned())?;
                let mut map = BTreeMap::new();
                for (key, value) in object {
                    if key.is_empty() {
                        return Err("keys must not be empty".to_owned());
                    }
                    map.insert(key.clone(), value.clone());
                }
                Ok(SettingValue::Map(map))
            }
            SettingKind::Json if !value.is_null() => Ok(SettingValue::Json(value.clone())),
            SettingKind::Json => Err("expected a non-null value".to_owned()),
        }
    }
}

/// Merge two active values of a setting using its registered merge rule.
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
            (SettingValue::Strings(a), SettingValue::Strings(b)) => {
                let mut merged: BTreeSet<String> = a.iter().cloned().collect();
                merged.extend(b.iter().cloned());
                Ok(SettingValue::Strings(merged.into_iter().collect()))
            }
            _ => Err(mismatched("string sets")),
        },
        MergeRule::IntersectNonEmpty => match (left, right) {
            (SettingValue::Strings(a), SettingValue::Strings(b)) => {
                let mut merged: Vec<String> = a
                    .iter()
                    .filter(|value| b.contains(value))
                    .cloned()
                    .collect();
                merged.sort();
                merged.dedup();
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
            (SettingValue::Grants(a), SettingValue::Grants(b)) => {
                let merged: BTreeSet<DelegatedGrant> = a.iter().chain(b).cloned().collect();
                Ok(SettingValue::Grants(merged.into_iter().collect()))
            }
            _ => Err(mismatched("delegated grant lists")),
        },
        MergeRule::MapConflict => match (left, right) {
            (SettingValue::Map(a), SettingValue::Map(b)) => {
                let mut merged = a.clone();
                for (key, value) in b {
                    if let Some(existing) = merged.get(key)
                        && existing != value
                    {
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

    #[test]
    fn every_setting_has_a_declared_classification() {
        for spec in registry() {
            assert!(!spec.description.is_empty(), "{}", spec.key);
            assert!(!spec.modes.is_empty(), "{}", spec.key);
            assert!(normalize_key(spec.key).is_some());
            // The audit requires every setting to be classified into a rule.
            let _ = spec.merge;
        }
    }

    #[test]
    fn joins_are_commutative_associative_and_idempotent() {
        let cases: Vec<(&str, SettingValue, SettingValue, SettingValue)> = vec![
            (
                "cameraDisabled",
                SettingValue::Bool(false),
                SettingValue::Bool(true),
                SettingValue::Bool(true),
            ),
            (
                "passwords.minimumLength",
                SettingValue::UInt(6),
                SettingValue::UInt(10),
                SettingValue::UInt(14),
            ),
            (
                "passwords.expirationTimeout",
                SettingValue::UInt(3600),
                SettingValue::UInt(600),
                SettingValue::UInt(1800),
            ),
            (
                "blockedApps",
                SettingValue::Strings(vec!["a".into()]),
                SettingValue::Strings(vec!["b".into()]),
                SettingValue::Strings(vec!["c".into()]),
            ),
            (
                "allowedApps",
                SettingValue::Strings(vec!["a".into(), "b".into(), "c".into()]),
                SettingValue::Strings(vec!["b".into(), "c".into(), "d".into()]),
                SettingValue::Strings(vec!["c".into(), "b".into()]),
            ),
        ];
        for (key, a, b, c) in cases {
            let ab = merge_settings(key, &a, &b).unwrap();
            let ba = merge_settings(key, &b, &a).unwrap();
            assert_eq!(ab, ba, "commutativity {key}");
            assert_eq!(merge_settings(key, &a, &a).unwrap(), a, "idempotence {key}");
            let ab_c = merge_settings(key, &ab, &c).unwrap();
            let a_bc = merge_settings(key, &a, &merge_settings(key, &b, &c).unwrap()).unwrap();
            assert_eq!(ab_c, a_bc, "associativity {key}");
        }
    }

    #[test]
    fn allowlist_empty_intersection_conflicts() {
        let error = merge_settings(
            "allowedApps",
            &SettingValue::Strings(vec!["a".into()]),
            &SettingValue::Strings(vec!["b".into()]),
        )
        .unwrap_err();
        assert!(error.message.contains("empty"));
    }

    #[test]
    fn non_join_rules_report_conflicts() {
        let a = SettingValue::Json(serde_json::json!({"start": "02:00"}));
        let b = SettingValue::Json(serde_json::json!({"start": "03:00"}));
        assert!(merge_settings("updates.freezePeriods", &a, &b).is_err());
        assert_eq!(merge_settings("updates.freezePeriods", &a, &a).unwrap(), a);
    }

    #[test]
    fn wifi_conflicts_on_same_identity_with_different_config() {
        let one = SettingValue::Networks(vec![WifiNetwork {
            ssid: "corp".into(),
            security: "WPA2".into(),
            config: serde_json::json!({"password": "a"}),
        }]);
        let two = SettingValue::Networks(vec![WifiNetwork {
            ssid: "corp".into(),
            security: "WPA2".into(),
            config: serde_json::json!({"password": "b"}),
        }]);
        assert!(merge_settings("wifi.networks", &one, &two).is_err());
    }
}
