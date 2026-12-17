//! Apple device management policy logic: profile validation, conditions,
//! declaration compilation and content tokens. Contains no I/O.

use std::fmt;
use std::str::FromStr;

#[cfg(feature = "validation")]
use mttx_domain::Sha256;
use serde::{Deserialize, Serialize};

pub const MAX_PROFILE_BYTES: usize = 1024 * 1024;

// ---------------------------------------------------------------------------
// Conditions
// ---------------------------------------------------------------------------

/// An Apple operating system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Macos,
    Ios,
    Ipados,
    Tvos,
    Visionos,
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

/// A version constraint such as `>= 14, < 18`.
#[derive(Clone, Debug, PartialEq, Eq)]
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
        let Some(actual) = parse_version(version) else {
            return false;
        };
        self.clauses.iter().all(|(operator, expected)| {
            let ordering = compare_versions(&actual, expected);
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
}

impl FromStr for VersionConstraint {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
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
#[serde(deny_unknown_fields)]
pub struct PolicyConditions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
}

impl PolicyConditions {
    /// Parse conditions from already extracted string fields.
    pub fn parse(os: Option<&str>, os_version: Option<&str>) -> Result<Self, String> {
        let os = match os {
            Some(value) => Some(Os::parse(value)?),
            None => None,
        };
        let os_version = match os_version {
            Some(value) => {
                VersionConstraint::parse(value)?;
                Some(value.to_owned())
            }
            None => None,
        };
        Ok(Self { os, os_version })
    }

    pub fn version_constraint(&self) -> Result<Option<VersionConstraint>, String> {
        self.os_version
            .as_deref()
            .map(VersionConstraint::parse)
            .transpose()
    }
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
            let Ok(constraint) = VersionConstraint::parse(constraint) else {
                return false;
            };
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

// ---------------------------------------------------------------------------
// Policy kinds and content validation
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplePolicyKind {
    Profile,
    Declaration,
    Certificate,
}

impl ApplePolicyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Declaration => "declaration",
            Self::Certificate => "certificate",
        }
    }
}

impl fmt::Display for ApplePolicyKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ApplePolicyKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "profile" => Ok(Self::Profile),
            "declaration" => Ok(Self::Declaration),
            "certificate" => Ok(Self::Certificate),
            other => Err(format!(
                "unknown Apple policy kind '{other}'; expected profile, declaration or certificate"
            )),
        }
    }
}

#[cfg(feature = "validation")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileIssue {
    pub code: &'static str,
    pub message: String,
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
pub fn validate_profile(bytes: &[u8]) -> Result<ProfileInfo, Vec<ProfileIssue>> {
    if bytes.len() > MAX_PROFILE_BYTES {
        return Err(vec![ProfileIssue {
            code: "profile-too-large",
            message: format!(
                "profile is {} bytes; the limit is {MAX_PROFILE_BYTES} bytes",
                bytes.len()
            ),
        }]);
    }
    if bytes.is_empty() {
        return Err(vec![ProfileIssue {
            code: "invalid-profile",
            message: "profile is empty".to_owned(),
        }]);
    }

    let (plist_bytes, is_signed) = match parse_plist(bytes) {
        Some(value) => (value, false),
        None => match apple_certs::cms_signed_data_content(bytes) {
            Ok(Some(content)) => match parse_plist(&content) {
                Some(value) => (value, true),
                None => {
                    return Err(vec![ProfileIssue {
                        code: "invalid-profile",
                        message: "signed profile does not contain a valid plist".to_owned(),
                    }]);
                }
            },
            _ => {
                return Err(vec![ProfileIssue {
                    code: "invalid-profile",
                    message: "profile is not a valid plist or CMS-signed plist".to_owned(),
                }]);
            }
        },
    };

    let Some(root) = plist_bytes.as_dictionary() else {
        return Err(vec![ProfileIssue {
            code: "invalid-profile",
            message: "profile root must be a dictionary".to_owned(),
        }]);
    };

    let mut issues = Vec::new();
    let payload_type = root.get("PayloadType").and_then(|v| v.as_string());
    if let Some(ty) = payload_type
        && ty == "com.apple.mdm"
    {
        issues.push(ProfileIssue {
            code: "mdm-payload",
            message: "profiles must not contain a com.apple.mdm payload".to_owned(),
        });
    }
    if let Some(content) = root.get("PayloadContent") {
        match content {
            plist::Value::Array(items) => {
                for item in items {
                    if item
                        .as_dictionary()
                        .and_then(|dict| dict.get("PayloadType"))
                        .and_then(|value| value.as_string())
                        == Some("com.apple.mdm")
                    {
                        issues.push(ProfileIssue {
                            code: "mdm-payload",
                            message: "profiles must not contain a com.apple.mdm payload".to_owned(),
                        });
                        break;
                    }
                }
            }
            plist::Value::Dictionary(dict) => {
                if dict.get("PayloadType").and_then(|value| value.as_string())
                    == Some("com.apple.mdm")
                {
                    issues.push(ProfileIssue {
                        code: "mdm-payload",
                        message: "profiles must not contain a com.apple.mdm payload".to_owned(),
                    });
                }
            }
            _ => {}
        }
    }
    if !issues.is_empty() {
        return Err(issues);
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
fn parse_plist(bytes: &[u8]) -> Option<plist::Value> {
    plist::from_bytes::<plist::Value>(bytes).ok()
}

#[cfg(feature = "validation")]
/// Validate a PEM certificate asset.
pub fn validate_certificate(bytes: &[u8]) -> Result<(), String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| "certificate must be UTF-8 PEM text".to_owned())?;
    let certs = apple_certs::Certificate::parse_pem_chain(text)
        .map_err(|error| format!("invalid certificate: {error}"))?;
    if certs.len() != 1 {
        return Err(format!(
            "certificate must contain exactly one PEM certificate, found {}",
            certs.len()
        ));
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
pub fn validate_declaration(bytes: &[u8]) -> Result<DeclarationSource, String> {
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(json_error) => match serde_norway::from_slice::<serde_json::Value>(bytes) {
            Ok(value) => value,
            Err(_) => {
                return Err(format!("declaration must be JSON or YAML: {json_error}"));
            }
        },
    };
    let object = value
        .as_object()
        .ok_or_else(|| "declaration must be an object".to_owned())?;
    let ty = object
        .get("Type")
        .or_else(|| object.get("type"))
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "declaration requires a non-empty Type string".to_owned())?;
    let payload = object
        .get("Payload")
        .or_else(|| object.get("payload"))
        .cloned()
        .ok_or_else(|| "declaration requires a Payload".to_owned())?;
    Ok(DeclarationSource {
        ty: ty.to_owned(),
        payload,
    })
}

