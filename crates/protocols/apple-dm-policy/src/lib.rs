//! Apple device management policy logic: profile validation, conditions,
//! declaration compilation and content tokens. Contains no I/O.

use std::fmt;
use std::str::FromStr;

#[cfg(feature = "validation")]
use mttx_domain::{Issue, Sha256};
use serde::{Deserialize, Serialize};

pub const MAX_PROFILE_BYTES: usize = 1024 * 1024;

/// An Apple operating system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase", try_from = "String")]
pub enum Os {
    Macos,
    Ios,
    Ipados,
    Tvos,
    Visionos,
}

impl TryFrom<String> for Os {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        Self::parse(&value)
    }
}

impl Os {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Ios => "ios",
            Self::Ipados => "ipados",
            Self::Tvos => "tvos",
            Self::Visionos => "visionos",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "macos" | "macosx" | "mac os x" => Ok(Self::Macos),
            "ios" => Ok(Self::Ios),
            "ipados" => Ok(Self::Ipados),
            "tvos" => Ok(Self::Tvos),
            "visionos" => Ok(Self::Visionos),
            other => Err(format!(
                "unknown operating system '{other}'; expected one of macos, ios, ipados, tvos, visionos"
            )),
        }
    }

    pub fn from_product_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "macos" | "mac os x" | "macos x" => Some(Self::Macos),
            "ios" | "iphone os" => Some(Self::Ios),
            "ipados" => Some(Self::Ipados),
            "tvos" | "apple tv" => Some(Self::Tvos),
            "visionos" | "xros" => Some(Self::Visionos),
            _ => None,
        }
    }
}

impl fmt::Display for Os {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Os {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    Eq,
    Ne,
    Ge,
    Gt,
    Le,
    Lt,
}

impl Operator {
    fn symbol(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Ge => ">=",
            Self::Gt => ">",
            Self::Le => "<=",
            Self::Lt => "<",
        }
    }
}

/// A version constraint such as `>= 14, < 18`. Parsed where it enters the system,
/// so a value of this type always has at least one well-formed clause.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[cfg_attr(feature = "specta", specta(type = String))]
#[serde(try_from = "String", into = "String")]
pub struct VersionConstraint {
    clauses: Vec<(Operator, Vec<u64>)>,
}

impl VersionConstraint {
    pub fn parse(value: &str) -> Result<Self, String> {
        let mut clauses = Vec::new();
        for raw in value.split(',') {
            let clause = raw.trim();
            if clause.is_empty() {
                return Err("empty version constraint clause".to_owned());
            }
            let (operator, rest) = if let Some(rest) = clause.strip_prefix(">=") {
                (Operator::Ge, rest)
            } else if let Some(rest) = clause.strip_prefix("<=") {
                (Operator::Le, rest)
            } else if let Some(rest) = clause.strip_prefix("!=") {
                (Operator::Ne, rest)
            } else if let Some(rest) = clause.strip_prefix("==") {
                (Operator::Eq, rest)
            } else if let Some(rest) = clause.strip_prefix('>') {
                (Operator::Gt, rest)
            } else if let Some(rest) = clause.strip_prefix('<') {
                (Operator::Lt, rest)
            } else if let Some(rest) = clause.strip_prefix('=') {
                (Operator::Eq, rest)
            } else {
                (Operator::Eq, clause)
            };
            let version = parse_version(rest.trim())
                .ok_or_else(|| format!("invalid version '{rest}' in constraint '{value}'"))?;
            clauses.push((operator, version));
        }
        if clauses.is_empty() {
            return Err("version constraint must not be empty".to_owned());
        }
        Ok(Self { clauses })
    }

    pub fn matches(&self, version: &str) -> bool {
        parse_version(version).is_some_and(|actual| self.holds(&actual))
    }

    /// Whether some version strictly below `version` satisfies the constraint.
    pub fn admits_below(&self, version: &str) -> bool {
        self.admits_beside(version, true)
    }

    /// Whether some version at or above `version` satisfies the constraint.
    pub fn admits_at_or_above(&self, version: &str) -> bool {
        self.admits_beside(version, false)
    }

    fn holds(&self, actual: &[u64]) -> bool {
        self.clauses.iter().all(|(operator, expected)| {
            let ordering = compare_versions(actual, expected);
            match operator {
                Operator::Eq => ordering == std::cmp::Ordering::Equal,
                Operator::Ne => ordering != std::cmp::Ordering::Equal,
                Operator::Ge => ordering != std::cmp::Ordering::Less,
                Operator::Gt => ordering == std::cmp::Ordering::Greater,
                Operator::Le => ordering != std::cmp::Ordering::Greater,
                Operator::Lt => ordering == std::cmp::Ordering::Less,
            }
        })
    }

