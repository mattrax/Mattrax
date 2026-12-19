//! Apple policy compilation, deployment bundles and per-device manifests.

use apple_dm_policy::{
    ApplePolicyKind, CompiledAsset, CompiledDeclaration, DeviceFacts, PolicyConditions,
};
use apple_dm_protocol::{
    DeclarationItemsResponse, DeclarationResponse, ManifestDeclaration, ManifestDeclarationItems,
};
use mttx_api::Issue;
use mttx_config_schema::{PolicyEntry, ResolvedConfig};
use mttx_depot::AppleDeviceRecord;
use mttx_domain::{DeploymentVersion, Sha256, TenantId};
use serde::{Deserialize, Serialize};

use crate::state::ApiState;

pub const DEVICE_INFORMATION_ACTIVATION_ID: &str = "DAAF574F-36D4-4089-B2E3-D2008B65D5BE";
pub const DEVICE_INFORMATION_ACTIVATION_SERVER_TOKEN: &str = "660CF896-1647-4FAD-B8A8-7A2190B5B554";
pub const DEVICE_INFORMATION_CONFIGURATION_ID: &str = "13DE3EE0-D5A8-46E9-B967-27E56A4D918F";
pub const DEVICE_INFORMATION_CONFIGURATION_SERVER_TOKEN: &str =
    "9A1D3F6C-4C2B-4E8F-9D5A-7B3E1C2F4A6B";
