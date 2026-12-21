//! Declarations, manifests and status for Android device management.
//!
//! A policy compiles into immutable declarations. A declaration's identifier is
//! stable across edits while its token hashes the canonical content. A
//! manifest is the immutable set of declaration identifiers and tokens assigned
//! to a device.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use android_dm_policy::{
    ActivationResult, Conditions, DeviceFacts, MergeError, PolicyConflict, PolicyDocument,
    SettingValue, ValidatedPolicy, audit_policy_set, merge_settings,
};
use mttx_domain::Sha256;
use serde::{Deserialize, Serialize};

/// A stable, logical declaration identifier.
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

/// A policy identity: `pol_` followed by a ULID.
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

/// A declaration's content token: SHA-256 of canonical content.
pub type ContentToken = Sha256;

/// An immutable declaration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Declaration {
    /// A configuration declaration holding typed settings.
    Configuration {
        id: DeclarationId,
        token: ContentToken,
        settings: BTreeMap<String, SettingValue>,
    },
    /// An activation declaration selecting configuration declarations.
    Activation {
        id: DeclarationId,
        token: ContentToken,
        #[serde(default)]
        conditions: Option<Conditions>,
        targets: Vec<DeclarationId>,
    },
    /// A management declaration for management-wide settings.
    Management {
        id: DeclarationId,
        token: ContentToken,
        #[serde(default)]
        conditions: Option<Conditions>,
        settings: BTreeMap<String, SettingValue>,
    },
}

impl Declaration {
    /// Construct a configuration declaration and compute its token.
    pub fn configuration(id: DeclarationId, settings: BTreeMap<String, SettingValue>) -> Self {
        let token = hash_declaration_content(&serde_json::json!({
            "kind": "configuration",
            "id": id,
            "settings": settings,
        }));
        Self::Configuration {
            id,
            token,
            settings,
        }
    }

    /// Construct an activation declaration and compute its token.
    pub fn activation(
        id: DeclarationId,
        conditions: Option<Conditions>,
        targets: Vec<DeclarationId>,
    ) -> Self {
        let token = hash_declaration_content(&serde_json::json!({
            "kind": "activation",
            "id": id,
            "conditions": conditions,
            "targets": targets,
        }));
        Self::Activation {
            id,
            token,
            conditions,
            targets,
        }
    }

