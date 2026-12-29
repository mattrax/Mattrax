use std::collections::BTreeMap;

use android_dm_declarations::{
    Declaration, DeclarationState, DeclarationStatus, evaluate_declarations,
};
use android_dm_policy::conditions::{FactConstraint, Predicate};
use android_dm_policy::registry::SettingKind;
use android_dm_policy::{
    Conditions, DeviceFacts, ManagementMode, Scope, SettingSpec, SettingValue, setting,
};

use crate::platform::DpmScope;

pub(super) struct EvaluationOutcome {
    pub(super) statuses: BTreeMap<String, DeclarationStatus>,
    pub(super) desired: Vec<DeclarationStatus>,
    pub(super) merged: BTreeMap<String, SettingValue>,
    pub(super) source_map: BTreeMap<String, (String, String)>,
}

pub(super) fn evaluate_manifest(
    declarations: &[Declaration],
    facts: &DeviceFacts,
    mode: ManagementMode,
    sdk_int: u32,
) -> EvaluationOutcome {
    let mut unsupported_reasons: BTreeMap<String, String> = BTreeMap::new();
    let mut filtered = Vec::new();
    for declaration in declarations {
        match validate_declaration(declaration) {
            Ok(()) => filtered.push(declaration.clone()),
            Err(reason) => {
                unsupported_reasons.insert(declaration.id().to_string(), reason);
            }
        }
    }

    let mut evaluation = evaluate_declarations(&filtered, facts);
    loop {
        let status_by_id: BTreeMap<String, &DeclarationStatus> = evaluation
            .statuses
            .iter()
            .map(|status| (status.id.to_string(), status))
            .collect();
        let mut rejected_id: Option<String> = None;
        for declaration in &filtered {
            let (Declaration::Configuration { .. } | Declaration::Management { .. }) = declaration
            else {
                continue;
            };
            let active = status_by_id
                .get(declaration.id().as_str())
                .is_some_and(|status| matches!(status.state, DeclarationState::Active));
            if !active {
                continue;
            }
            if let Err(reason) = device_support(declaration, facts, mode, sdk_int) {
                unsupported_reasons.insert(declaration.id().to_string(), reason);
                rejected_id = Some(declaration.id().to_string());
                break;
            }
        }
        let Some(rejected_id) = rejected_id else {
            break;
        };
        filtered.retain(|candidate| candidate.id().as_str() != rejected_id);
        evaluation = evaluate_declarations(&filtered, facts);
    }

    let eval_statuses: BTreeMap<String, DeclarationStatus> = evaluation
        .statuses
        .iter()
        .cloned()
        .map(|status| (status.id.to_string(), status))
        .collect();

    let mut statuses: BTreeMap<String, DeclarationStatus> = BTreeMap::new();
    for declaration in declarations {
        let id = declaration.id().to_string();
        let token = declaration.token().clone();
        if let Some(reason) = unsupported_reasons.get(&id) {
            statuses.insert(
                id.clone(),
                DeclarationStatus {
                    id: declaration.id().clone(),
                    token,
                    state: DeclarationState::Unsupported {
                        reason: reason.clone(),
                    },
                },
            );
            continue;
        }
        if let Some(status) = eval_statuses.get(&id) {
            statuses.insert(id, status.clone());
            continue;
        }
        // A configuration declaration has no status from evaluate_declarations
        // when no active activation points at it. Report it as inactive, or as
        // unsupported if its activation was unsupported.
        let state = match declaration {
            Declaration::Configuration { .. } => {
                let mut unsupported_reason = None;
                for other in declarations {
                    if let Declaration::Activation { targets, .. } = other
                        && targets.contains(declaration.id())
                    {
                        if let Some(status) = eval_statuses.get(other.id().as_str())
                            && let DeclarationState::Unsupported { reason } = &status.state
                        {
                            unsupported_reason = Some(reason.clone());
                            break;
                        }
                        if let Some(reason) = unsupported_reasons.get(other.id().as_str()) {
                            unsupported_reason = Some(reason.clone());
                            break;
                        }
                    }
                }
                match unsupported_reason {
                    Some(reason) => DeclarationState::Unsupported { reason },
                    None => DeclarationState::Inactive,
                }
            }
            _ => DeclarationState::Inactive,
        };
        statuses.insert(
            id,
            DeclarationStatus {
                id: declaration.id().clone(),
                token,
                state,
            },
        );
    }

    let conflicts = evaluation.conflicts.clone();
    let mut merged = evaluation.settings.clone();
    for conflict in &conflicts {
        merged.remove(&conflict.setting);
        for declaration in declarations {
            if let Declaration::Configuration { id, settings, .. }
            | Declaration::Management { id, settings, .. } = declaration
                && settings.contains_key(&conflict.setting)
                && let Some(status) = statuses.get_mut(id.as_str())
                && matches!(status.state, DeclarationState::Active)
            {
                status.state = DeclarationState::Failed {
                    code: "conflicting-settings".to_owned(),
                };
            }
        }
    }

    let mut source_map = BTreeMap::new();
    for declaration in declarations {
        let settings = match declaration {
            Declaration::Configuration { settings, .. }
            | Declaration::Management { settings, .. } => settings,
            Declaration::Activation { .. } => continue,
        };
        let is_active = statuses
            .get(declaration.id().as_str())
            .is_some_and(|status| matches!(status.state, DeclarationState::Active));
        if !is_active {
            continue;
        }
        for key in settings.keys() {
            if merged.contains_key(key) {
                source_map.entry(key.clone()).or_insert_with(|| {
                    (
                        declaration.id().to_string(),
                        declaration.token().as_hex().to_owned(),
                    )
                });
            }
        }
    }

    let desired: Vec<DeclarationStatus> = statuses.values().cloned().collect();
    EvaluationOutcome {
        statuses,
        desired,
        merged,
        source_map,
    }
}

