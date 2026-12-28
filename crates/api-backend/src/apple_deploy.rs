//! Apple policy compilation, deployment bundles and per-device manifests.

use std::collections::BTreeMap;
use std::path::Path;

use apple_dm_policy::{
    ApplePolicyKind, CompiledAsset, CompiledDeclaration, DeclarationKind, DeviceFacts,
    PolicyConditions,
};
use apple_dm_protocol::{
    DeclarationItemsResponse, DeclarationResponse, ManifestDeclaration, ManifestDeclarationItems,
};
use mttx_api::Issue;
use mttx_config_schema::{PolicyEntry, ResolvedConfig};
use mttx_definitions::Scope;
use mttx_depot::{Apple, AppleFacts};
use mttx_domain::{Sha256, TenantId};
use mttx_policy::{Catalog, DocumentKind, Target, check_policy, compile_apple_yaml};
use serde::{Deserialize, Serialize};

use crate::deployment_prepare::{invalid_issues, lint_issues, parse_issues};
use crate::state::ApiState;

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
    pub warnings: Vec<Issue>,
    assets: Vec<(Sha256, Vec<u8>)>,
}

impl PreparedApple {
    /// The content hash of every asset the bundle references, each stored by `store_apple_compilation`.
    pub fn asset_hashes(&self) -> Vec<Sha256> {
        self.assets
            .iter()
            .map(|(sha256, _)| sha256.clone())
            .collect()
    }
}

pub fn bundle_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/apple/bundles/{}.json", sha.as_hex())
}

pub fn asset_key(tenant: &TenantId, sha256: &str) -> String {
    format!("tenants/{tenant}/apple/assets/{sha256}")
}