pub const DEVICE_INFORMATION_STATUS_ITEMS: &[&str] = &[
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
pub const MANAGEMENT_DECLARATION_ID: &str = "F8C4C3A1-2B6E-4D7F-A9E5-3C8B7D9E2F4A";
pub const POLICIES_ACTIVATION_ID: &str = "app.mattrax.activation";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredAppleAsset {
    pub identifier: String,
    pub content_type: String,
    pub sha256: String,
    pub size: u64,
    pub declaration: Option<CompiledDeclaration>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredApplePolicy {
    pub source: String,
    pub kind: ApplePolicyKind,
    pub conditions: Option<PolicyConditions>,
    pub declaration: CompiledDeclaration,
    pub asset: Option<StoredAppleAsset>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppleDeploymentBundle {
    pub policies: Vec<StoredApplePolicy>,
}

pub struct PreparedApple {
    pub bundle: AppleDeploymentBundle,
    assets: Vec<(String, Vec<u8>)>,
}

pub fn bundle_key(tenant: &TenantId, version: DeploymentVersion) -> String {
    format!("tenants/{tenant}/apple/deployments/{version}.json")
}

pub fn asset_key(tenant: &TenantId, sha256: &str) -> String {
    format!("tenants/{tenant}/apple/assets/{sha256}")
}

fn issue(pointer: String, message: String) -> Issue {
    Issue {
        code: "apple-policy".to_owned(),
        pointer,
        message,
    }
}

/// Validate, sign (when needed) and compile every Apple policy in a config.
pub async fn prepare_apple_compilation(
    state: &ApiState,
    tenant: &TenantId,
    config: &ResolvedConfig,
    origin: &str,
) -> Result<PreparedApple, Vec<Issue>> {
    let mut issues = Vec::new();
    let mut bundle = AppleDeploymentBundle::default();
    let mut assets = Vec::new();

    for (index, entry) in config.policies.iter().enumerate() {
        let PolicyEntry::Apple(policy) = entry else {
            continue;
        };
        let mut bytes = policy.content.bytes.clone();
        if policy.kind == ApplePolicyKind::Profile && !policy.raw {
            let signed = match apple_dm_policy::validate_profile(&bytes) {
                Ok(info) => info.is_signed,
                Err(profile_issues) => {
                    for profile_issue in profile_issues {
                        issues.push(issue(
                            format!("/policies/{index}/content"),
                            profile_issue.message,
                        ));
                    }
                    continue;
                }
            };
            if !signed {
                eprintln!(
                    "warning: tenant {tenant} profile '{}' is unsigned and will be signed by the tenant CA; devices will show it as unverified unless raw: true is set",
                    policy.source
                );
                match state.apple_pki.current_ca(tenant).await {
                    Ok((_, ca_cert, ca_key)) => {
                        match apple_certs::cms_sign_inline(&bytes, &ca_cert, &ca_key) {
                            Ok(signed_bytes) => bytes = signed_bytes,
                            Err(error) => {
                                issues.push(issue(
                                    format!("/policies/{index}"),
                                    format!("could not sign profile: {error}"),
                                ));
                                continue;
                            }
                        }
                    }
                    Err(error) => {
                        issues.push(issue(
                            format!("/policies/{index}"),
                            format!("could not load tenant Apple CA: {error}"),
                        ));
                        continue;
                    }
                }
            } else if let Ok((_, ca_cert, _)) = state.apple_pki.current_ca(tenant).await
                && let Ok(parsed) = apple_certs::cms_parse_signed_data(&bytes)
                && parsed
                    .signer_certificate
                    .as_ref()
                    .is_some_and(|signer| signer.verify_signed_by(&ca_cert).is_ok())
            {
                eprintln!(
                    "warning: tenant {tenant} profile '{}' is signed by the tenant CA and will show as unverified on devices unless raw: true is set",
                    policy.source
                );
            }
        }
        let compiled =
            match apple_dm_policy::compile_policy(&policy.source, policy.kind, &bytes, origin) {
                Ok(compiled) => compiled,
                Err(error) => {
                    issues.push(issue(format!("/policies/{index}"), error));
                    continue;
                }
            };
        let asset = compiled.asset.map(
            |CompiledAsset {
                 identifier,
                 data,
                 content_type,
                 declaration,
             }| {
                let sha256 = Sha256::from_bytes(&data);
                let stored = StoredAppleAsset {
                    identifier,
                    content_type,
                    sha256: sha256.as_hex().to_owned(),
                    size: data.len() as u64,
                    declaration,
                };
                assets.push((sha256.as_hex().to_owned(), data));
                stored
            },
        );
        bundle.policies.push(StoredApplePolicy {
            source: compiled.source,
            kind: compiled.kind,
            conditions: policy.conditions.clone(),
            declaration: compiled.declaration,
            asset,
        });
    }

    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(PreparedApple { bundle, assets })
}

/// Persist compiled Apple declarations and assets for a deployment.
pub async fn store_apple_compilation(
    state: &ApiState,
    tenant: &TenantId,
    version: DeploymentVersion,
    prepared: &PreparedApple,
) -> Result<(), String> {
    for (sha256, bytes) in &prepared.assets {
        state
            .storage
            .put(&asset_key(tenant, sha256), bytes)
            .await
            .map_err(|error| format!("store Apple asset: {error}"))?;
    }
    let bytes = serde_json::to_vec(&prepared.bundle)
        .map_err(|error| format!("encode Apple bundle: {error}"))?;
    state
        .storage
        .put(&bundle_key(tenant, version), &bytes)
        .await
        .map_err(|error| format!("store Apple bundle: {error}"))
}

pub async fn load_bundle(
    state: &ApiState,
    tenant: &TenantId,
    version: DeploymentVersion,
) -> Result<AppleDeploymentBundle, String> {
    let Some(bytes) = state
        .storage
        .get(&bundle_key(tenant, version))
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(AppleDeploymentBundle::default());
    };
    serde_json::from_slice(&bytes).map_err(|error| format!("invalid Apple bundle: {error}"))
}

/// Facts reported by an Apple device, parsed from its stored JSON facts.
pub fn facts_from_record(record: &AppleDeviceRecord) -> DeviceFacts {
    let mut facts: DeviceFacts = serde_json::from_str(&record.facts).unwrap_or_default();
    if facts.os.is_none() {
        facts.os = record
            .product_name
            .as_deref()
            .and_then(apple_dm_policy::Os::from_product_name)
            .map(|os| os.as_str().to_owned());
    }
    if facts.os_version.is_none() {
        facts.os_version = record.os_version.clone();
    }
    if facts.model.is_none() {
        facts.model = record.model.clone();
    }
    if facts.serial_number.is_none() {
        facts.serial_number = record.serial_number.clone();
    }
    if facts.udid.is_none() {
        facts.udid = Some(record.udid.clone());
    }
    if facts.product_name.is_none() {
        facts.product_name = record.product_name.clone();
    }
    facts
}

pub fn device_facts_from_auth(
    product_name: Option<&str>,
    os_version: Option<&str>,
    model: Option<&str>,
    serial_number: Option<&str>,
    udid: &str,
) -> DeviceFacts {
    DeviceFacts {
        os: product_name
            .and_then(apple_dm_policy::Os::from_product_name)
            .map(|os| os.as_str().to_owned()),
        os_version: os_version.map(str::to_owned),
        product_name: product_name.map(str::to_owned),
        model: model.map(str::to_owned),
        serial_number: serial_number.map(str::to_owned),
        udid: Some(udid.to_owned()),
    }
}

/// Extract Apple device facts from a DDM status report's status items.
pub fn facts_from_status_items(
    existing: &DeviceFacts,
    items: &std::collections::HashMap<String, plist::Value>,
) -> DeviceFacts {
    let mut facts = existing.clone();
    let device = items.get("device").and_then(|value| value.as_dictionary());
    if let Some(device) = device {
        if let Some(model) = device.get("model").and_then(|value| value.as_dictionary()) {
            if let Some(name) = model
                .get("marketing-name")
                .and_then(|value| value.as_string())
            {
                facts.model = Some(name.to_owned());
            }
            if let Some(identifier) = model.get("identifier").and_then(|value| value.as_string())
                && facts.model.is_none()
            {
                facts.model = Some(identifier.to_owned());
            }
        }
        if let Some(os) = device
            .get("operating-system")
            .and_then(|value| value.as_dictionary())
        {
            if let Some(version) = os.get("version").and_then(|value| value.as_string()) {
                facts.os_version = Some(version.to_owned());
            }
            if let Some(name) = os.get("marketing-name").and_then(|value| value.as_string()) {
                facts.product_name = Some(name.to_owned());
                if facts.os.is_none() {
                    facts.os = apple_dm_policy::Os::from_product_name(name)
                        .map(|os| os.as_str().to_owned());
                }
            }
            if let Some(family) = os.get("family").and_then(|value| value.as_string())
                && facts.os.is_none()
            {
                facts.os =
                    apple_dm_policy::Os::from_product_name(family).map(|os| os.as_str().to_owned());
            }
        }
        if let Some(identifier) = device
            .get("identifier")
            .and_then(|value| value.as_dictionary())
        {
            if let Some(serial) = identifier
                .get("serial-number")
                .and_then(|value| value.as_string())
            {
                facts.serial_number = Some(serial.to_owned());
            }
            if let Some(udid) = identifier.get("udid").and_then(|value| value.as_string()) {
                facts.udid = Some(udid.to_owned());
            }
        }
    }
    // Also accept flat status item keys.
    for (key, value) in items {
        let Some(text) = value.as_string() else {
            continue;
        };
        match key.as_str() {
            "device.operating-system.version" => facts.os_version = Some(text.to_owned()),
            "device.model.marketing-name" => facts.model = Some(text.to_owned()),
            "device.identifier.serial-number" => facts.serial_number = Some(text.to_owned()),
            "device.identifier.udid" => facts.udid = Some(text.to_owned()),
            "device.operating-system.marketing-name" => {
                facts.product_name = Some(text.to_owned());
                if facts.os.is_none() {
                    facts.os = apple_dm_policy::Os::from_product_name(text)
                        .map(|os| os.as_str().to_owned());
                }
            }
            _ => {}
        }
    }
    facts
}

/// Extract Apple supervision from a DDM status report, if present.
pub fn supervised_from_status_items(
    items: &std::collections::HashMap<String, plist::Value>,
) -> Option<bool> {
    let nested = items
        .get("device")
        .and_then(|value| value.as_dictionary())
        .and_then(|device| device.get("operating-system"))
        .and_then(|value| value.as_dictionary())
        .and_then(|os| os.get("supervised"))
        .and_then(|value| value.as_boolean());
    nested.or_else(|| {
        items
            .get("device.operating-system.supervised")
            .and_then(|value| value.as_boolean())
    })
}

pub struct BuiltManifest {
    pub token: String,
    pub activations: Vec<ManifestDeclaration>,
    pub configurations: Vec<ManifestDeclaration>,
    pub assets: Vec<ManifestDeclaration>,
    pub management: Vec<ManifestDeclaration>,
    pub matched: Vec<StoredApplePolicy>,
    pub management_payload: serde_json::Value,
}

fn management_payload(tenant_name: &str, origin: &str) -> serde_json::Value {
    serde_json::json!({
        "Name": tenant_name,
        "Email": "",
        "URL": origin,
    })
}

fn content_token(ty: &str, payload: &serde_json::Value) -> String {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(ty.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(
        serde_json::to_string(payload)
            .unwrap_or_default()
            .as_bytes(),
    );
    Sha256::from_bytes(&bytes).as_hex().to_owned()
}

pub fn build_manifest(
    bundle: &AppleDeploymentBundle,
    facts: &DeviceFacts,
    tenant_name: &str,
    origin: &str,
) -> BuiltManifest {
    let matched: Vec<StoredApplePolicy> = bundle
        .policies
        .iter()
        .filter(|policy| {
            policy
                .conditions
                .as_ref()
                .is_none_or(|conditions| facts.matches(conditions))
        })
        .cloned()
        .collect();

    let management_payload = management_payload(tenant_name, origin);
    let management_token = content_token(
        "com.apple.management.organization-info",
        &management_payload,
    );

    let mut activations = vec![ManifestDeclaration {
        identifier: DEVICE_INFORMATION_ACTIVATION_ID.to_owned(),
        server_token: DEVICE_INFORMATION_ACTIVATION_SERVER_TOKEN.to_owned(),
    }];
    let mut configurations = vec![ManifestDeclaration {
        identifier: DEVICE_INFORMATION_CONFIGURATION_ID.to_owned(),
        server_token: DEVICE_INFORMATION_CONFIGURATION_SERVER_TOKEN.to_owned(),
    }];
    let mut assets = Vec::new();
    let mut standard_configurations = Vec::new();
    for policy in &matched {
        configurations.push(ManifestDeclaration {
            identifier: policy.declaration.identifier.clone(),
            server_token: policy.declaration.server_token.clone(),
        });
        standard_configurations.push(policy.declaration.identifier.clone());
        if let Some(asset) = &policy.asset
            && let Some(declaration) = &asset.declaration
        {
            assets.push(ManifestDeclaration {
                identifier: declaration.identifier.clone(),
                server_token: declaration.server_token.clone(),
            });
        }
    }
    if !standard_configurations.is_empty() {
        let token = apple_dm_policy::manifest_token(
            &matched
                .iter()
                .map(|policy| {
                    (
                        policy.declaration.identifier.clone(),
                        policy.declaration.server_token.clone(),
                    )
                })
                .collect::<Vec<_>>(),
        );
        activations.push(ManifestDeclaration {
            identifier: POLICIES_ACTIVATION_ID.to_owned(),
            server_token: token,
        });
    }
    let management = vec![ManifestDeclaration {
        identifier: MANAGEMENT_DECLARATION_ID.to_owned(),
        server_token: management_token,
    }];

    let mut all = Vec::new();
    all.extend(activations.iter().cloned());
    all.extend(configurations.iter().cloned());
    all.extend(assets.iter().cloned());
    all.extend(management.iter().cloned());
    let token = apple_dm_policy::manifest_token(
        &all.into_iter()
            .map(|item| (item.identifier, item.server_token))
            .collect::<Vec<_>>(),
    );
    BuiltManifest {
        token,
        activations,
        configurations,
        assets,
        management,
        matched,
        management_payload,
    }
}

impl BuiltManifest {
    pub fn declaration_items(&self) -> DeclarationItemsResponse {
        DeclarationItemsResponse {
            declarations_token: self.token.clone(),
            declarations: ManifestDeclarationItems {
                activations: self.activations.clone(),
                assets: self.assets.clone(),
                configurations: self.configurations.clone(),
                management: self.management.clone(),
            },
        }
    }

    pub fn declaration(&self, kind: &str, identifier: &str) -> Option<DeclarationResponse> {
        match kind {
            "activation" if identifier == DEVICE_INFORMATION_ACTIVATION_ID => {
                Some(DeclarationResponse {
                    identifier: DEVICE_INFORMATION_ACTIVATION_ID.to_owned(),
                    server_token: DEVICE_INFORMATION_ACTIVATION_SERVER_TOKEN.to_owned(),
                    ty: "com.apple.activation.simple".to_owned(),
                    payload: serde_json::json!({
                        "StandardConfigurations": [DEVICE_INFORMATION_CONFIGURATION_ID],
                    }),
                })
            }
            "activation" if identifier == POLICIES_ACTIVATION_ID => {
                if self.matched.is_empty() {
                    return None;
                }
                let token = apple_dm_policy::manifest_token(
                    &self
                        .matched
                        .iter()
                        .map(|policy| {
                            (
                                policy.declaration.identifier.clone(),
                                policy.declaration.server_token.clone(),
                            )
                        })
                        .collect::<Vec<_>>(),
                );
                Some(DeclarationResponse {
                    identifier: POLICIES_ACTIVATION_ID.to_owned(),
                    server_token: token,
                    ty: "com.apple.activation.simple".to_owned(),
                    payload: serde_json::json!({
                        "StandardConfigurations": self
                            .matched
                            .iter()
                            .map(|policy| policy.declaration.identifier.clone())
                            .collect::<Vec<_>>(),
                    }),
                })
            }
            "configuration" if identifier == DEVICE_INFORMATION_CONFIGURATION_ID => {
                Some(DeclarationResponse {
                    identifier: DEVICE_INFORMATION_CONFIGURATION_ID.to_owned(),
                    server_token: DEVICE_INFORMATION_CONFIGURATION_SERVER_TOKEN.to_owned(),
                    ty: "com.apple.configuration.management.status-subscriptions".to_owned(),
                    payload: serde_json::json!({
                        "StatusItems": DEVICE_INFORMATION_STATUS_ITEMS
                            .iter()
                            .map(|name| serde_json::json!({"Name": name}))
                            .collect::<Vec<_>>(),
                    }),
                })
            }
            "configuration" => self.matched.iter().find_map(|policy| {
                (policy.declaration.identifier == identifier).then(|| DeclarationResponse {
                    identifier: policy.declaration.identifier.clone(),
                    server_token: policy.declaration.server_token.clone(),
                    ty: policy.declaration.ty.clone(),
                    payload: policy.declaration.payload.clone(),
                })
            }),
            "asset" => self.matched.iter().find_map(|policy| {
                let asset = policy.asset.as_ref()?;
                let declaration = asset.declaration.as_ref()?;
                (declaration.identifier == identifier).then(|| DeclarationResponse {
                    identifier: declaration.identifier.clone(),
                    server_token: declaration.server_token.clone(),
                    ty: declaration.ty.clone(),
                    payload: declaration.payload.clone(),
                })
            }),
            "management" if identifier == MANAGEMENT_DECLARATION_ID => {
                let token = content_token(
                    "com.apple.management.organization-info",
                    &self.management_payload,
                );
                Some(DeclarationResponse {
                    identifier: MANAGEMENT_DECLARATION_ID.to_owned(),
                    server_token: token,
                    ty: "com.apple.management.organization-info".to_owned(),
                    payload: self.management_payload.clone(),
                })
            }
            _ => None,
        }
    }

    pub fn asset_by_identifier(&self, identifier: &str) -> Option<&StoredAppleAsset> {
        self.matched.iter().find_map(|policy| {
            let asset = policy.asset.as_ref()?;
            (asset.identifier == identifier).then_some(asset)
        })
    }
}

/// Build the manifest for a device using the active deployment's bundle.
pub async fn active_manifest_for_device(
    state: &ApiState,
    tenant: &TenantId,
    record: &AppleDeviceRecord,
) -> Result<Option<BuiltManifest>, String> {
    let Some(tenant_record) = state
        .depot
        .tenant_get(tenant)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let Some(version) = tenant_record.active_deployment else {
        return Ok(None);
    };
    let bundle = load_bundle(state, tenant, version).await?;
    if bundle.policies.is_empty() {
        return Ok(None);
    }
    let facts = facts_from_record(record);
    let origin = state.public_url.clone().unwrap_or_default();
    Ok(Some(build_manifest(
        &bundle,
        &facts,
        &tenant_record.name,
        &origin,
    )))
}

/// Device facts for an Apple device record.
pub fn device_facts_report(record: &AppleDeviceRecord) -> mttx_api::DeviceFactsReport {
    let facts = facts_from_record(record);
    mttx_api::DeviceFactsReport {
        name: record.device_name.clone(),
        os: facts.os.clone(),
        os_version: facts.os_version.clone(),
        sdk_int: None,
        management_mode: None,
        capabilities: Vec::new(),
        model: facts.model.clone(),
        serial_number: facts.serial_number.clone(),
        udid: facts.udid.clone(),
        supervised: record.supervised,
    }
}