pub(super) fn finalize_statuses(
    outcome: &EvaluationOutcome,
    declarations: &BTreeMap<String, Declaration>,
    failed: &BTreeMap<String, String>,
) -> Vec<DeclarationStatus> {
    let mut statuses = outcome.statuses.clone();
    for declaration in declarations.values() {
        let id = declaration.id().to_string();
        let Some(status) = statuses.get_mut(&id) else {
            continue;
        };
        if let DeclarationState::Active = status.state {
            let keys: Vec<&String> = match declaration {
                Declaration::Configuration { settings, .. }
                | Declaration::Management { settings, .. } => settings.keys().collect(),
                Declaration::Activation { .. } => Vec::new(),
            };
            if let Some(code) = keys.iter().find_map(|key| failed.get(*key)) {
                status.state = DeclarationState::Failed { code: code.clone() };
            } else if !keys.is_empty() {
                status.state = DeclarationState::Applied;
            }
        }
    }
    statuses.into_values().collect()
}

fn validate_declaration(declaration: &Declaration) -> Result<(), String> {
    let conditions: Option<&Conditions> = match declaration {
        Declaration::Activation { conditions, .. } => conditions.as_ref(),
        Declaration::Management { conditions, .. } => conditions.as_ref(),
        Declaration::Configuration { .. } => None,
    };
    if let Some(conditions) = conditions
        && let Some(reason) = unsupported_condition(conditions)
    {
        return Err(reason);
    }
    let settings = match declaration {
        Declaration::Configuration { settings, .. } | Declaration::Management { settings, .. } => {
            settings
        }
        Declaration::Activation { .. } => return Ok(()),
    };
    for (key, value) in settings {
        let Some(spec) = setting(key) else {
            return Err(format!("unknown_setting:{key}"));
        };
        if !value_matches_kind(spec.kind, value) {
            return Err(format!("invalid_setting_value:{key}"));
        }
    }
    Ok(())
}

fn unsupported_condition(conditions: &Conditions) -> Option<String> {
    let predicate: Predicate = conditions.compile_predicate();
    for constraint in predicate.constraints {
        if let FactConstraint::Unsupported { reason, .. } = constraint {
            return Some(reason);
        }
    }
    None
}

fn value_matches_kind(kind: SettingKind, value: &SettingValue) -> bool {
    matches!(
        (kind, value),
        (SettingKind::Bool, SettingValue::Bool(_))
            | (SettingKind::Enum, SettingValue::Enum(_))
            | (SettingKind::UInt, SettingValue::UInt(_))
            | (SettingKind::Strings, SettingValue::Strings(_))
            | (SettingKind::Networks, SettingValue::Networks(_))
            | (SettingKind::Grants, SettingValue::Grants(_))
            | (SettingKind::Map, SettingValue::Map(_))
            | (SettingKind::Json, SettingValue::Json(_))
    )
}

fn device_support(
    declaration: &Declaration,
    facts: &DeviceFacts,
    mode: ManagementMode,
    sdk_int: u32,
) -> Result<(), String> {
    let settings = match declaration {
        Declaration::Configuration { settings, .. } | Declaration::Management { settings, .. } => {
            settings
        }
        Declaration::Activation { .. } => return Ok(()),
    };
    for key in settings.keys() {
        let Some(spec) = setting(key) else {
            return Err(format!("unknown_setting:{key}"));
        };
        if let Some(reason) = device_setting_support(spec, facts, mode, sdk_int) {
            return Err(reason);
        }
    }
    Ok(())
}

fn device_setting_support(
    spec: &SettingSpec,
    facts: &DeviceFacts,
    mode: ManagementMode,
    sdk_int: u32,
) -> Option<String> {
    if !spec.modes.contains(&mode) {
        return Some(
            if spec.scope == Scope::Device && mode == ManagementMode::WorkProfile {
                "unsupported_scope".to_owned()
            } else {
                "unsupported_management_mode".to_owned()
            },
        );
    }
    if sdk_int < spec.min_api {
        return Some("unsupported_android_version".to_owned());
    }
    if let Some(capability) = spec.requires_capability
        && !facts.capability(capability)
    {
        return Some(if capability == "play_services" {
            "play_services_missing".to_owned()
        } else {
            format!("{capability}_missing")
        });
    }
    None
}

pub(super) fn command_scope(spec: &SettingSpec, mode: ManagementMode) -> DpmScope {
    if mode == ManagementMode::WorkProfile {
        DpmScope::Profile
    } else {
        match spec.scope {
            Scope::Profile => DpmScope::Profile,
            Scope::Device | Scope::Both => DpmScope::Device,
        }
    }
}
