use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;
macro_rules! string_enum {
    ($name:ident, $rename:literal, [$($variant:ident => $text:literal),+ $(,)?]) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = $rename)]
        pub enum $name {
            $($variant),+
        }
        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}
string_enum!(Os, "lowercase", [
    Macos => "macos", Ios => "ios", Ipados => "ipados", Tvos => "tvos", Visionos => "visionos",
]);
string_enum!(ApplePolicyKind, "snake_case", [
    Profile => "profile", Declaration => "declaration", Certificate => "certificate",
]);
#[cfg(feature = "validation")]
pub use validation::*;
pub const MAX_PROFILE_BYTES: usize = 1024 * 1024;
impl Os {
    pub fn parse(value: &str) -> Result<Self, String> {
        let value = value.trim().to_ascii_lowercase();
        match value.as_str() {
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
impl FromStr for Os {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Operator(fn(Ordering) -> bool);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionConstraint {
    clauses: Vec<(Operator, Vec<u64>)>,
}
impl VersionConstraint {
    pub fn parse(value: &str) -> Result<Self, String> {
        const OPERATORS: &[(&str, Operator)] = &[
            (">=", Operator(|ordering| ordering != Ordering::Less)),
            ("<=", Operator(|ordering| ordering != Ordering::Greater)),
            ("!=", Operator(|ordering| ordering != Ordering::Equal)),
            ("==", Operator(|ordering| ordering == Ordering::Equal)),
            (">", Operator(|ordering| ordering == Ordering::Greater)),
            ("<", Operator(|ordering| ordering == Ordering::Less)),
            ("=", Operator(|ordering| ordering == Ordering::Equal)),
        ];
        let clauses = value
            .split(',')
            .map(|raw| {
                let clause = raw.trim();
                if clause.is_empty() {
                    return Err("empty version constraint clause".to_owned());
                }
                let (operator, rest) = OPERATORS
                    .iter()
                    .find_map(|(prefix, operator)| {
                        clause.strip_prefix(prefix).map(|rest| (*operator, rest))
                    })
                    .unwrap_or((Operator(|ordering| ordering == Ordering::Equal), clause));
                let version = parse_version(rest.trim())
                    .ok_or_else(|| format!("invalid version '{rest}' in constraint '{value}'"))?;
                Ok((operator, version))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { clauses })
    }
    pub fn matches(&self, version: &str) -> bool {
        let Some(actual) = parse_version(version) else {
            return false;
        };
        self.clauses
            .iter()
            .all(|(matches, expected)| matches.0(compare_versions(&actual, expected)))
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
            let end = part
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(part.len());
            (end > 0).then(|| part[..end].parse().ok()).flatten()
        })
        .collect()
}
fn compare_versions(left: &[u64], right: &[u64]) -> Ordering {
    left.iter()
        .chain(std::iter::repeat(&0))
        .zip(right.iter().chain(std::iter::repeat(&0)))
        .take(left.len().max(right.len()))
        .map(|(a, b)| a.cmp(b))
        .find(|ordering| ordering.is_ne())
        .unwrap_or(Ordering::Equal)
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
        let os_version =
            os_version.map(|value| VersionConstraint::parse(value).map(|_| value.to_owned()));
        let os_version = os_version.transpose()?;
        Ok(Self { os, os_version })
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFacts {
    pub os: Option<String>,
    pub os_version: Option<String>,
    pub product_name: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub udid: Option<String>,
}
impl DeviceFacts {
    pub fn os_value(&self) -> Option<Os> {
        let os = self.os.as_deref().and_then(|value| Os::parse(value).ok());
        os.or_else(|| self.product_name.as_deref().and_then(Os::from_product_name))
    }
    pub fn matches(&self, conditions: &PolicyConditions) -> bool {
        let os_ok = conditions
            .os
            .is_none_or(|required| self.os_value() == Some(required));
        let version_ok = conditions.os_version.as_deref().is_none_or(|text| {
            VersionConstraint::parse(text)
                .ok()
                .zip(self.os_version.as_deref())
                .is_some_and(|(constraint, version)| constraint.matches(version))
        });
        os_ok && version_ok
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
mod validation {
    use super::*;
    use mttx_domain::Sha256;
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ProfileIssue {
        pub code: &'static str,
        pub message: String,
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ProfileInfo {
        pub display_name: Option<String>,
        pub identifier: Option<String>,
        pub is_signed: bool,
    }
    fn profile_error(code: &'static str, message: impl Into<String>) -> ProfileIssue {
        ProfileIssue {
            code,
            message: message.into(),
        }
    }
    pub fn validate_profile(bytes: &[u8]) -> Result<ProfileInfo, Vec<ProfileIssue>> {
        let invalid = |message: &str| Err(vec![profile_error("invalid-profile", message)]);
        if bytes.len() > MAX_PROFILE_BYTES {
            let message = format!(
                "profile is {} bytes; the limit is {MAX_PROFILE_BYTES} bytes",
                bytes.len()
            );
            return Err(vec![profile_error("profile-too-large", message)]);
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
        fn ptype(dict: &plist::Dictionary) -> Option<&str> {
            dict.get("PayloadType")?.as_string()
        }
        let is_mdm =
            |value: &plist::Value| value.as_dictionary().and_then(ptype) == Some("com.apple.mdm");
        let mut issues = Vec::new();
        const MDM_PAYLOAD: &str = "profiles must not contain a com.apple.mdm payload";
        let mdm = || profile_error("mdm-payload", MDM_PAYLOAD);
        if ptype(root) == Some("com.apple.mdm") {
            issues.push(mdm());
        }
        let contains_mdm = root
            .get("PayloadContent")
            .is_some_and(|content| match content {
                plist::Value::Array(items) => items.iter().any(is_mdm),
                value => is_mdm(value),
            });
        if contains_mdm {
            issues.push(mdm());
        }
        if !issues.is_empty() {
            return Err(issues);
        }
        let string = |key: &str| root.get(key).and_then(|v| v.as_string()).map(str::to_owned);
        Ok(ProfileInfo {
            display_name: string("PayloadDisplayName"),
            identifier: string("PayloadIdentifier"),
            is_signed,
        })
    }
    fn parse_plist(bytes: &[u8]) -> Option<plist::Value> {
        plist::from_bytes::<plist::Value>(bytes).ok()
    }
    pub fn validate_certificate(bytes: &[u8]) -> Result<(), String> {
        let text = std::str::from_utf8(bytes);
        let text = text.map_err(|_| "certificate must be UTF-8 PEM text".to_owned())?;
        let certs = apple_certs::Certificate::parse_pem_chain(text)
            .map_err(|error| format!("invalid certificate: {error}"))?;
        if certs.len() != 1 {
            let message = format!(
                "certificate must contain exactly one PEM certificate, found {}",
                certs.len()
            );
            return Err(message);
        }
        Ok(())
    }
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeclarationSource {
        pub ty: String,
        pub payload: serde_json::Value,
    }
    pub fn validate_declaration(bytes: &[u8]) -> Result<DeclarationSource, String> {
        let value: serde_json::Value = match serde_json::from_slice(bytes) {
            Ok(value) => value,
            Err(json_error) => match serde_norway::from_slice::<serde_json::Value>(bytes) {
                Ok(value) => value,
                Err(_) => return Err(format!("declaration must be JSON or YAML: {json_error}")),
            },
        };
        let object = value.as_object();
        let object = object.ok_or_else(|| "declaration must be an object".to_owned())?;
        let ty = object.get("Type").or_else(|| object.get("type"));
        let ty = ty.and_then(serde_json::Value::as_str);
        let ty = ty.filter(|value| !value.trim().is_empty());
        let ty = ty.ok_or_else(|| "declaration requires a non-empty Type string".to_owned())?;
        let payload = object.get("Payload").or_else(|| object.get("payload"));
        let payload = payload.cloned();
        let payload = payload.ok_or_else(|| "declaration requires a Payload".to_owned())?;
        Ok(DeclarationSource {
            ty: ty.to_owned(),
            payload,
        })
    }
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CompiledDeclaration {
        pub identifier: String,
        pub server_token: String,
        #[serde(rename = "Type")]
        pub ty: String,
        #[serde(rename = "Payload")]
        pub payload: serde_json::Value,
    }
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CompiledAsset {
        pub identifier: String,
        pub data: Vec<u8>,
        pub content_type: String,
        pub declaration: Option<CompiledDeclaration>,
    }
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CompiledPolicy {
        pub source: String,
        pub kind: ApplePolicyKind,
        pub declaration: CompiledDeclaration,
        pub asset: Option<CompiledAsset>,
    }
    pub fn declaration_identifier(source: &str) -> String {
        let hash = Sha256::from_bytes(source.as_bytes());
        format!("app.mattrax.policy.{}", &hash.as_hex()[..32])
    }
    pub fn asset_identifier(source: &str) -> String {
        format!("{}.asset", declaration_identifier(source))
    }
    fn canonical_json(value: &serde_json::Value) -> String {
        // serde_json's map is a BTreeMap, so keys are already in canonical sorted order.
        serde_json::to_string(value).unwrap_or_default()
    }
    fn content_token(ty: &str, payload: &serde_json::Value, extra: &[u8]) -> String {
        let payload = canonical_json(payload);
        let bytes = [ty.as_bytes(), &[0], payload.as_bytes(), &[0], extra].concat();
        Sha256::from_bytes(&bytes).as_hex().to_owned()
    }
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
    pub fn compile_policy(
        source: &str,
        kind: ApplePolicyKind,
        bytes: &[u8],
        origin: &str,
    ) -> Result<CompiledPolicy, String> {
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
                validate_profile(bytes).map_err(|issues| {
                    let messages: Vec<_> = issues.into_iter().map(|issue| issue.message).collect();
                    messages.join("; ")
                })?;
                let payload = serde_json::json!({
                    "ProfileURL": format!("{origin}/mdm/apple/assets/{asset_id}"), "Authentication": { "Type": "MDM" },
                });
                let declaration =
                    make_declaration(identifier, "com.apple.configuration.legacy", payload, bytes);
                let asset = make_asset(asset_id, "application/x-apple-aspen-config", None);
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
                        "DataURL": format!("{origin}/mdm/apple/assets/{asset_id}"), "ContentType": "application/pem",
                        "Hash-SHA-256": Sha256::from_bytes(bytes).as_hex(), "Size": bytes.len(),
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
            ApplePolicyKind::Declaration => {
                let source_doc = validate_declaration(bytes)?;
                let declaration =
                    make_declaration(identifier, &source_doc.ty, source_doc.payload, &[]);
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
    pub fn manifest_token(declarations: &[(String, String)]) -> String {
        let mut entries: Vec<_> = declarations
            .iter()
            .map(|(identifier, token)| format!("{identifier}:{token}"))
            .collect();
        entries.sort();
        let joined = entries.join("|");
        Sha256::from_bytes(joined.as_bytes()).as_hex().to_owned()
    }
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