    /// Whether a version on one side of `version` satisfies the constraint. The
    /// constraint's versions and `version` split the line into points and gaps;
    /// membership is the same everywhere inside one of them, and every gap holds
    /// a witness, so one candidate per piece on that side decides the question.
    fn admits_beside(&self, version: &str, below: bool) -> bool {
        let Some(target) = parse_version(version) else {
            return false;
        };
        let mut points: Vec<Vec<u64>> = self
            .clauses
            .iter()
            .map(|(_, expected)| expected.clone())
            .collect();
        points.push(target.clone());
        points.sort_by(|a, b| compare_versions(a, b));
        points.dedup_by(|a, b| compare_versions(a.as_slice(), b.as_slice()).is_eq());
        let beside = |point: &[u64]| {
            let ordering = compare_versions(point, &target);
            if below {
                ordering == std::cmp::Ordering::Less
            } else {
                ordering != std::cmp::Ordering::Less
            }
        };
        let mut candidates: Vec<Vec<u64>> = points
            .iter()
            .filter(|point| beside(point))
            .cloned()
            .collect();
        for pair in points.windows(2) {
            let (low, high) = (&pair[0], &pair[1]);
            let inside = if below {
                compare_versions(high, &target) != std::cmp::Ordering::Greater
            } else {
                compare_versions(low, &target) != std::cmp::Ordering::Less
            };
            if inside {
                candidates.push(between(low, high));
            }
        }
        let edge = if below {
            points.first().and_then(|lowest| below_witness(lowest))
        } else {
            points.last().map(|highest| above_witness(highest))
        };
        candidates.extend(edge);
        candidates.iter().any(|candidate| self.holds(candidate))
    }
}

impl FromStr for VersionConstraint {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl TryFrom<String> for VersionConstraint {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        Self::parse(&value)
    }
}

impl From<VersionConstraint> for String {
    fn from(constraint: VersionConstraint) -> Self {
        constraint.to_string()
    }
}

impl fmt::Display for VersionConstraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let clauses: Vec<String> = self
            .clauses
            .iter()
            .map(|(operator, version)| {
                let version: Vec<String> = version.iter().map(u64::to_string).collect();
                format!("{} {}", operator.symbol(), version.join("."))
            })
            .collect();
        f.write_str(&clauses.join(", "))
    }
}

fn parse_version(value: &str) -> Option<Vec<u64>> {
    if value.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for part in value.split('.') {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        parts.push(digits.parse::<u64>().ok()?);
    }
    Some(parts)
}

/// A version strictly between `low` and `high`, which must be distinct.
fn between(low: &[u64], high: &[u64]) -> Vec<u64> {
    let width = low.len().max(high.len()) + 1;
    let mut witness = low.to_vec();
    witness.resize(width, 0);
    witness.push(1);
    witness
}

/// A version strictly below `point`, when one exists.
fn below_witness(point: &[u64]) -> Option<Vec<u64>> {
    let index = point.iter().position(|part| *part > 0)?;
    let mut witness = point[..index].to_vec();
    witness.push(point[index] - 1);
    Some(witness)
}

/// A version strictly above `point`.
fn above_witness(point: &[u64]) -> Vec<u64> {
    let mut witness = point.to_vec();
    witness.push(1);
    witness
}

fn compare_versions(left: &[u64], right: &[u64]) -> std::cmp::Ordering {
    let len = left.len().max(right.len());
    for index in 0..len {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        match a.cmp(&b) {
            std::cmp::Ordering::Equal => continue,
            ordering => return ordering,
        }
    }
    std::cmp::Ordering::Equal
}

/// Conditions that decide whether a policy applies to a device.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct PolicyConditions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<VersionConstraint>,
}

/// Facts reported by a device. Used only to choose policies, never for
/// authorisation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFacts {
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub os_version: Option<String>,
    #[serde(default)]
    pub product_name: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub serial_number: Option<String>,
    #[serde(default)]
    pub udid: Option<String>,
}

impl DeviceFacts {
    pub fn os_value(&self) -> Option<Os> {
        self.os
            .as_deref()
            .and_then(|value| Os::parse(value).ok())
            .or_else(|| self.product_name.as_deref().and_then(Os::from_product_name))
    }