// ---------------------------------------------------------------------------
// Declaration compilation
// ---------------------------------------------------------------------------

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
/// Compile one Apple policy into a content-addressed declaration (and asset).
/// For profiles, `bytes` must already be the final bytes to serve (signed if
/// the deployment wanted signing).
pub fn compile_policy(
    source: &str,
    kind: ApplePolicyKind,
    bytes: &[u8],
    origin: &str,
) -> Result<CompiledPolicy, String> {
    let identifier = declaration_identifier(source);
    let asset_id = asset_identifier(source);
    let origin = origin.trim_end_matches('/');
    match kind {
        ApplePolicyKind::Profile => {
            validate_profile(bytes).map_err(|issues| {
                issues
                    .into_iter()
                    .map(|issue| issue.message)
                    .collect::<Vec<_>>()
                    .join("; ")
            })?;
            let payload = serde_json::json!({
                "ProfileURL": format!("{origin}/mdm/apple/assets/{asset_id}"),
                "Authentication": { "Type": "MDM" },
            });
            let server_token = content_token("com.apple.configuration.legacy", &payload, bytes);
            let declaration = CompiledDeclaration {
                identifier,
                server_token,
                ty: "com.apple.configuration.legacy".to_owned(),
                payload,
            };
            let asset = CompiledAsset {
                identifier: asset_id,
                data: bytes.to_vec(),
                content_type: "application/x-apple-aspen-config".to_owned(),
                declaration: None,
            };
            Ok(CompiledPolicy {
                source: source.to_owned(),
                kind,
                declaration,
                asset: Some(asset),
            })
        }
        ApplePolicyKind::Certificate => {
            validate_certificate(bytes)?;
            let payload = serde_json::json!({
                "CredentialAssetReference": asset_id,
            });
            let server_token = content_token(
                "com.apple.configuration.security.certificate",
                &payload,
                bytes,
            );
            let declaration = CompiledDeclaration {
                identifier,
                server_token,
                ty: "com.apple.configuration.security.certificate".to_owned(),
                payload,
            };
            let asset_payload = serde_json::json!({
                "Reference": {
                    "DataURL": format!("{origin}/mdm/apple/assets/{asset_id}"),
                    "ContentType": "application/pem",
                    "Hash-SHA-256": Sha256::from_bytes(bytes).as_hex(),
                    "Size": bytes.len(),
                }
            });
            let asset_token = content_token(
                "com.apple.asset.credential.certificate",
                &asset_payload,
                bytes,
            );
            let asset = CompiledAsset {
                identifier: asset_id.clone(),
                data: bytes.to_vec(),
                content_type: "application/pem".to_owned(),
                declaration: Some(CompiledDeclaration {
                    identifier: asset_id,
                    server_token: asset_token,
                    ty: "com.apple.asset.credential.certificate".to_owned(),
                    payload: asset_payload,
                }),
            };
            Ok(CompiledPolicy {
                source: source.to_owned(),
                kind,
                declaration,
                asset: Some(asset),
            })
        }
        ApplePolicyKind::Declaration => {
            let source_doc = validate_declaration(bytes)?;
            let server_token = content_token(&source_doc.ty, &source_doc.payload, &[]);
            let declaration = CompiledDeclaration {
                identifier,
                server_token,
                ty: source_doc.ty,
                payload: source_doc.payload,
            };
            Ok(CompiledPolicy {
                source: source.to_owned(),
                kind,
                declaration,
                asset: None,
            })
        }
    }
}

#[cfg(feature = "validation")]
/// Compute the manifest token from declaration identifiers and server tokens.
pub fn manifest_token(declarations: &[(String, String)]) -> String {
    let mut entries: Vec<String> = declarations
        .iter()
        .map(|(identifier, token)| format!("{identifier}:{token}"))
        .collect();
    entries.sort();
    let joined = entries.join("|");
    Sha256::from_bytes(joined.as_bytes()).as_hex().to_owned()
}

#[cfg(all(test, feature = "validation"))]
mod tests {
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
        let conditions = PolicyConditions::parse(Some("ios"), Some(">= 17")).expect("valid");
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
        assert!(PolicyConditions::parse(Some("plan9"), None).is_err());
        assert!(PolicyConditions::parse(None, Some("nope")).is_err());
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
        assert_eq!(a.len(), 64);
    }

    fn compiled_cert_ty(compiled: &CompiledPolicy) -> &str {
        &compiled.declaration.ty
    }
}
