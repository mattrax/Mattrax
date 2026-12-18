#[cfg(feature = "validation")]
use mttx_domain::Sha256;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
pub const MAX_PROFILE_BYTES: usize = 1024 * 1024;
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
        let value = value.trim().to_ascii_lowercase();
        let os = match value.as_str() {
            "macos" | "macosx" | "mac os x" => Self::Macos,
            "ios" => Self::Ios,
            "ipados" => Self::Ipados,
            "tvos" => Self::Tvos,
            "visionos" => Self::Visionos,
            other => {
                return Err(format!(
                    "unknown operating system '{other}'; expected one of macos, ios, ipados, tvos, visionos"
                ));
            }
        };
        Ok(os)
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionConstraint {
    clauses: Vec<(Operator, Vec<u64>)>,
}
impl VersionConstraint {
    pub fn parse(value: &str) -> Result<Self, String> {
        const OPERATORS: &[(&str, Operator)] = &[
            (">=", Operator::Ge),
            ("<=", Operator::Le),
            ("!=", Operator::Ne),
            ("==", Operator::Eq),
            (">", Operator::Gt),
            ("<", Operator::Lt),
            ("=", Operator::Eq),
        ];
        let mut clauses = Vec::new();
        for raw in value.split(',') {
            let clause = raw.trim();
            if clause.is_empty() {
                return Err("empty version constraint clause".to_owned());
            }
            let (operator, rest) = OPERATORS
                .iter()
                .find_map(|(prefix, operator)| {
                    clause.strip_prefix(prefix).map(|rest| (*operator, rest))
                })
                .unwrap_or((Operator::Eq, clause));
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
    value
        .split('.')
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                None
            } else {
                digits.parse::<u64>().ok()
            }
        })
        .collect()
}
fn compare_versions(left: &[u64], right: &[u64]) -> std::cmp::Ordering {
    for index in 0..left.len().max(right.len()) {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        match a.cmp(&b) {
            std::cmp::Ordering::Equal => continue,
            ordering => return ordering,
        }
    }
    std::cmp::Ordering::Equal
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyConditions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
}
impl PolicyConditions {
    pub fn parse(os: Option<&str>, os_version: Option<&str>) -> Result<Self, String> {
        let os = os.map(Os::parse).transpose()?;
        let os_version = os_version
            .map(|value| -> Result<String, String> {
                VersionConstraint::parse(value)?;
                Ok(value.to_owned())
            })
            .transpose()?;
        Ok(Self { os, os_version })
    }
}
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
        let os_ok = conditions
            .os
            .is_none_or(|required| self.os_value() == Some(required));
        let version_ok = match &conditions.os_version {
            None => true,
            Some(text) => VersionConstraint::parse(text)
                .ok()
                .zip(self.os_version.as_deref())
                .is_some_and(|(constraint, version)| constraint.matches(version)),
        };
        os_ok && version_ok
    }
}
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
fn profile_error(code: &'static str, message: impl Into<String>) -> ProfileIssue {
    ProfileIssue {
        code,
        message: message.into(),
    }
}
#[cfg(feature = "validation")]
pub fn validate_profile(bytes: &[u8]) -> Result<ProfileInfo, Vec<ProfileIssue>> {
    let invalid = |message: &str| Err(vec![profile_error("invalid-profile", message)]);
    if bytes.len() > MAX_PROFILE_BYTES {
        return Err(vec![profile_error(
            "profile-too-large",
            format!(
                "profile is {} bytes; the limit is {MAX_PROFILE_BYTES} bytes",
                bytes.len()
            ),
        )]);
    }
    if bytes.is_empty() {
        return invalid("profile is empty");
    }
    let (plist_bytes, is_signed) = match parse_plist(bytes) {
        Some(value) => (value, false),
        None => match apple_certs::cms_signed_data_content(bytes) {
            Ok(Some(content)) => match parse_plist(&content) {
                Some(value) => (value, true),
                None => return invalid("signed profile does not contain a valid plist"),
            },
            _ => return invalid("profile is not a valid plist or CMS-signed plist"),
        },
    };
    let Some(root) = plist_bytes.as_dictionary() else {
        return invalid("profile root must be a dictionary");
    };
    let is_mdm = |value: &plist::Value| {
        value
            .as_dictionary()
            .and_then(|dict| dict.get("PayloadType"))
            .and_then(|value| value.as_string())
            == Some("com.apple.mdm")
    };
    let mut issues = Vec::new();
    let mdm = || {
        profile_error(
            "mdm-payload",
            "profiles must not contain a com.apple.mdm payload",
        )
    };
    if root.get("PayloadType").and_then(|v| v.as_string()) == Some("com.apple.mdm") {
        issues.push(mdm());
    }
    if let Some(content) = root.get("PayloadContent") {
        let contains = match content {
            plist::Value::Array(items) => items.iter().any(is_mdm),
            value => is_mdm(value),
        };
        if contains {
            issues.push(mdm());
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
#[derive(Clone, Debug, PartialEq)]
pub struct DeclarationSource {
    pub ty: String,
    pub payload: serde_json::Value,
}
#[cfg(feature = "validation")]
pub fn validate_declaration(bytes: &[u8]) -> Result<DeclarationSource, String> {
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(json_error) => match serde_norway::from_slice::<serde_json::Value>(bytes) {
            Ok(value) => value,
            Err(_) => return Err(format!("declaration must be JSON or YAML: {json_error}")),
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
pub fn declaration_identifier(source: &str) -> String {
    let hash = Sha256::from_bytes(source.as_bytes());
    format!("app.mattrax.policy.{}", &hash.as_hex()[..32])
}
#[cfg(feature = "validation")]
pub fn asset_identifier(source: &str) -> String {
    format!("{}.asset", declaration_identifier(source))
}
#[cfg(feature = "validation")]
fn canonical_json(value: &serde_json::Value) -> String {
    fn sort(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => serde_json::Value::Object(
                map.iter()
                    .map(|(key, value)| (key.clone(), sort(value)))
                    .collect(),
            ),
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.iter().map(sort).collect())
            }
            other => other.clone(),
        }
    }
    serde_json::to_string(&sort(value)).unwrap_or_default()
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
pub fn compile_policy(
    source: &str,
    kind: ApplePolicyKind,
    bytes: &[u8],
    origin: &str,
) -> Result<CompiledPolicy, String> {
    let identifier = declaration_identifier(source);
    let asset_id = asset_identifier(source);
    let origin = origin.trim_end_matches('/');
    let (declaration, asset) = match kind {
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
            let declaration =
                make_declaration(identifier, "com.apple.configuration.legacy", payload, bytes);
            let asset = CompiledAsset {
                identifier: asset_id,
                data: bytes.to_vec(),
                content_type: "application/x-apple-aspen-config".to_owned(),
                declaration: None,
            };
            (declaration, Some(asset))
        }
        ApplePolicyKind::Certificate => {
            validate_certificate(bytes)?;
            let payload = serde_json::json!({ "CredentialAssetReference": asset_id });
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
            let asset = CompiledAsset {
                identifier: asset_id.clone(),
                data: bytes.to_vec(),
                content_type: "application/pem".to_owned(),
                declaration: Some(make_declaration(
                    asset_id,
                    "com.apple.asset.credential.certificate",
                    asset_payload,
                    bytes,
                )),
            };
            (declaration, Some(asset))
        }
        ApplePolicyKind::Declaration => {
            let source_doc = validate_declaration(bytes)?;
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
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn profile_plist(payload_type: &str) -> Vec<u8> {
        format!(r#"<?xml version="1.0" encoding="UTF-8"?>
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
</dict></plist>"#).into_bytes()
    }
    #[rustfmt::skip]
    #[test]
    fn version_constraints() {
        let constraint = VersionConstraint::parse(">= 14, < 18").expect("valid"); assert!(constraint.matches("14") && constraint.matches("17.5.1")); assert!(!constraint.matches("13.9") && !constraint.matches("18.0")); assert!(!constraint.matches("not-a-version")); assert!(VersionConstraint::parse(">= 17").expect("valid").matches("17.0.1")); assert!(VersionConstraint::parse("!= 15.1").expect("valid").matches("15.2")); assert!(VersionConstraint::parse(">= 14, < 18").is_ok()); assert!(VersionConstraint::parse("").is_err() && VersionConstraint::parse(">= banana").is_err() && VersionConstraint::parse(">= 14,").is_err());
    }
    #[rustfmt::skip]
    #[test]
    fn conditions_match_device_facts() {
        let conditions = PolicyConditions::parse(Some("ios"), Some(">= 17")).expect("valid"); let mut facts = DeviceFacts { os: Some("ios".to_owned()), os_version: Some("17.4".to_owned()), ..Default::default() }; assert!(facts.matches(&conditions)); facts.os_version = Some("16.7".to_owned()); assert!(!facts.matches(&conditions)); facts.os = Some("macos".to_owned()); assert!(!facts.matches(&conditions)); assert!(DeviceFacts::default().matches(&PolicyConditions::default())); assert!(PolicyConditions::parse(Some("plan9"), None).is_err()); assert!(PolicyConditions::parse(None, Some("nope")).is_err());
    }
    #[rustfmt::skip]
    #[test]
    fn profile_validation_rejects_mdm_and_large_profiles() {
        let info = validate_profile(&profile_plist("")).expect("valid profile"); assert_eq!(info.display_name.as_deref(), Some("Wi-Fi")); assert_eq!(info.identifier.as_deref(), Some("com.acme.wifi")); assert!(!info.is_signed); let mdm = String::from_utf8(profile_plist("")).unwrap().replace("com.apple.wifi.managed", "com.apple.mdm"); assert!(validate_profile(mdm.as_bytes()).is_err()); let issues = validate_profile(&vec![b'a'; MAX_PROFILE_BYTES + 1]).expect_err("too large"); assert_eq!(issues[0].code, "profile-too-large");
    }
    #[rustfmt::skip]
    #[test]
    fn declarations_and_certificates_validate() {
        let declaration = br#"{"Type":"com.apple.configuration.custom","Payload":{"Enabled":true}}"#; let parsed = validate_declaration(declaration).expect("valid declaration"); assert_eq!(parsed.ty, "com.apple.configuration.custom"); assert_eq!(parsed.payload["Enabled"], serde_json::json!(true)); assert!(validate_declaration(b"{}").is_err()); assert!(validate_certificate(apple_certs::APPLE_ROOT_CA.as_bytes()).is_ok()); assert!(validate_certificate(b"not a cert").is_err());
    }
    #[rustfmt::skip]
    #[test]
    fn compiles_policies_and_manifest_tokens() {
        let compiled = compile_policy("policies/wifi.mobileconfig", ApplePolicyKind::Profile, &profile_plist(""), "https://mattrax.test").expect("compile profile");
        assert_eq!(compiled.declaration.ty, "com.apple.configuration.legacy");
        assert_eq!(compiled.declaration.payload["Authentication"]["Type"], serde_json::json!("MDM"));
        assert!(compiled.declaration.payload["ProfileURL"].as_str().unwrap_or_default().starts_with("https://mattrax.test/mdm/apple/assets/"));
        assert!(compiled.asset.is_some());
        let declaration = br#"{"Type":"com.apple.configuration.custom","Payload":{"Enabled":true}}"#;
        let compiled_decl = compile_policy("policies/custom.json", ApplePolicyKind::Declaration, declaration, "https://mattrax.test").expect("compile declaration");
        assert_eq!(compiled_decl.declaration.ty, "com.apple.configuration.custom");
        assert!(compiled_decl.asset.is_none());
        let cert = compile_policy("policies/root.pem", ApplePolicyKind::Certificate, apple_certs::APPLE_ROOT_CA.as_bytes(), "https://mattrax.test").expect("compile certificate");
        assert_eq!(cert.declaration.ty, "com.apple.configuration.security.certificate");
        assert_eq!(cert.asset.as_ref().and_then(|asset| asset.declaration.as_ref()).map(|declaration| declaration.ty.as_str()), Some("com.apple.asset.credential.certificate"));
        let a = manifest_token(&[("a".to_owned(), "1".to_owned())]);
        let b = manifest_token(&[("a".to_owned(), "1".to_owned())]);
        let c = manifest_token(&[("a".to_owned(), "2".to_owned())]);
        assert_eq!(a, b); assert_ne!(a, c); assert_eq!(a.len(), 64);
    }
}