    pub fn matches(&self, conditions: &PolicyConditions) -> bool {
        if let Some(required) = conditions.os
            && self.os_value() != Some(required)
        {
            return false;
        }
        if let Some(constraint) = &conditions.os_version {
            let Some(version) = self.os_version.as_deref() else {
                return false;
            };
            if !constraint.matches(version) {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ApplePolicyKind {
    Profile,
    /// An Apple profile written as YAML. Its bytes are the YAML text until the
    /// server compiles them into a configuration profile.
    YamlProfile,
    Declaration,
    Certificate,
}

#[cfg(feature = "validation")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileInfo {
    pub display_name: Option<String>,
    pub identifier: Option<String>,
    pub is_signed: bool,
}

#[cfg(feature = "validation")]
/// Validate a configuration profile. Parses unsigned plists and CMS-signed
/// profiles, enforces the size limit and rejects `com.apple.mdm` payloads.
pub fn validate_profile(bytes: &[u8]) -> Result<ProfileInfo, Vec<Issue>> {
    if bytes.len() > MAX_PROFILE_BYTES {
        return Err(vec![Issue::error(
            "profile-too-large",
            "",
            format!(
                "profile is {} bytes; the limit is {MAX_PROFILE_BYTES} bytes",
                bytes.len()
            ),
        )]);
    }
    if bytes.is_empty() {
        return Err(vec![invalid_profile("profile is empty")]);
    }

    let (plist_bytes, is_signed) = match parse_plist(bytes) {
        Some(value) => (value, false),
        None => match apple_certs::cms_signed_data_content(bytes) {
            Ok(Some(content)) => match parse_plist(&content) {
                Some(value) => (value, true),
                None => {
                    return Err(vec![invalid_profile(
                        "signed profile does not contain a valid plist",
                    )]);
                }
            },
            _ => {
                return Err(vec![invalid_profile(
                    "profile is not a valid plist or CMS-signed plist",
                )]);
            }
        },
    };

    let Some(root) = plist_bytes.as_dictionary() else {
        return Err(vec![invalid_profile("profile root must be a dictionary")]);
    };

    let is_mdm = |dict: &plist::Dictionary| {
        dict.get("PayloadType").and_then(|value| value.as_string()) == Some("com.apple.mdm")
    };
    let content_has_mdm = match root.get("PayloadContent") {
        Some(plist::Value::Array(items)) => items
            .iter()
            .any(|item| item.as_dictionary().is_some_and(is_mdm)),
        Some(plist::Value::Dictionary(dict)) => is_mdm(dict),
        _ => false,
    };
    if is_mdm(root) || content_has_mdm {
        return Err(vec![Issue::error(
            "profile-mdm-payload",
            "",
            "profiles must not contain a com.apple.mdm payload",
        )]);
    }

    Ok(ProfileInfo {
        display_name: root
            .get("PayloadDisplayName")
            .and_then(|v| v.as_string())
            .map(str::to_owned),
        identifier: root
            .get("PayloadIdentifier")
            .and_then(|v| v.as_string())
            .map(str::to_owned),
        is_signed,
    })
}

#[cfg(feature = "validation")]
fn invalid_profile(message: &str) -> Issue {
    Issue::error("profile-invalid", "", message)
}

#[cfg(feature = "validation")]
fn parse_plist(bytes: &[u8]) -> Option<plist::Value> {
    plist::from_bytes::<plist::Value>(bytes).ok()
}

#[cfg(feature = "validation")]
/// Validate a PEM certificate asset.
pub fn validate_certificate(bytes: &[u8]) -> Result<(), Issue> {
    let invalid = |message: String| Issue::error("policy-invalid-certificate", "", message);
    let text = std::str::from_utf8(bytes)
        .map_err(|_| invalid("certificate must be UTF-8 PEM text".to_owned()))?;
    let certs = apple_certs::Certificate::parse_pem_chain(text)
        .map_err(|error| invalid(format!("invalid certificate: {error}")))?;
    if certs.len() != 1 {
        return Err(invalid(format!(
            "certificate must contain exactly one PEM certificate, found {}",
            certs.len()
        )));
    }
    Ok(())
}

#[cfg(feature = "validation")]
/// A custom declaration loaded from a configuration file.
#[derive(Clone, Debug, PartialEq)]
pub struct DeclarationSource {
    pub ty: String,
    pub payload: serde_json::Value,
}

#[cfg(feature = "validation")]
/// Validate a custom declaration document. Accepts JSON or YAML with `Type`
/// (or `type`) and `Payload` (or `payload`).
pub fn validate_declaration(bytes: &[u8]) -> Result<DeclarationSource, Issue> {
    let invalid = |message: String| Issue::error("policy-invalid-declaration", "", message);
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(json_error) => serde_norway::from_slice::<serde_json::Value>(bytes)
            .map_err(|_| invalid(format!("declaration must be JSON or YAML: {json_error}")))?,
    };
    let object = value
        .as_object()
        .ok_or_else(|| invalid("declaration must be an object".to_owned()))?;
    let ty = object
        .get("Type")
        .or_else(|| object.get("type"))
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid("declaration requires a non-empty Type string".to_owned()))?;
    let payload = object
        .get("Payload")
        .or_else(|| object.get("payload"))
        .cloned()
        .ok_or_else(|| invalid("declaration requires a Payload".to_owned()))?;
    Ok(DeclarationSource {
        ty: ty.to_owned(),
        payload,
    })
}

#[cfg(feature = "validation")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompiledDeclaration {
    pub identifier: String,
    pub server_token: String,
    #[serde(rename = "Type")]
    pub ty: String,
    #[serde(rename = "Payload")]
    pub payload: serde_json::Value,
}