/// Validate, sign (when needed) and compile every Apple policy in a config.
pub async fn prepare_apple_compilation(
    state: &ApiState,
    tenant: &TenantId,
    config: &ResolvedConfig,
    origin: &str,
    catalog: &Catalog,
    now: i64,
) -> Result<PreparedApple, Vec<Issue>> {
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    let mut bundle = AppleDeploymentBundle::default();
    let mut assets = Vec::new();

    for (index, entry) in config.policies.iter().enumerate() {
        let PolicyEntry::Apple(policy) = entry else {
            continue;
        };
        let source = policy.source.as_str();
        let at = format!("/policies/{index}/content");
        let target = Target::for_apple(policy.conditions.as_ref(), Scope::Device);
        let mut kind = policy.kind;
        let mut bytes = policy.content.bytes.clone();
        if kind == ApplePolicyKind::YamlProfile {
            let checked = match check_policy(
                DocumentKind::AppleYaml,
                Path::new(source),
                &bytes,
                &target,
                catalog,
                now,
                false,
            ) {
                Ok(checked) => checked,
                Err(diagnostics) => {
                    issues.extend(parse_issues(&at, source, diagnostics));
                    continue;
                }
            };
            if policy.validate {
                warnings.extend(lint_issues(index, source, checked.lints));
            }
            let identifier = apple_dm_policy::declaration_identifier(source);
            match compile_apple_yaml(&checked.parsed.document, catalog, &identifier) {
                Ok(compiled) => {
                    bytes = compiled;
                    kind = ApplePolicyKind::Profile;
                }
                Err(invalid) => {
                    issues.extend(invalid_issues(&at, source, invalid));
                    continue;
                }
            }
        } else if policy.validate && kind != ApplePolicyKind::Certificate {
            let document_kind = if kind == ApplePolicyKind::Profile {
                DocumentKind::AppleProfile
            } else {
                DocumentKind::AppleDeclaration
            };
            match check_policy(
                document_kind,
                Path::new(source),
                &bytes,
                &target,
                catalog,
                now,
                policy.raw,
            ) {
                Ok(checked) => warnings.extend(lint_issues(index, source, checked.lints)),
                Err(diagnostics) => {
                    issues.extend(parse_issues(&at, source, diagnostics));
                    continue;
                }
            }
        }
        if kind == ApplePolicyKind::Profile && policy.validate && !policy.raw {
            let signed = match apple_dm_policy::validate_profile(&bytes) {
                Ok(info) => info.is_signed,
                Err(profile_issues) => {
                    for mut profile_issue in profile_issues {
                        profile_issue.pointer =
                            format!("/policies/{index}/content{}", profile_issue.pointer);
                        issues.push(profile_issue);
                    }
                    continue;
                }
            };
            if !signed {
                tracing::warn!(
                    %tenant,
                    profile = %policy.source,
                    "profile is unsigned and will be signed by the tenant CA; devices will show it as unverified unless raw: true is set"
                );
                match state.apple_pki.current_ca(tenant).await {
                    Ok((_, ca_cert, ca_key)) => {
                        match apple_certs::cms_sign_inline(&bytes, &ca_cert, &ca_key) {
                            Ok(signed_bytes) => bytes = signed_bytes,
                            Err(error) => {
                                issues.push(Issue::error(
                                    "internal-error",
                                    format!("/policies/{index}/content"),
                                    format!("could not sign profile: {error}"),
                                ));
                                continue;
                            }
                        }
                    }
                    Err(error) => {
                        issues.push(Issue::error(
                            "internal-error",
                            format!("/policies/{index}/content"),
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
                tracing::warn!(
                    %tenant,
                    profile = %policy.source,
                    "profile is signed by the tenant CA and will show as unverified on devices unless raw: true is set"
                );
            }
        }
        let compiled =
            match apple_dm_policy::compile_policy(source, kind, &bytes, origin, policy.validate) {
                Ok(compiled) => compiled,
                Err(error) => {
                    issues.extend(error.into_iter().map(|mut issue| {
                        issue.pointer = format!("/policies/{index}/content{}", issue.pointer);
                        issue
                    }));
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
                assets.push((sha256, data));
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
    Ok(PreparedApple {
        bundle,
        warnings,
        assets,
    })
}

/// Write the Apple assets and bundle before the deployment that references them
/// is created. Returns the bundle's content hash, or none when the configuration
/// has no Apple policies.
pub async fn store_apple_compilation(
    state: &ApiState,
    tenant: &TenantId,
    prepared: &PreparedApple,
) -> Result<Option<Sha256>, String> {
    if prepared.bundle.policies.is_empty() {
        return Ok(None);
    }
    for (sha256, bytes) in &prepared.assets {
        state
            .storage
            .put(&asset_key(tenant, sha256.as_hex()), bytes)
            .await
            .map_err(|error| format!("store Apple asset: {error}"))?;
    }
    let bytes = serde_json::to_vec(&prepared.bundle)
        .map_err(|error| format!("encode Apple bundle: {error}"))?;
    let sha = Sha256::from_bytes(&bytes);
    state
        .storage
        .put(&bundle_key(tenant, &sha), &bytes)
        .await
        .map_err(|error| format!("store Apple bundle: {error}"))?;
    Ok(Some(sha))
}

/// The bundle of a deployment. A deployment without Apple policies has no bundle
/// and gets an empty one; a bundle the deployment names must exist in storage.
pub async fn load_bundle(
    state: &ApiState,
    tenant: &TenantId,
    sha: Option<&Sha256>,
) -> Result<AppleDeploymentBundle, String> {
    let Some(sha) = sha else {
        return Ok(AppleDeploymentBundle::default());
    };
    let bytes = state
        .storage
        .get(&bundle_key(tenant, sha))
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("Apple bundle {} is missing from storage", sha.as_hex()))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("invalid Apple bundle: {error}"))
}

/// The facts an Apple device's policies are evaluated against.
pub fn policy_facts(apple: &Apple) -> DeviceFacts {
    let facts = &apple.facts;
    DeviceFacts {
        os: facts
            .product_name
            .as_deref()
            .and_then(apple_dm_policy::Os::from_product_name)
            .map(|os| os.as_str().to_owned()),
        os_version: facts.os_version.clone(),
        product_name: facts.product_name.clone(),
        model: facts.model.clone(),
        serial_number: facts.serial_number.clone(),
        udid: Some(apple.udid.clone()),
    }
}

/// The value at `path` in a status report's nested dictionaries.
fn nested_value<'a>(
    items: &'a BTreeMap<String, plist::Value>,
    path: &[&str],
) -> Option<&'a plist::Value> {
    let (first, rest) = path.split_first()?;
    let mut value = items.get(*first)?;
    for key in rest {
        value = value.as_dictionary()?.get(key)?;
    }
    Some(value)
}

pub fn facts_from_status_items(
    existing: &AppleFacts,
    items: &BTreeMap<String, plist::Value>,
) -> AppleFacts {
    let mut facts = existing.clone();
    let text = |path: &[&str]| {
        nested_value(items, path)
            .and_then(|value| value.as_string())
            .map(str::to_owned)
    };
    if let Some(name) = text(&["device", "model", "marketing-name"]) {
        facts.model = Some(name);
    }
    if facts.model.is_none()
        && let Some(identifier) = text(&["device", "model", "identifier"])
    {
        facts.model = Some(identifier);
    }
    if let Some(version) = text(&["device", "operating-system", "version"]) {
        facts.os_version = Some(version);
    }
    if let Some(name) = text(&["device", "operating-system", "marketing-name"]) {
        facts.product_name = Some(name);
    }
    if facts.product_name.is_none()
        && let Some(family) = text(&["device", "operating-system", "family"])
    {
        facts.product_name = Some(family);
    }
    if let Some(serial) = text(&["device", "identifier", "serial-number"]) {
        facts.serial_number = Some(serial);
    }
    for (key, value) in items {
        let Some(text) = value.as_string() else {
            continue;
        };
        match key.as_str() {
            "device.operating-system.version" => facts.os_version = Some(text.to_owned()),
            "device.model.marketing-name" => facts.model = Some(text.to_owned()),
            "device.identifier.serial-number" => facts.serial_number = Some(text.to_owned()),
            "device.operating-system.marketing-name" => facts.product_name = Some(text.to_owned()),
            _ => {}
        }
    }
    if let Some(supervised) = supervised_from_status_items(items) {
        facts.supervised = Some(supervised);
    }
    facts
}

/// Extract Apple supervision from a DDM status report, if present.
fn supervised_from_status_items(items: &BTreeMap<String, plist::Value>) -> Option<bool> {
    let nested = nested_value(items, &["device", "operating-system", "supervised"])
        .and_then(|value| value.as_boolean());
    nested.or_else(|| {
        items
            .get("device.operating-system.supervised")
            .and_then(|value| value.as_boolean())
    })
}

pub struct BuiltManifest {
    pub token: Sha256,
    declarations: Vec<(DeclarationKind, DeclarationResponse)>,
    assets_by_identifier: BTreeMap<String, StoredAppleAsset>,
}

fn declaration_response(declaration: &CompiledDeclaration) -> DeclarationResponse {
    DeclarationResponse {
        identifier: declaration.identifier.clone(),
        server_token: declaration.server_token.clone(),
        ty: declaration.ty.clone(),
        payload: declaration.payload.clone(),
    }
}

pub fn build_manifest(
    bundle: &AppleDeploymentBundle,
    facts: &DeviceFacts,
    tenant_name: &str,
    origin: &str,
) -> BuiltManifest {
    let matched: Vec<&StoredApplePolicy> = bundle
        .policies
        .iter()
        .filter(|policy| {
            policy
                .conditions
                .as_ref()
                .is_none_or(|conditions| facts.matches(conditions))
        })
        .collect();

    let mut declarations = vec![
        (
            DeclarationKind::Activation,
            apple_dm_policy::device_information_activation(),
        ),
        (
            DeclarationKind::Configuration,
            apple_dm_policy::device_information_configuration(),
        ),
    ];
    let mut assets_by_identifier = BTreeMap::new();
    let mut configurations = Vec::new();
    for policy in &matched {
        configurations.push(policy.declaration.clone());
        declarations.push((DeclarationKind::Configuration, policy.declaration.clone()));
        if let Some(asset) = &policy.asset {
            if let Some(declaration) = &asset.declaration {
                declarations.push((DeclarationKind::Asset, declaration.clone()));
            }
            assets_by_identifier.insert(asset.identifier.clone(), asset.clone());
        }
    }
    if !configurations.is_empty() {
        declarations.push((
            DeclarationKind::Activation,
            apple_dm_policy::policies_activation(&configurations),
        ));
    }
    declarations.push((
        DeclarationKind::Management,
        apple_dm_policy::management_declaration(tenant_name, origin),
    ));

    let token = apple_dm_policy::manifest_token(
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
    BuiltManifest {
        token,
        declarations: declarations
            .iter()
            .map(|(kind, declaration)| (*kind, declaration_response(declaration)))
            .collect(),
        assets_by_identifier,
    }
}

impl BuiltManifest {
    pub fn declaration_items(&self) -> DeclarationItemsResponse {
        let items = |kind: DeclarationKind| -> Vec<ManifestDeclaration> {
            self.declarations
                .iter()
                .filter(|(declared, _)| *declared == kind)
                .map(|(_, declaration)| ManifestDeclaration {
                    identifier: declaration.identifier.clone(),
                    server_token: declaration.server_token.clone(),
                })
                .collect()
        };
        DeclarationItemsResponse {
            declarations_token: self.token.as_hex().to_owned(),
            declarations: ManifestDeclarationItems {
                activations: items(DeclarationKind::Activation),
                assets: items(DeclarationKind::Asset),
                configurations: items(DeclarationKind::Configuration),
                management: items(DeclarationKind::Management),
            },
        }
    }

    pub fn declaration(
        &self,
        kind: DeclarationKind,
        identifier: &str,
    ) -> Option<&DeclarationResponse> {
        self.declarations
            .iter()
            .find(|(declared, declaration)| {
                *declared == kind && declaration.identifier == identifier
            })
            .map(|(_, declaration)| declaration)
    }

    pub fn asset_by_identifier(&self, identifier: &str) -> Option<&StoredAppleAsset> {
        self.assets_by_identifier.get(identifier)
    }
}

/// Build the manifest for a device using the active deployment's bundle.
pub async fn active_manifest_for_device(
    state: &ApiState,
    tenant: &TenantId,
    device: &Apple,
) -> Result<Option<BuiltManifest>, String> {
    let Some(tenant_record) = state
        .depot
        .tenant_get(tenant)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let Some(deployment) = tenant_record.active_deployment.clone() else {
        return Ok(None);
    };
    let artefacts = state
        .depot
        .deployment_artefacts(tenant, &deployment)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("deployment {deployment} is missing"))?;
    let bundle = load_bundle(state, tenant, artefacts.apple_bundle.as_ref()).await?;
    if bundle.policies.is_empty() {
        return Ok(None);
    }
    let facts = policy_facts(device);
    let origin = state.management_url(&tenant_record);
    Ok(Some(build_manifest(
        &bundle,
        &facts,
        &tenant_record.name,
        &origin,
    )))
}

/// Device facts for an Apple device, as the API reports them.
pub fn device_facts(apple: &Apple) -> mttx_api::DeviceFacts {
    let facts = policy_facts(apple);
    mttx_api::DeviceFacts {
        os: facts.os,
        os_version: facts.os_version,
        model: facts.model,
        serial_number: facts.serial_number,
    }
}

/// Platform details for an Apple device.
pub fn device_platform_details(apple: &Apple) -> mttx_api::DevicePlatformDetails {
    mttx_api::DevicePlatformDetails::Apple {
        udid: apple.udid.clone(),
        supervised: apple.facts.supervised,
    }
}