    /// Construct a management declaration and compute its token.
    pub fn management(
        id: DeclarationId,
        conditions: Option<Conditions>,
        settings: BTreeMap<String, SettingValue>,
    ) -> Self {
        let token = hash_declaration_content(&serde_json::json!({
            "kind": "management",
            "id": id,
            "conditions": conditions,
            "settings": settings,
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

/// A reference to one declaration at a given content token.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DeclarationRef {
    pub id: DeclarationId,
    pub token: ContentToken,
}

/// A policy revision: the combination of declaration tokens it compiled to.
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

/// The result of compiling one policy.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledPolicy {
    pub policy_id: PolicyId,
    pub source_key: String,
    pub revision: PolicyRevision,
    pub declarations: Vec<Declaration>,
    pub activation: Option<DeclarationId>,
}

/// Compile one validated policy into declarations.
///
/// The declaration identifiers derive from the stable policy identity, so
/// editing a policy changes its tokens but never its identifiers.
pub fn compile_policy(
    policy_id: PolicyId,
    source_key: impl Into<String>,
    validated: &ValidatedPolicy,
) -> CompiledPolicy {
    let source_key = source_key.into();
    let conditions = validated.document.conditions.clone();
    let mut configuration_settings = BTreeMap::new();
    let mut management_settings = BTreeMap::new();
    for (key, value) in &validated.settings {
        if key.starts_with("management.") {
            management_settings.insert(key.clone(), value.clone());
        } else {
            configuration_settings.insert(key.clone(), value.clone());
        }
    }

    let mut declarations = Vec::new();
    let mut targets = Vec::new();

    if !configuration_settings.is_empty() {
        let config_id = DeclarationId::new(format!("{policy_id}:configuration"))
            .expect("derived identifier is valid");
        declarations.push(Declaration::configuration(
            config_id.clone(),
            configuration_settings,
        ));
        targets.push(config_id);
    }

    let mut activation = None;
    if !targets.is_empty() {
        let activation_id = DeclarationId::new(format!("{policy_id}:activation"))
            .expect("derived identifier is valid");
        declarations.push(Declaration::activation(
            activation_id.clone(),
            conditions.clone(),
            targets,
        ));
        activation = Some(activation_id);
    }

    if !management_settings.is_empty() {
        let management_id = DeclarationId::new(format!("{policy_id}:management"))
            .expect("derived identifier is valid");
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

/// The compiled output for a whole deployment.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledPolicySet {
    pub policies: Vec<CompiledPolicy>,
    pub declarations: Vec<Declaration>,
    pub manifest: Manifest,
}

/// A policy conflict preventing compilation.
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

/// Compile a full set of policies, refusing conflicting active settings.
pub fn compile_policy_set(
    policies: &[(PolicyId, String, ValidatedPolicy)],
) -> Result<CompiledPolicySet, CompileError> {
    let audit_inputs: Vec<(&str, &ValidatedPolicy)> = policies
        .iter()
        .map(|(_, source, validated)| (source.as_str(), validated))
        .collect();
    let audit = audit_policy_set(&audit_inputs);
    if !audit.is_ok() {
        return Err(CompileError {
            conflicts: audit.conflicts,
        });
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

/// The immutable set of declaration identifiers and tokens assigned to a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub token: ContentToken,
    pub declarations: Vec<DeclarationRef>,
}

impl Manifest {
    /// Build a manifest from references, sorting and deduplicating them.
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
    let mut sorted = declarations.to_vec();
    sorted.sort();
    let bytes = serde_json::to_vec(&sorted).unwrap_or_default();
    Sha256::from_bytes(&bytes)
}

/// The result of comparing a device's manifest token with the desired one.
#[derive(Clone, Debug, PartialEq)]
pub enum ManifestSync {
    Unchanged {
        token: ContentToken,
    },
    Changed {
        manifest: Manifest,
        declarations: Vec<Declaration>,
    },
}

/// Compute what to send to a device.
///
/// `device_manifest` is the manifest matching the device's reported token, or
/// `None` when the server no longer retains it (forcing a full send).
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

    let mut declarations = Vec::new();
    for reference in &desired.declarations {
        let unchanged = device_manifest.is_some_and(|device| device.contains(reference));
        if unchanged {
            continue;
        }
        if let Some(declaration) = available.get(&(reference.id.clone(), reference.token.clone())) {
            declarations.push(declaration.clone());
        }
    }
    ManifestSync::Changed {
        manifest: desired.clone(),
        declarations,
    }
}

/// The state of a declaration on a device.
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

/// The reported status of one declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclarationStatus {
    pub id: DeclarationId,
    pub token: ContentToken,
    #[serde(flatten)]
    pub state: DeclarationState,
}

/// A device's status report with its computed token.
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
    let mut sorted = statuses.to_vec();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let bytes = serde_json::to_vec(&sorted).unwrap_or_default();
    Sha256::from_bytes(&bytes)
}

/// A setting combination conflict encountered while evaluating declarations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationConflict {
    pub setting: String,
    pub message: String,
}

/// The result of evaluating declarations against device facts.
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

/// Evaluate all declarations for device facts and combine active settings.
///
/// Declarations without a condition are always active. Unknown facts or
/// operators make the declaration unsupported, leaving its targets untouched.
pub fn evaluate_declarations(declarations: &[Declaration], facts: &DeviceFacts) -> Evaluation {
    let by_id: BTreeMap<&DeclarationId, &Declaration> = declarations
        .iter()
        .map(|declaration| (declaration.id(), declaration))
        .collect();
    let mut statuses: BTreeMap<DeclarationId, DeclarationStatus> = BTreeMap::new();
    let mut active_configs: Vec<&Declaration> = Vec::new();
    let mut active_management: Vec<&Declaration> = Vec::new();
    let mut evaluation = Evaluation::default();

    for declaration in declarations {
        match declaration {
            Declaration::Configuration { .. } | Declaration::Management { .. } => {
                // Their state is decided by the activation evaluation below or,
                // for management declarations, by their own predicate.
                if let Declaration::Management {
                    id,
                    token,
                    conditions,
                    settings,
                } = declaration
                {
                    let result = match conditions {
                        Some(conditions) => conditions.evaluate(facts),
                        None => ActivationResult::Active,
                    };
                    let state = match result {
                        ActivationResult::Active => {
                            active_management.push(declaration);
                            DeclarationState::Active
                        }
                        ActivationResult::Inactive => DeclarationState::Inactive,
                        ActivationResult::Unsupported(reason) => {
                            evaluation.unsupported.push((id.clone(), reason.clone()));
                            DeclarationState::Unsupported { reason }
                        }
                    };
                    let _ = settings;
                    statuses.insert(
                        id.clone(),
                        DeclarationStatus {
                            id: id.clone(),
                            token: token.clone(),
                            state,
                        },
                    );
                }
            }
            Declaration::Activation {
                id,
                token,
                conditions,
                targets,
            } => {
                let result = match conditions {
                    Some(conditions) => conditions.evaluate(facts),
                    None => ActivationResult::Active,
                };
                match result {
                    ActivationResult::Active => {
                        statuses.insert(
                            id.clone(),
                            DeclarationStatus {
                                id: id.clone(),
                                token: token.clone(),
                                state: DeclarationState::Active,
                            },
                        );
                        for target in targets {
                            if let Some(declaration) = by_id.get(target) {
                                match declaration {
                                    Declaration::Configuration { .. } => {
                                        active_configs.push(declaration)
                                    }
                                    Declaration::Management { .. } => {
                                        active_management.push(declaration)
                                    }
                                    Declaration::Activation { .. } => {}
                                }
                            }
                        }
                    }
                    ActivationResult::Inactive => {
                        statuses.insert(
                            id.clone(),
                            DeclarationStatus {
                                id: id.clone(),
                                token: token.clone(),
                                state: DeclarationState::Inactive,
                            },
                        );
                    }
                    ActivationResult::Unsupported(reason) => {
                        evaluation.unsupported.push((id.clone(), reason.clone()));
                        statuses.insert(
                            id.clone(),
                            DeclarationStatus {
                                id: id.clone(),
                                token: token.clone(),
                                state: DeclarationState::Unsupported { reason },
                            },
                        );
                    }
                }
            }
        }
    }

    // Active configuration declarations. Deduplicate by id, then merge.
    active_configs.sort_by(|a, b| a.id().cmp(b.id()));
    active_configs.dedup_by(|a, b| a.id() == b.id());
    for declaration in &active_configs {
        if let Declaration::Configuration { id, token, .. } = declaration {
            statuses.insert(
                id.clone(),
                DeclarationStatus {
                    id: id.clone(),
                    token: token.clone(),
                    state: DeclarationState::Active,
                },
            );
        }
    }
    active_management.sort_by(|a, b| a.id().cmp(b.id()));
    active_management.dedup_by(|a, b| a.id() == b.id());

    let mut merged: BTreeMap<String, SettingValue> = BTreeMap::new();
    let mut failing: BTreeSet<DeclarationId> = BTreeSet::new();
    for declaration in active_configs.into_iter().chain(active_management) {
        let settings = match declaration {
            Declaration::Configuration { settings, .. }
            | Declaration::Management { settings, .. } => settings,
            Declaration::Activation { .. } => continue,
        };
        for (key, value) in settings {
            match merged.get(key) {
                None => {
                    merged.insert(key.clone(), value.clone());
                }
                Some(existing) => match merge_settings(key, existing, value) {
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
                },
            }
        }
    }

    for id in &failing {
        if let Some(declaration) = by_id.get(id)
            && let Some(status) = statuses.get_mut(id)
        {
            status.state = DeclarationState::Failed {
                code: "conflicting-settings".to_owned(),
            };
            let _ = declaration;
        }
    }
    evaluation.settings = merged;
    evaluation.statuses = statuses.into_values().collect();
    evaluation
}

/// Parse a policy document with a stable source key into a validated policy.
pub fn validate_document(
    document: &PolicyDocument,
) -> Result<ValidatedPolicy, Vec<android_dm_policy::PolicyIssue>> {
    document.validate()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use android_dm_policy::{PolicyPayload, PolicyPlatform};
    use serde_json::Value;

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

    #[test]
    fn tokens_change_but_identifiers_do_not() {
        let id = PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap();
        let a = compile_policy(
            id.clone(),
            "p",
            &validated(&[("cameraDisabled", Value::Bool(true))], None),
        );
        let b = compile_policy(
            id.clone(),
            "p",
            &validated(&[("cameraDisabled", Value::Bool(false))], None),
        );
        assert_eq!(a.declarations[0].id(), b.declarations[0].id());
        assert_ne!(a.declarations[0].token(), b.declarations[0].token());
        assert_ne!(a.revision, b.revision);
    }

    #[test]
    fn manifest_diff_is_incremental_and_full_when_unknown() {
        let id = PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap();
        let first = compile_policy_set(&[(
            id.clone(),
            "p".to_owned(),
            validated(&[("cameraDisabled", Value::Bool(true))], None),
        )])
        .unwrap();
        let second = compile_policy_set(&[(
            id,
            "p".to_owned(),
            validated(
                &[
                    ("cameraDisabled", Value::Bool(true)),
                    ("statusBarDisabled", Value::Bool(true)),
                ],
                None,
            ),
        )])
        .unwrap();

        let available: BTreeMap<_, _> = second
            .declarations
            .iter()
            .map(|d| ((d.id().clone(), d.token().clone()), d.clone()))
            .collect();

        // Same manifest token: nothing is sent.
        assert_eq!(
            diff_manifest(Some(&first.manifest), &first.manifest, &available),
            ManifestSync::Unchanged {
                token: first.manifest.token.clone()
            }
        );

        // Changed configuration declaration only: activation declaration is unchanged.
        match diff_manifest(Some(&first.manifest), &second.manifest, &available) {
            ManifestSync::Changed { declarations, .. } => {
                assert_eq!(declarations.len(), 1);
                assert!(matches!(declarations[0], Declaration::Configuration { .. }));
            }
            other => panic!("expected change, got {other:?}"),
        }

        // Unknown previous manifest: send everything.
        match diff_manifest(None, &second.manifest, &available) {
            ManifestSync::Changed { declarations, .. } => {
                assert_eq!(declarations.len(), second.declarations.len());
            }
            other => panic!("expected full send, got {other:?}"),
        }
    }

    #[test]
    fn conditions_activate_and_combine_most_restrictive() {
        let a = compile_policy_set(&[(
            PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap(),
            "a".to_owned(),
            validated(
                &[
                    ("cameraDisabled", Value::Bool(true)),
                    ("passwords.minimumLength", Value::Number(8.into())),
                ],
                Some(Conditions {
                    constraints: BTreeMap::from([(
                        "os_version".into(),
                        Value::String("> 10".into()),
                    )]),
                }),
            ),
        )])
        .unwrap();
        let b = compile_policy_set(&[(
            PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAW").unwrap(),
            "b".to_owned(),
            validated(
                &[
                    ("cameraDisabled", Value::Bool(false)),
                    ("passwords.minimumLength", Value::Number(12.into())),
                ],
                None,
            ),
        )])
        .unwrap();
        let declarations: Vec<Declaration> =
            a.declarations.into_iter().chain(b.declarations).collect();
        let facts = DeviceFacts {
            os_version: Some("14".into()),
            ..DeviceFacts::default()
        };
        let evaluation = evaluate_declarations(&declarations, &facts);
        assert!(!evaluation.settings.is_empty());
        assert_eq!(
            evaluation.settings.get("cameraDisabled"),
            Some(&SettingValue::Bool(true))
        );
        assert_eq!(
            evaluation.settings.get("passwords.minimumLength"),
            Some(&SettingValue::UInt(12))
        );

        // On Android 10 the conditional policy is inactive.
        let old = DeviceFacts {
            os_version: Some("10".into()),
            ..DeviceFacts::default()
        };
        let evaluation = evaluate_declarations(&declarations, &old);
        assert_eq!(
            evaluation.settings.get("cameraDisabled"),
            Some(&SettingValue::Bool(false))
        );
    }

    #[test]
    fn unknown_fact_is_unsupported_not_inactive() {
        let id = PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap();
        let compiled = compile_policy_set(&[(
            id,
            "p".to_owned(),
            validated(
                &[("cameraDisabled", Value::Bool(true))],
                Some(Conditions {
                    constraints: BTreeMap::from([("magic_fact".into(), Value::Bool(true))]),
                }),
            ),
        )])
        .unwrap();
        let evaluation = evaluate_declarations(&compiled.declarations, &DeviceFacts::default());
        assert!(!evaluation.unsupported.is_empty());
        assert!(evaluation.settings.is_empty());
        assert!(
            evaluation
                .statuses
                .iter()
                .any(|status| matches!(status.state, DeclarationState::Unsupported { .. }))
        );
    }

    #[test]
    fn disjoint_conditions_may_set_different_values() {
        let id_a = PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap();
        let id_b = PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAW").unwrap();
        let result = compile_policy_set(&[
            (
                id_a,
                "a".to_owned(),
                validated(
                    &[(
                        "updates.freezePeriods",
                        serde_json::json!({"start": "01:00"}),
                    )],
                    Some(Conditions {
                        constraints: BTreeMap::from([(
                            "os_version".into(),
                            Value::String("< 14".into()),
                        )]),
                    }),
                ),
            ),
            (
                id_b,
                "b".to_owned(),
                validated(
                    &[(
                        "updates.freezePeriods",
                        serde_json::json!({"start": "02:00"}),
                    )],
                    Some(Conditions {
                        constraints: BTreeMap::from([(
                            "os_version".into(),
                            Value::String(">= 14".into()),
                        )]),
                    }),
                ),
            ),
        ]);
        assert!(result.is_ok());
    }

    #[test]
    fn overlapping_conflicting_values_refuse_compilation() {
        let id_a = PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap();
        let id_b = PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAW").unwrap();
        let result = compile_policy_set(&[
            (
                id_a,
                "a".to_owned(),
                validated(
                    &[(
                        "updates.freezePeriods",
                        serde_json::json!({"start": "01:00"}),
                    )],
                    None,
                ),
            ),
            (
                id_b,
                "b".to_owned(),
                validated(
                    &[(
                        "updates.freezePeriods",
                        serde_json::json!({"start": "02:00"}),
                    )],
                    None,
                ),
            ),
        ]);
        let error = result.unwrap_err();
        assert_eq!(error.conflicts[0].setting, "updates.freezePeriods");
    }
}