#[cfg(feature = "validation")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompiledAsset {
    pub identifier: String,
    pub data: Vec<u8>,
    pub content_type: String,
    /// The DDM asset declaration, when the asset is declared in the manifest.
    pub declaration: Option<CompiledDeclaration>,
}

#[cfg(feature = "validation")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompiledPolicy {
    pub source: String,
    pub kind: ApplePolicyKind,
    pub declaration: CompiledDeclaration,
    pub asset: Option<CompiledAsset>,
}

#[cfg(feature = "validation")]
/// Stable declaration identifier derived from the policy source path.
pub fn declaration_identifier(source: &str) -> String {
    let hash = Sha256::from_bytes(source.as_bytes());
    format!("app.mattrax.policy.{}", &hash.as_hex()[..32])
}

#[cfg(feature = "validation")]
/// Stable asset identifier derived from the policy source path.
pub fn asset_identifier(source: &str) -> String {
    format!("{}.asset", declaration_identifier(source))
}

#[cfg(feature = "validation")]
fn canonical_json(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                out.push_str(&canonical_json(&map[key]));
            }
            out.push('}');
            out
        }
        serde_json::Value::Array(items) => {
            let mut out = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_json(item));
            }
            out.push(']');
            out
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// The kind of a declaration in a device's manifest, as the DDM path names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclarationKind {
    Activation,
    Asset,
    Configuration,
    Management,
}

impl FromStr for DeclarationKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        match value {
            "activation" => Ok(Self::Activation),
            "asset" => Ok(Self::Asset),
            "configuration" => Ok(Self::Configuration),
            "management" => Ok(Self::Management),
            other => Err(format!("unknown declaration kind '{other}'")),
        }
    }
}

#[cfg(feature = "validation")]
const DEVICE_INFORMATION_ACTIVATION_ID: &str = "DAAF574F-36D4-4089-B2E3-D2008B65D5BE";
#[cfg(feature = "validation")]
const DEVICE_INFORMATION_ACTIVATION_SERVER_TOKEN: &str = "660CF896-1647-4FAD-B8A8-7A2190B5B554";
#[cfg(feature = "validation")]
const DEVICE_INFORMATION_CONFIGURATION_ID: &str = "13DE3EE0-D5A8-46E9-B967-27E56A4D918F";
#[cfg(feature = "validation")]
const DEVICE_INFORMATION_CONFIGURATION_SERVER_TOKEN: &str = "9A1D3F6C-4C2B-4E8F-9D5A-7B3E1C2F4A6B";
#[cfg(feature = "validation")]
const DEVICE_INFORMATION_STATUS_ITEMS: &[&str] = &[
    "device.identifier.serial-number",
    "device.identifier.udid",
    "device.model.family",
    "device.model.identifier",
    "device.model.marketing-name",
    "device.model.number",
    "device.operating-system.build-version",
    "device.operating-system.family",
    "device.operating-system.marketing-name",
    "device.operating-system.supervised",
    "device.operating-system.supplemental.build-version",
    "device.operating-system.supplemental.extra-version",
    "device.operating-system.version",
    "device.power.battery-health",
    "diskmanagement.filevault.enabled",
    "management.client-capabilities",
    "management.declarations",
];
#[cfg(feature = "validation")]
const MANAGEMENT_DECLARATION_ID: &str = "F8C4C3A1-2B6E-4D7F-A9E5-3C8B7D9E2F4A";
#[cfg(feature = "validation")]
const POLICIES_ACTIVATION_ID: &str = "app.mattrax.activation";

#[cfg(feature = "validation")]
/// The activation every Apple device receives, which installs the device
/// information configuration.
fn device_information_activation() -> CompiledDeclaration {
    CompiledDeclaration {
        identifier: DEVICE_INFORMATION_ACTIVATION_ID.to_owned(),
        server_token: DEVICE_INFORMATION_ACTIVATION_SERVER_TOKEN.to_owned(),
        ty: "com.apple.activation.simple".to_owned(),
        payload: serde_json::json!({
            "StandardConfigurations": [DEVICE_INFORMATION_CONFIGURATION_ID],
        }),
    }
}

#[cfg(feature = "validation")]
/// The device information configuration, which subscribes to the status items
/// Mattrax reads from every device.
fn device_information_configuration() -> CompiledDeclaration {
    CompiledDeclaration {
        identifier: DEVICE_INFORMATION_CONFIGURATION_ID.to_owned(),
        server_token: DEVICE_INFORMATION_CONFIGURATION_SERVER_TOKEN.to_owned(),
        ty: "com.apple.configuration.management.status-subscriptions".to_owned(),
        payload: serde_json::json!({
            "StatusItems": DEVICE_INFORMATION_STATUS_ITEMS
                .iter()
                .map(|name| serde_json::json!({"Name": name}))
                .collect::<Vec<_>>(),
        }),
    }
}

