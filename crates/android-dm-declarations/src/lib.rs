use android_dm_policy::{
    ActivationResult, Conditions, DeviceFacts, MergeError, PolicyConflict, SettingValue,
    ValidatedPolicy, audit_policy_set, merge_settings,
};
use mttx_domain::Sha256;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DeclarationId(String);
impl DeclarationId {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 160
            || !value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-' | '.'))
        {
            return Err(format!("invalid declaration identifier '{value}'"));
        }
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for DeclarationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl FromStr for DeclarationId {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PolicyId(String);
impl PolicyId {
    pub fn generate() -> Self {
        Self(format!("pol_{}", ulid::Ulid::generate()))
    }
    pub fn parse(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        let Some(rest) = value.strip_prefix("pol_") else {
            return Err("policy id must start with 'pol_'".to_owned());
        };
        if rest.len() != 26 || ulid::Ulid::from_str(rest).is_err() {
            return Err("policy id must be 'pol_' followed by a 26-character ULID".to_owned());
        }
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for PolicyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
pub type ContentToken = Sha256;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Declaration {
    Configuration {
        id: DeclarationId,
        token: ContentToken,
        settings: BTreeMap<String, SettingValue>,
    },
    Activation {
        id: DeclarationId,
        token: ContentToken,
        #[serde(default)]
        conditions: Option<Conditions>,
        targets: Vec<DeclarationId>,
    },
    Management {
        id: DeclarationId,
        token: ContentToken,
        #[serde(default)]
        conditions: Option<Conditions>,
        settings: BTreeMap<String, SettingValue>,
    },
}
impl Declaration {
    pub fn configuration(id: DeclarationId, settings: BTreeMap<String, SettingValue>) -> Self {
        let token = hash_declaration_content(&serde_json::json!({
            "kind": "configuration", "id": id, "settings": settings,
        }));
        Self::Configuration {
            id,
            token,
            settings,
        }
    }
    pub fn activation(
        id: DeclarationId,
        conditions: Option<Conditions>,
        targets: Vec<DeclarationId>,
    ) -> Self {
        let token = hash_declaration_content(&serde_json::json!({
            "kind": "activation", "id": id, "conditions": conditions, "targets": targets,
        }));
        Self::Activation {
            id,
            token,
            conditions,
            targets,
        }
    }
    pub fn management(
        id: DeclarationId,
        conditions: Option<Conditions>,
        settings: BTreeMap<String, SettingValue>,
    ) -> Self {
        let token = hash_declaration_content(&serde_json::json!({
            "kind": "management", "id": id, "conditions": conditions, "settings": settings,
        }));
        Self::Management {
            id,
            token,
            conditions,
            settings,
        }
    }
    pub fn id(&self) -> &DeclarationId {
        match self {
            Self::Configuration { id, .. }
            | Self::Activation { id, .. }
            | Self::Management { id, .. } => id,
        }
    }
    pub fn token(&self) -> &ContentToken {
        match self {
            Self::Configuration { token, .. }
            | Self::Activation { token, .. }
            | Self::Management { token, .. } => token,
        }
    }
    pub fn reference(&self) -> DeclarationRef {
        DeclarationRef {
            id: self.id().clone(),
            token: self.token().clone(),
        }
    }
}
fn hash_declaration_content(content: &serde_json::Value) -> ContentToken {
    let bytes = serde_json::to_vec(content).unwrap_or_default();
    Sha256::from_bytes(&bytes)
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DeclarationRef {
    pub id: DeclarationId,
    pub token: ContentToken,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyRevision {
    pub tokens: Vec<ContentToken>,
}
impl PolicyRevision {
    pub fn new(mut tokens: Vec<ContentToken>) -> Self {
        tokens.sort_by(|a, b| a.as_hex().cmp(b.as_hex()));
        tokens.dedup();
        Self { tokens }
    }
    pub fn key(&self) -> String {
        self.tokens
            .iter()
            .map(|token| token.as_hex())
            .collect::<Vec<_>>()
            .join(",")
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledPolicy {
    pub policy_id: PolicyId,
    pub source_key: String,
    pub revision: PolicyRevision,
    pub declarations: Vec<Declaration>,
    pub activation: Option<DeclarationId>,
}
pub fn compile_policy(
    policy_id: PolicyId,
    source_key: impl Into<String>,
    validated: &ValidatedPolicy,
) -> CompiledPolicy {
    let source_key = source_key.into();
    let conditions = validated.document.conditions.clone();
    let (management_settings, configuration_settings): (BTreeMap<_, _>, BTreeMap<_, _>) = validated
        .settings
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .partition(|(key, _)| key.starts_with("management."));
    let mut declarations = Vec::new();
    let mut targets = Vec::new();
    if !configuration_settings.is_empty() {
        let config_id =
            DeclarationId::new(format!("{policy_id}:configuration")).expect("valid identifier");
        declarations.push(Declaration::configuration(
            config_id.clone(),
            configuration_settings,
        ));
        targets.push(config_id);
    }
    let mut activation = None;
    if !targets.is_empty() {
        let activation_id =
            DeclarationId::new(format!("{policy_id}:activation")).expect("valid identifier");
        declarations.push(Declaration::activation(
            activation_id.clone(),
            conditions.clone(),
            targets,
        ));
        activation = Some(activation_id);
    }
    if !management_settings.is_empty() {
        let management_id =
            DeclarationId::new(format!("{policy_id}:management")).expect("valid identifier");
        declarations.push(Declaration::management(
            management_id,
            conditions,
            management_settings,
        ));
    }
    let revision = PolicyRevision::new(
        declarations
            .iter()
            .map(|declaration| declaration.token().clone())
            .collect(),
    );
    CompiledPolicy {
        policy_id,
        source_key,
        revision,
        declarations,
        activation,
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledPolicySet {
    pub policies: Vec<CompiledPolicy>,
    pub declarations: Vec<Declaration>,
    pub manifest: Manifest,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError {
    pub conflicts: Vec<PolicyConflict>,
}
impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, conflict) in self.conflicts.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{conflict}")?;
        }
        Ok(())
    }
}
pub fn compile_policy_set(
    policies: &[(PolicyId, String, ValidatedPolicy)],
) -> Result<CompiledPolicySet, CompileError> {
    let audit_inputs: Vec<(&str, &ValidatedPolicy)> = policies
        .iter()
        .map(|(_, source, validated)| (source.as_str(), validated))
        .collect();
    let conflicts = audit_policy_set(&audit_inputs);
    if !conflicts.is_empty() {
        return Err(CompileError { conflicts });
    }
    let mut compiled = Vec::with_capacity(policies.len());
    let mut declarations = Vec::new();
    for (policy_id, source, validated) in policies {
        let policy = compile_policy(policy_id.clone(), source.clone(), validated);
        declarations.extend(policy.declarations.iter().cloned());
        compiled.push(policy);
    }
    let manifest = Manifest::from_declarations(&declarations);
    Ok(CompiledPolicySet {
        policies: compiled,
        declarations,
        manifest,
    })
}
impl CompiledPolicySet {
    pub fn declaration(&self, id: &DeclarationId) -> Option<&Declaration> {
        self.declarations
            .iter()
            .find(|declaration| declaration.id() == id)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub token: ContentToken,
    pub declarations: Vec<DeclarationRef>,
}
impl Manifest {
    pub fn new(mut declarations: Vec<DeclarationRef>) -> Self {
        declarations.sort();
        declarations.dedup_by(|a, b| a.id == b.id && a.token == b.token);
        let token = hash_manifest(&declarations);
        Self {
            token,
            declarations,
        }
    }
    pub fn from_declarations(declarations: &[Declaration]) -> Self {
        Self::new(declarations.iter().map(Declaration::reference).collect())
    }
    pub fn contains(&self, reference: &DeclarationRef) -> bool {
        self.declarations.binary_search(reference).is_ok()
    }
}
fn hash_manifest(declarations: &[DeclarationRef]) -> ContentToken {
    let bytes = serde_json::to_vec(declarations).unwrap_or_default();
    Sha256::from_bytes(&bytes)
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManifestSync {
    Unchanged {
        token: ContentToken,
    },
    Changed {
        manifest: Manifest,
        declarations: Vec<Declaration>,
    },
}
pub fn diff_manifest(
    device_manifest: Option<&Manifest>,
    desired: &Manifest,
    available: &BTreeMap<(DeclarationId, ContentToken), Declaration>,
) -> ManifestSync {
    if let Some(device) = device_manifest
        && device.token == desired.token
    {
        return ManifestSync::Unchanged {
            token: desired.token.clone(),
        };
    }
    let declarations = desired
        .declarations
        .iter()
        .filter(|reference| !device_manifest.is_some_and(|device| device.contains(reference)))
        .filter_map(|reference| {
            available
                .get(&(reference.id.clone(), reference.token.clone()))
                .cloned()
        })
        .collect();
    ManifestSync::Changed {
        manifest: desired.clone(),
        declarations,
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DeclarationState {
    Inactive,
    Active,
    Applied,
    Failed { code: String },
    Unsupported { reason: String },
    Released,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclarationStatus {
    pub id: DeclarationId,
    pub token: ContentToken,
    #[serde(flatten)]
    pub state: DeclarationState,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReport {
    pub token: ContentToken,
    pub statuses: Vec<DeclarationStatus>,
}
impl StatusReport {
    pub fn new(mut statuses: Vec<DeclarationStatus>) -> Self {
        statuses.sort_by(|a, b| a.id.cmp(&b.id));
        let token = hash_statuses(&statuses);
        Self { token, statuses }
    }
    pub fn empty() -> Self {
        Self::new(Vec::new())
    }
}
fn hash_statuses(statuses: &[DeclarationStatus]) -> ContentToken {
    let bytes = serde_json::to_vec(statuses).unwrap_or_default();
    Sha256::from_bytes(&bytes)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationConflict {
    pub setting: String,
    pub message: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Evaluation {
    pub statuses: Vec<DeclarationStatus>,
    pub settings: BTreeMap<String, SettingValue>,
    pub conflicts: Vec<EvaluationConflict>,
    pub unsupported: Vec<(DeclarationId, String)>,
}
impl Evaluation {
    pub fn status_report(&self) -> StatusReport {
        StatusReport::new(self.statuses.clone())
    }
}
fn declaration_status(
    id: &DeclarationId,
    token: &ContentToken,
    state: DeclarationState,
) -> DeclarationStatus {
    DeclarationStatus {
        id: id.clone(),
        token: token.clone(),
        state,
    }
}
fn evaluate_conditions(conditions: Option<&Conditions>, facts: &DeviceFacts) -> ActivationResult {
    match conditions {
        Some(conditions) => conditions.evaluate(facts),
        None => ActivationResult::Active,
    }
}
fn result_state(
    evaluation: &mut Evaluation,
    id: &DeclarationId,
    result: ActivationResult,
) -> DeclarationState {
    match result {
        ActivationResult::Active => DeclarationState::Active,
        ActivationResult::Inactive => DeclarationState::Inactive,
        ActivationResult::Unsupported(reason) => {
            evaluation.unsupported.push((id.clone(), reason.clone()));
            DeclarationState::Unsupported { reason }
        }
    }
}
pub fn evaluate_declarations(declarations: &[Declaration], facts: &DeviceFacts) -> Evaluation {
    let by_id: BTreeMap<&DeclarationId, &Declaration> =
        declarations.iter().map(|d| (d.id(), d)).collect();
    let mut statuses: BTreeMap<DeclarationId, DeclarationStatus> = BTreeMap::new();
    let mut active_configs: BTreeMap<&DeclarationId, &Declaration> = BTreeMap::new();
    let mut active_management: BTreeMap<&DeclarationId, &Declaration> = BTreeMap::new();
    let mut evaluation = Evaluation::default();
    for declaration in declarations {
        let (id, token, conditions) = match declaration {
            Declaration::Configuration { .. } => continue,
            Declaration::Management {
                id,
                token,
                conditions,
                ..
            } => (id, token, conditions),
            Declaration::Activation {
                id,
                token,
                conditions,
                ..
            } => (id, token, conditions),
        };
        let state = result_state(
            &mut evaluation,
            id,
            evaluate_conditions(conditions.as_ref(), facts),
        );
        if state == DeclarationState::Active {
            match declaration {
                Declaration::Management { .. } => {
                    active_management.insert(id, declaration);
                }
                Declaration::Activation { targets, .. } => {
                    for target in targets {
                        if let Some(found) = by_id.get(target) {
                            match found {
                                Declaration::Configuration { .. } => {
                                    active_configs.insert(found.id(), found);
                                }
                                Declaration::Management { .. } => {
                                    active_management.insert(found.id(), found);
                                }
                                Declaration::Activation { .. } => {}
                            }
                        }
                    }
                }
                Declaration::Configuration { .. } => {}
            }
        }
        statuses.insert(id.clone(), declaration_status(id, token, state));
    }
    for declaration in active_configs.values() {
        if let Declaration::Configuration { id, token, .. } = declaration {
            statuses.insert(
                id.clone(),
                declaration_status(id, token, DeclarationState::Active),
            );
        }
    }
    let mut merged: BTreeMap<String, SettingValue> = BTreeMap::new();
    let mut failing: BTreeSet<DeclarationId> = BTreeSet::new();
    for declaration in active_configs
        .into_values()
        .chain(active_management.into_values())
    {
        let settings = match declaration {
            Declaration::Configuration { settings, .. }
            | Declaration::Management { settings, .. } => settings,
            Declaration::Activation { .. } => continue,
        };
        for (key, value) in settings {
            let Some(existing) = merged.get(key) else {
                merged.insert(key.clone(), value.clone());
                continue;
            };
            match merge_settings(key, existing, value) {
                Ok(combined) => {
                    merged.insert(key.clone(), combined);
                }
                Err(MergeError { message }) => {
                    evaluation.conflicts.push(EvaluationConflict {
                        setting: key.clone(),
                        message,
                    });
                    failing.insert(declaration.id().clone());
                }
            }
        }
    }
    for id in &failing {
        if let Some(status) = statuses.get_mut(id) {
            status.state = DeclarationState::Failed {
                code: "conflicting-settings".to_owned(),
            };
        }
    }
    evaluation.settings = merged;
    evaluation.statuses = statuses.into_values().collect();
    evaluation
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use android_dm_policy::{PolicyDocument, PolicyPayload, PolicyPlatform};
    use serde_json::Value;
    fn id(suffix: &str) -> PolicyId {
        PolicyId::parse(format!("pol_01ARZ3NDEKTSV4RRFFQ69G5FA{suffix}")).unwrap()
    }
    fn condition(version: &str) -> Option<Conditions> {
        Some(Conditions {
            constraints: BTreeMap::from([("os_version".into(), Value::String(version.into()))]),
        })
    }
    fn validated(settings: &[(&str, Value)], conditions: Option<Conditions>) -> ValidatedPolicy {
        PolicyDocument {
            platform: PolicyPlatform::Android,
            id: None,
            conditions,
            payload: PolicyPayload {
                settings: settings
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), value.clone()))
                    .collect(),
            },
        }
        .validate()
        .expect("valid policy")
    }
    fn freeze(start: &str) -> Value {
        serde_json::json!({ "start": start })
    }
    #[rustfmt::skip]
    #[test]
    fn tokens_change_but_identifiers_do_not() {
        let a = compile_policy(id("V"), "p", &validated(&[("cameraDisabled", Value::Bool(true))], None)); let b = compile_policy(id("V"), "p", &validated(&[("cameraDisabled", Value::Bool(false))], None)); assert_eq!(a.declarations[0].id(), b.declarations[0].id()); assert_ne!(a.declarations[0].token(), b.declarations[0].token()); assert_ne!(a.revision, b.revision);
    }
    #[rustfmt::skip]
    #[test]
    fn manifest_diff_is_incremental_and_full_when_unknown() {
        let first = compile_policy_set(&[(id("V"), "p".to_owned(), validated(&[("cameraDisabled", Value::Bool(true))], None))]).unwrap(); let second = compile_policy_set(&[(id("V"), "p".to_owned(), validated(&[("cameraDisabled", Value::Bool(true)), ("statusBarDisabled", Value::Bool(true))], None))]).unwrap(); let available: BTreeMap<_, _> = second.declarations.iter().map(|d| ((d.id().clone(), d.token().clone()), d.clone())).collect(); assert_eq!(diff_manifest(Some(&first.manifest), &first.manifest, &available), ManifestSync::Unchanged { token: first.manifest.token.clone() }); match diff_manifest(Some(&first.manifest), &second.manifest, &available) { ManifestSync::Changed { declarations, .. } => { assert_eq!(declarations.len(), 1); assert!(matches!(declarations[0], Declaration::Configuration { .. })); } other => panic!("expected change, got {other:?}"), } match diff_manifest(None, &second.manifest, &available) { ManifestSync::Changed { declarations, .. } => assert_eq!(declarations.len(), second.declarations.len()), other => panic!("expected full send, got {other:?}"), }
    }
    #[rustfmt::skip]
    #[test]
    fn conditions_activate_and_combine_most_restrictive() {
        let a = compile_policy_set(&[(id("V"), "a".to_owned(), validated(&[("cameraDisabled", Value::Bool(true)), ("passwords.minimumLength", Value::Number(8.into()))], condition("> 10")))]).unwrap(); let b = compile_policy_set(&[(id("W"), "b".to_owned(), validated(&[("cameraDisabled", Value::Bool(false)), ("passwords.minimumLength", Value::Number(12.into()))], None))]).unwrap(); let declarations: Vec<Declaration> = a.declarations.into_iter().chain(b.declarations).collect(); let evaluate = |version: &str| evaluate_declarations(&declarations, &DeviceFacts { os_version: Some(version.into()), ..DeviceFacts::default() }); let evaluation = evaluate("14"); assert!(!evaluation.settings.is_empty()); assert_eq!(evaluation.settings.get("cameraDisabled"), Some(&SettingValue::Bool(true))); assert_eq!(evaluation.settings.get("passwords.minimumLength"), Some(&SettingValue::UInt(12))); assert_eq!(evaluate("10").settings.get("cameraDisabled"), Some(&SettingValue::Bool(false)));
    }
    #[rustfmt::skip]
    #[test]
    fn unknown_fact_is_unsupported_not_inactive() {
        let compiled = compile_policy_set(&[(id("V"), "p".to_owned(), validated(&[("cameraDisabled", Value::Bool(true))], Some(Conditions { constraints: BTreeMap::from([("magic_fact".into(), Value::Bool(true))]) })))]).unwrap(); let evaluation = evaluate_declarations(&compiled.declarations, &DeviceFacts::default()); assert!(!evaluation.unsupported.is_empty()); assert!(evaluation.settings.is_empty()); assert!(evaluation.statuses.iter().any(|status| matches!(status.state, DeclarationState::Unsupported { .. })));
    }
    #[rustfmt::skip]
    #[test]
    fn disjoint_conditions_may_set_different_values() {
        let result = compile_policy_set(&[ (id("V"), "a".to_owned(), validated(&[("updates.freezePeriods", freeze("01:00"))], condition("< 14"))), (id("W"), "b".to_owned(), validated(&[("updates.freezePeriods", freeze("02:00"))], condition(">= 14"))), ]); assert!(result.is_ok());
    }
    #[rustfmt::skip]
    #[test]
    fn overlapping_conflicting_values_refuse_compilation() {
        let result = compile_policy_set(&[ (id("V"), "a".to_owned(), validated(&[("updates.freezePeriods", freeze("01:00"))], None)), (id("W"), "b".to_owned(), validated(&[("updates.freezePeriods", freeze("02:00"))], None)), ]); assert_eq!(result.unwrap_err().conflicts[0].setting, "updates.freezePeriods");
    }
}