#[cfg(feature = "validation")]
/// The activation that installs the policy configurations, whose token covers
/// exactly those configurations.
fn policies_activation(configurations: &[CompiledDeclaration]) -> CompiledDeclaration {
    let pairs: Vec<(String, String)> = configurations
        .iter()
        .map(|declaration| {
            (
                declaration.identifier.clone(),
                declaration.server_token.clone(),
            )
        })
        .collect();
    CompiledDeclaration {
        identifier: POLICIES_ACTIVATION_ID.to_owned(),
        server_token: manifest_token(&pairs).as_hex().to_owned(),
        ty: "com.apple.activation.simple".to_owned(),
        payload: serde_json::json!({
            "StandardConfigurations": configurations
                .iter()
                .map(|declaration| declaration.identifier.clone())
                .collect::<Vec<_>>(),
        }),
    }
}

#[cfg(feature = "validation")]
/// The organisation information every managed device is given.
fn management_declaration(tenant_name: &str, origin: &str) -> CompiledDeclaration {
    make_declaration(
        MANAGEMENT_DECLARATION_ID.to_owned(),
        "com.apple.management.organization-info",
        serde_json::json!({
            "Name": tenant_name,
            "Email": "",
            "URL": origin,
        }),
        &[],
    )
}

#[cfg(feature = "validation")]
fn content_token(ty: &str, payload: &serde_json::Value, extra: &[u8]) -> String {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(ty.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(canonical_json(payload).as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(extra);
    Sha256::from_bytes(&bytes).as_hex().to_owned()
}

#[cfg(feature = "validation")]
fn make_declaration(
    identifier: String,
    ty: &str,
    payload: serde_json::Value,
    extra: &[u8],
) -> CompiledDeclaration {
    CompiledDeclaration {
        identifier,
        server_token: content_token(ty, &payload, extra),
        ty: ty.to_owned(),
        payload,
    }
}

#[cfg(feature = "validation")]
/// Compile one Apple policy into a content-addressed declaration (and asset).
/// For profiles, `bytes` must already be the final bytes to serve (signed if
/// the deployment wanted signing). When `validate` is false, profiles and
/// certificates are compiled without the checks in `validate_profile` and
/// `validate_certificate`. Declarations always need their `Type` and `Payload`.
pub fn compile_policy(
    source: &str,
    kind: ApplePolicyKind,
    bytes: &[u8],
    origin: &str,
    validate: bool,
) -> Result<CompiledPolicy, Vec<Issue>> {
    let identifier = declaration_identifier(source);
    let asset_id = asset_identifier(source);
    let origin = origin.trim_end_matches('/');
    let make_asset = |identifier: String, content_type: &str, declaration| CompiledAsset {
        identifier,
        data: bytes.to_vec(),
        content_type: content_type.to_owned(),
        declaration,
    };
    let (declaration, asset) = match kind {
        ApplePolicyKind::Profile => {
            if validate {
                validate_profile(bytes)?;
            }
            let payload = serde_json::json!({
                "ProfileURL": format!("{origin}/mdm/apple/assets/{asset_id}"),
                "Authentication": { "Type": "MDM" },
            });
            let declaration =
                make_declaration(identifier, "com.apple.configuration.legacy", payload, bytes);
            let asset = make_asset(asset_id, "application/x-apple-aspen-config", None);
            (declaration, Some(asset))
        }
        ApplePolicyKind::Certificate => {
            if validate {
                validate_certificate(bytes).map_err(|issue| vec![issue])?;
            }
            let payload = serde_json::json!({
                "CredentialAssetReference": asset_id,
            });
            let declaration = make_declaration(
                identifier,
                "com.apple.configuration.security.certificate",
                payload,
                bytes,
            );
            let asset_payload = serde_json::json!({
                "Reference": {
                    "DataURL": format!("{origin}/mdm/apple/assets/{asset_id}"),
                    "ContentType": "application/pem",
                    "Hash-SHA-256": Sha256::from_bytes(bytes).as_hex(),
                    "Size": bytes.len(),
                }
            });
            let asset_declaration = make_declaration(
                asset_id.clone(),
                "com.apple.asset.credential.certificate",
                asset_payload,
                bytes,
            );
            let asset = make_asset(asset_id, "application/pem", Some(asset_declaration));
            (declaration, Some(asset))
        }
        ApplePolicyKind::YamlProfile => {
            return Err(vec![Issue::error(
                "internal-error",
                "",
                "a YAML profile must be compiled into a configuration profile before it is compiled into a declaration",
            )]);
        }
        ApplePolicyKind::Declaration => {
            let source_doc = validate_declaration(bytes).map_err(|issue| vec![issue])?;
            let declaration = make_declaration(identifier, &source_doc.ty, source_doc.payload, &[]);
            (declaration, None)
        }
    };
    Ok(CompiledPolicy {
        source: source.to_owned(),
        kind,
        declaration,
        asset,
    })
}

#[cfg(feature = "validation")]
/// Compute the manifest token from declaration identifiers and server tokens.
fn manifest_token(declarations: &[(String, String)]) -> Sha256 {
    let mut entries: Vec<String> = declarations
        .iter()
        .map(|(identifier, token)| format!("{identifier}:{token}"))
        .collect();
    entries.sort();
    let joined = entries.join("|");
    Sha256::from_bytes(joined.as_bytes())
}

#[cfg(feature = "validation")]
/// A policy a device matches: its configuration, and the declaration of its asset if it has one.
pub struct ManagedPolicy {
    pub configuration: CompiledDeclaration,
    pub asset: Option<CompiledDeclaration>,
}

#[cfg(feature = "validation")]
/// The declarations a device's management channel serves, in manifest order, and the token
/// over them.
pub struct ManagementSet {
    pub declarations: Vec<(DeclarationKind, CompiledDeclaration)>,
    pub token: Sha256,
}

#[cfg(feature = "validation")]
/// The management set for a device that matches `policies`: device information, each
/// policy's configuration and asset, an activation covering the configurations when there
/// are any, and the organisation information.
pub fn management_set(
    tenant_name: &str,
    origin: &str,
    policies: &[ManagedPolicy],
) -> ManagementSet {
    let mut declarations = vec![
        (DeclarationKind::Activation, device_information_activation()),
        (
            DeclarationKind::Configuration,
            device_information_configuration(),
        ),
    ];
    let mut configurations = Vec::new();
    for policy in policies {
        configurations.push(policy.configuration.clone());
        declarations.push((DeclarationKind::Configuration, policy.configuration.clone()));
        if let Some(asset) = &policy.asset {
            declarations.push((DeclarationKind::Asset, asset.clone()));
        }
    }
    if !configurations.is_empty() {
        declarations.push((
            DeclarationKind::Activation,
            policies_activation(&configurations),
        ));
    }
    declarations.push((
        DeclarationKind::Management,
        management_declaration(tenant_name, origin),
    ));
    let token = manifest_token(
        &declarations
            .iter()
            .map(|(_, declaration)| {
                (
                    declaration.identifier.clone(),
                    declaration.server_token.clone(),
                )
            })
            .collect::<Vec<_>>(),
    );
    ManagementSet {
        declarations,
        token,
    }
}

#[cfg(all(test, feature = "validation"))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn profile_plist(payload_type: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>PayloadContent</key><array><dict>
    <key>PayloadType</key><string>com.apple.wifi.managed</string>
  </dict></array>
  <key>PayloadDisplayName</key><string>Wi-Fi</string>
  <key>PayloadIdentifier</key><string>com.acme.wifi</string>
  <key>PayloadType</key><string>Configuration</string>
  <key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABC</string>
  <key>PayloadVersion</key><integer>1</integer>
  {payload_type}
</dict></plist>"#
        )
        .into_bytes()
    }

    #[test]
    fn version_constraints() {
        let constraint = VersionConstraint::parse(">= 14, < 18").expect("valid");
        assert!(constraint.matches("14"));
        assert!(constraint.matches("17.5.1"));
        assert!(!constraint.matches("13.9"));
        assert!(!constraint.matches("18.0"));
        assert!(!constraint.matches("not-a-version"));
        assert!(
            VersionConstraint::parse(">= 17")
                .expect("valid")
                .matches("17.0.1")
        );
        assert!(
            VersionConstraint::parse("!= 15.1")
                .expect("valid")
                .matches("15.2")
        );
        assert!(VersionConstraint::parse(">= 14, < 18").is_ok());
        assert!(VersionConstraint::parse("").is_err());
        assert!(VersionConstraint::parse(">= banana").is_err());
        assert!(VersionConstraint::parse(">= 14,").is_err());
    }

    #[test]
    fn conditions_match_device_facts() {
        let conditions = PolicyConditions {
            os: Some(Os::Ios),
            os_version: Some(VersionConstraint::parse(">= 17").expect("valid")),
        };
        let mut facts = DeviceFacts {
            os: Some("ios".to_owned()),
            os_version: Some("17.4".to_owned()),
            ..Default::default()
        };
        assert!(facts.matches(&conditions));
        facts.os_version = Some("16.7".to_owned());
        assert!(!facts.matches(&conditions));
        facts.os = Some("macos".to_owned());
        assert!(!facts.matches(&conditions));
        assert!(DeviceFacts::default().matches(&PolicyConditions::default()));
        assert!(
            serde_json::from_value::<PolicyConditions>(serde_json::json!({"os": "plan9"})).is_err()
        );
        assert!(
            serde_json::from_value::<PolicyConditions>(serde_json::json!({"os_version": "nope"}))
                .is_err()
        );
    }

    fn constraint_text(clauses: &[(usize, u8, u8)]) -> String {
        const OPERATORS: [&str; 7] = ["", "==", "!=", ">=", ">", "<=", "<"];
        clauses
            .iter()
            .map(|(operator, major, minor)| {
                format!("{}{major}.{minor}", OPERATORS[operator % OPERATORS.len()])
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn clauses_from(bytes: &[u8]) -> Vec<(usize, u8, u8)> {
        (0..bytes.len() / 3)
            .map(|index| {
                let clause = &bytes[index * 3..index * 3 + 3];
                (usize::from(clause[0]), clause[1], clause[2])
            })
            .collect()
    }

    #[tear_pbt::test]
    fn version_constraint_text_round_trips(bytes: Vec<u8>) {
        let clauses = clauses_from(&bytes);
        if clauses.is_empty() {
            return;
        }
        let constraint = VersionConstraint::parse(&constraint_text(&clauses)).expect("valid");
        assert_eq!(
            VersionConstraint::parse(&constraint.to_string()),
            Ok(constraint)
        );
    }

    #[tear_pbt::test]
    fn version_constraint_matches_like_the_reference(bytes: Vec<u8>) {
        if bytes.len() < 3 {
            return;
        }
        let clauses = clauses_from(&bytes[3..]);
        if clauses.is_empty() {
            return;
        }
        let version: Vec<u64> = bytes[..3].iter().map(|part| u64::from(*part)).collect();
        let constraint = VersionConstraint::parse(&constraint_text(&clauses)).expect("valid");
        let expected = clauses.iter().all(|(operator, major, minor)| {
            reference_holds(
                ["", "==", "!=", ">=", ">", "<=", "<"][operator % 7],
                &version,
                &[u64::from(*major), u64::from(*minor)],
            )
        });
        let actual = version
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".");
        assert_eq!(
            constraint.matches(&actual),
            expected,
            "{actual} against {constraint}"
        );
    }

    fn small_versions() -> Vec<Vec<u64>> {
        let mut versions = Vec::new();
        for length in 1..=3u32 {
            for index in 0..8usize.pow(length) {
                versions.push(
                    (0..length)
                        .map(|digit| ((index / 8usize.pow(digit)) % 8) as u64)
                        .collect(),
                );
            }
        }
        versions
    }

    #[tear_pbt::test]
    fn admits_beside_matches_brute_force(bytes: Vec<u8>) {
        if bytes.len() < 5 {
            return;
        }
        let target: Vec<u64> = bytes[..2].iter().map(|part| u64::from(part % 4)).collect();
        let clauses: Vec<(usize, u8, u8)> = clauses_from(&bytes[2..])
            .into_iter()
            .map(|(operator, major, minor)| (operator, major % 4, minor % 4))
            .collect();
        let constraint = VersionConstraint::parse(&constraint_text(&clauses)).expect("valid");
        let rendered = target
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".");
        let versions = small_versions();
        let below = versions.iter().any(|version| {
            compare_versions(version, &target) == std::cmp::Ordering::Less
                && constraint.holds(version)
        });
        let at_or_above = versions.iter().any(|version| {
            compare_versions(version, &target) != std::cmp::Ordering::Less
                && constraint.holds(version)
        });
        assert_eq!(
            constraint.admits_below(&rendered),
            below,
            "below {rendered} for {constraint}"
        );
        assert_eq!(
            constraint.admits_at_or_above(&rendered),
            at_or_above,
            "at or above {rendered} for {constraint}"
        );
    }

    /// Versions compare component by component, with missing components as zero.
    fn reference_holds(operator: &str, actual: &[u64], expected: &[u64]) -> bool {
        let width = actual.len().max(expected.len());
        let padded = |version: &[u64]| {
            let mut padded = version.to_vec();
            padded.resize(width, 0);
            padded
        };
        let (actual, expected) = (padded(actual), padded(expected));
        match operator {
            "" | "==" => actual == expected,
            "!=" => actual != expected,
            ">=" => actual >= expected,
            ">" => actual > expected,
            "<=" => actual <= expected,
            _ => actual < expected,
        }
    }

    #[test]
    fn profile_validation_rejects_mdm_and_large_profiles() {
        let info = validate_profile(&profile_plist("")).expect("valid profile");
        assert_eq!(info.display_name.as_deref(), Some("Wi-Fi"));
        assert_eq!(info.identifier.as_deref(), Some("com.acme.wifi"));
        assert!(!info.is_signed);

        let mdm = String::from_utf8(profile_plist(""))
            .unwrap()
            .replace("com.apple.wifi.managed", "com.apple.mdm");
        assert!(validate_profile(mdm.as_bytes()).is_err());

        let too_large = vec![b'a'; MAX_PROFILE_BYTES + 1];
        let issues = validate_profile(&too_large).expect_err("too large");
        assert_eq!(issues[0].code, "profile-too-large");
    }

    #[test]
    fn declarations_and_certificates_validate() {
        let declaration =
            br#"{"Type":"com.apple.configuration.custom","Payload":{"Enabled":true}}"#;
        let parsed = validate_declaration(declaration).expect("valid declaration");
        assert_eq!(parsed.ty, "com.apple.configuration.custom");
        assert_eq!(parsed.payload["Enabled"], serde_json::json!(true));
        assert!(validate_declaration(b"{}").is_err());

        let root = apple_certs::APPLE_ROOT_CA;
        assert!(validate_certificate(root.as_bytes()).is_ok());
        assert!(validate_certificate(b"not a cert").is_err());
    }

    #[test]
    fn compiles_policies_and_manifest_tokens() {
        let profile = profile_plist("");
        let compiled = compile_policy(
            "policies/wifi.mobileconfig",
            ApplePolicyKind::Profile,
            &profile,
            "https://mattrax.test",
            true,
        )
        .expect("compile profile");
        assert_eq!(compiled.declaration.ty, "com.apple.configuration.legacy");
        assert_eq!(
            compiled.declaration.payload["Authentication"]["Type"],
            serde_json::json!("MDM")
        );
        assert!(
            compiled.declaration.payload["ProfileURL"]
                .as_str()
                .unwrap_or_default()
                .starts_with("https://mattrax.test/mdm/apple/assets/")
        );
        assert!(compiled.asset.is_some());

        let declaration =
            br#"{"Type":"com.apple.configuration.custom","Payload":{"Enabled":true}}"#;
        let compiled_decl = compile_policy(
            "policies/custom.json",
            ApplePolicyKind::Declaration,
            declaration,
            "https://mattrax.test",
            true,
        )
        .expect("compile declaration");
        assert_eq!(
            compiled_decl.declaration.ty,
            "com.apple.configuration.custom"
        );
        assert!(compiled_decl.asset.is_none());

        let cert = compile_policy(
            "policies/root.pem",
            ApplePolicyKind::Certificate,
            apple_certs::APPLE_ROOT_CA.as_bytes(),
            "https://mattrax.test",
            true,
        )
        .expect("compile certificate");
        assert_eq!(
            compiled_cert_ty(&cert),
            "com.apple.configuration.security.certificate"
        );
        assert_eq!(
            cert.asset
                .as_ref()
                .and_then(|asset| asset.declaration.as_ref())
                .map(|declaration| declaration.ty.as_str()),
            Some("com.apple.asset.credential.certificate")
        );

        let a = manifest_token(&[("a".to_owned(), "1".to_owned())]);
        let b = manifest_token(&[("a".to_owned(), "1".to_owned())]);
        let c = manifest_token(&[("a".to_owned(), "2".to_owned())]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.as_hex().len(), 64);
    }

    #[test]
    fn unvalidated_policies_skip_profile_and_certificate_checks() {
        let mdm = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>PayloadContent</key><array><dict>
    <key>PayloadType</key><string>com.apple.mdm</string>
  </dict></array>
</dict></plist>"#;
        let origin = "https://mattrax.test";
        assert!(
            compile_policy(
                "policies/mdm.mobileconfig",
                ApplePolicyKind::Profile,
                mdm,
                origin,
                true
            )
            .is_err()
        );
        let profile = compile_policy(
            "policies/mdm.mobileconfig",
            ApplePolicyKind::Profile,
            mdm,
            origin,
            false,
        )
        .expect("unvalidated profile compiles");
        assert_eq!(profile.asset.expect("asset").data, mdm);

        let not_a_cert = b"not a cert";
        assert!(
            compile_policy(
                "policies/root.pem",
                ApplePolicyKind::Certificate,
                not_a_cert,
                origin,
                true
            )
            .is_err()
        );
        let cert = compile_policy(
            "policies/root.pem",
            ApplePolicyKind::Certificate,
            not_a_cert,
            origin,
            false,
        )
        .expect("unvalidated certificate compiles");
        let asset = cert.asset.expect("asset");
        assert_eq!(asset.data, not_a_cert);
        assert_eq!(
            asset.declaration.expect("asset declaration").payload["Reference"]["Size"],
            serde_json::json!(not_a_cert.len())
        );

        assert!(
            compile_policy(
                "policies/custom.json",
                ApplePolicyKind::Declaration,
                b"{}",
                origin,
                false
            )
            .is_err()
        );
    }

    fn compiled_cert_ty(compiled: &CompiledPolicy) -> &str {
        &compiled.declaration.ty
    }
}
