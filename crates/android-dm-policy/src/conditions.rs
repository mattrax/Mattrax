use crate::{PolicyIssue, registry::ManagementMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

crate::table_structs! {
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
    #[serde(transparent)]
    pub struct Conditions { pub constraints: BTreeMap<String, Value> }
    #[derive(Clone, Debug, PartialEq, Eq, Default)]
    pub struct VersionConstraint { pub min: Option<VersionBound>, pub max: Option<VersionBound>, pub excluded: Vec<Version> }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct VersionBound { pub version: Version, pub inclusive: bool }
}
#[derive(Clone, Debug)]
pub struct Version(pub Vec<u64>);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        Some(Self(
            text.split('.')
                .map(|part| part.parse().ok())
                .collect::<Option<_>>()?,
        ))
    }
    pub fn from_u32(value: u32) -> Self {
        Self(vec![u64::from(value)])
    }
}
impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Version {}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let component = |version: &Self, i: usize| version.0.get(i).copied().unwrap_or(0);
        (0..self.0.len().max(other.0.len()))
            .map(|i| component(self, i).cmp(&component(other, i)))
            .find(|ordering| ordering.is_ne())
            .unwrap_or(Ordering::Equal)
    }
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self.0.iter().map(u64::to_string).collect();
        f.write_str(&parts.join("."))
    }
}
impl VersionBound {
    fn new(version: Version, inclusive: bool) -> Self {
        Self { version, inclusive }
    }
    fn admits(&self, version: &Version, lower: bool) -> bool {
        let ordering = version.cmp(&self.version);
        let in_range = if lower {
            ordering != Ordering::Less
        } else {
            ordering != Ordering::Greater
        };
        in_range && (self.inclusive || ordering != Ordering::Equal)
    }
}
impl VersionConstraint {
    pub fn parse(text: &str) -> Result<Self, String> {
        const OPS: [&str; 7] = [">=", "<=", "==", "!=", ">", "<", "="];
        let mut constraint = Self::default();
        for clause in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((start, end)) = clause
                .split_once("..")
                .or_else(|| clause.split_once(" - "))
                .or_else(|| split_dash_range(clause))
            {
                let start =
                    Version::parse(start).ok_or_else(|| format!("invalid version '{start}'"))?;
                let end = Version::parse(end).ok_or_else(|| format!("invalid version '{end}'"))?;
                if start > end {
                    return Err(format!("range '{clause}' is empty"));
                }
                constraint.apply_min(VersionBound::new(start, true));
                constraint.apply_max(VersionBound::new(end, true));
                continue;
            }
            let Some((op, rest)) = OPS
                .iter()
                .find_map(|op| clause.strip_prefix(op).map(|rest| (*op, rest)))
            else {
                let version = Version::parse(clause)
                    .ok_or_else(|| format!("invalid version constraint '{clause}'"))?;
                constraint.apply_min(VersionBound::new(version.clone(), true));
                constraint.apply_max(VersionBound::new(version, true));
                continue;
            };
            let version =
                Version::parse(rest).ok_or_else(|| format!("invalid version '{}'", rest.trim()))?;
            match op {
                ">=" => constraint.apply_min(VersionBound::new(version, true)),
                ">" => constraint.apply_min(VersionBound::new(version, false)),
                "<=" => constraint.apply_max(VersionBound::new(version, true)),
                "<" => constraint.apply_max(VersionBound::new(version, false)),
                "!=" => constraint.excluded.push(version),
                _ => {
                    constraint.apply_min(VersionBound::new(version.clone(), true));
                    constraint.apply_max(VersionBound::new(version, true));
                }
            }
        }
        if constraint.bounds_empty() {
            return Err("version range is empty".to_owned());
        }
        Ok(constraint)
    }
    fn apply_min(&mut self, bound: VersionBound) {
        if self.min.as_ref().is_none_or(|e| {
            bound.version > e.version || (bound.version == e.version && !bound.inclusive)
        }) {
            self.min = Some(bound);
        }
    }
    fn apply_max(&mut self, bound: VersionBound) {
        if self.max.as_ref().is_none_or(|e| {
            bound.version < e.version || (bound.version == e.version && !bound.inclusive)
        }) {
            self.max = Some(bound);
        }
    }
    fn bounds_empty(&self) -> bool {
        match (&self.min, &self.max) {
            (Some(min), Some(max)) if min.version == max.version => {
                !(min.inclusive && max.inclusive)
            }
            (Some(min), Some(max)) => min.version > max.version,
            _ => false,
        }
    }
    pub fn matches(&self, version: &Version) -> bool {
        self.min
            .as_ref()
            .is_none_or(|min| min.admits(version, true))
            && self
                .max
                .as_ref()
                .is_none_or(|max| max.admits(version, false))
            && !self.excluded.contains(version)
    }
    pub fn is_disjoint(&self, other: &Self) -> bool {
        let mut combined = self.clone();
        if let Some(min) = &other.min {
            combined.apply_min(min.clone());
        }
        if let Some(max) = &other.max {
            combined.apply_max(max.clone());
        }
        if combined.bounds_empty() {
            return true;
        }
        match (&combined.min, &combined.max) {
            (Some(min), Some(max)) if min.version == max.version => self
                .excluded
                .iter()
                .chain(&other.excluded)
                .any(|excluded| *excluded == min.version),
            _ => false,
        }
    }
}
fn split_dash_range(clause: &str) -> Option<(&str, &str)> {
    let (start, end) = clause.split_once('-')?;
    let (start, end) = (start.trim(), end.trim());
    (!start.is_empty() && !end.is_empty()).then_some((start, end))
}
crate::table_enums! {
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum FactConstraint {
        Version { fact: String, constraint: VersionConstraint },
        ManagementMode { allowed: Vec<ManagementMode> },
        Capability { name: String, expected: bool },
        Unsupported { fact: String, reason: String }
    }
}
impl FactConstraint {
    fn disjoint_from(&self, other: &Self) -> bool {
        match self {
            Self::Version { fact, constraint } => matches!(
                other,
                Self::Version { fact: other_fact, constraint: other_constraint }
                    if fact == other_fact && constraint.is_disjoint(other_constraint)
            ),
            Self::ManagementMode { allowed } => matches!(
                other,
                Self::ManagementMode { allowed: other }
                    if !allowed.iter().any(|mode| other.contains(mode))
            ),
            Self::Capability { name, expected } => matches!(
                other,
                Self::Capability { name: other_name, expected: other_expected }
                    if name == other_name && expected != other_expected
            ),
            Self::Unsupported { .. } => false,
        }
    }
}
crate::table_structs! {
    #[derive(Clone, Debug, PartialEq, Eq, Default)]
    pub struct Predicate { pub constraints: Vec<FactConstraint> }
}
impl Predicate {
    pub fn is_empty(&self) -> bool {
        self.constraints.is_empty()
    }
    pub fn evaluate(&self, facts: &DeviceFacts) -> ActivationResult {
        if let Some(reason) = self
            .constraints
            .iter()
            .find_map(|constraint| match constraint {
                FactConstraint::Unsupported { reason, .. } => Some(reason.clone()),
                _ => None,
            })
        {
            return ActivationResult::Unsupported(reason);
        }
        let active = self.constraints.iter().all(|constraint| match constraint {
            FactConstraint::Version { fact, constraint } => {
                let version = if fact == "sdk_int" {
                    facts.sdk_int.map(Version::from_u32)
                } else {
                    facts.version()
                };
                version.is_some_and(|version| constraint.matches(&version))
            }
            FactConstraint::ManagementMode { allowed } => facts
                .management_mode
                .is_some_and(|mode| allowed.contains(&mode)),
            FactConstraint::Capability { name, expected } => facts.capability(name) == *expected,
            FactConstraint::Unsupported { .. } => true,
        });
        if active {
            ActivationResult::Active
        } else {
            ActivationResult::Inactive
        }
    }
}
crate::table_enums! {
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum ActivationResult { Active, Inactive, Unsupported(String) }
}
crate::table_structs! {
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
    pub struct DeviceFacts { #[serde(default)] pub os_version: Option<String>, #[serde(default)] pub sdk_int: Option<u32>, #[serde(default)] pub management_mode: Option<ManagementMode>, #[serde(default)] pub capabilities: BTreeSet<String> }
}
impl DeviceFacts {
    pub fn capability(&self, name: &str) -> bool {
        self.capabilities.contains(name)
    }
    pub fn version(&self) -> Option<Version> {
        self.os_version.as_deref().and_then(Version::parse)
    }
}
fn is_version_fact(fact: &str) -> bool {
    matches!(fact, "os_version" | "android_version" | "sdk_int")
}
fn fact_unsupported(fact: &str, reason: impl Into<String>) -> FactConstraint {
    FactConstraint::Unsupported {
        fact: fact.to_owned(),
        reason: reason.into(),
    }
}
fn compile_fact(fact: &str, value: &Value) -> Result<Vec<FactConstraint>, String> {
    match fact {
        "management_mode" => parse_modes(value)
            .filter(|modes| !modes.is_empty())
            .map(|allowed| vec![FactConstraint::ManagementMode { allowed }])
            .ok_or_else(|| {
                "management_mode must be work_profile, device_owner or a list of them".to_owned()
            }),
        "capabilities" | "requires_capabilities" => parse_capabilities(value)
            .map(|names| {
                names
                    .into_iter()
                    .map(|name| FactConstraint::Capability {
                        name,
                        expected: true,
                    })
                    .collect()
            })
            .ok_or_else(|| "capabilities must be a capability name or list of names".to_owned()),
        fact if is_version_fact(fact) => value_to_text(value)
            .and_then(|text| VersionConstraint::parse(&text).ok())
            .map(|constraint| {
                vec![FactConstraint::Version {
                    fact: fact.to_owned(),
                    constraint,
                }]
            })
            .ok_or_else(|| format!("invalid version constraint for '{fact}'")),
        other if other.starts_with("has_") || other.starts_with("is_") => {
            let expected = value
                .as_bool()
                .ok_or_else(|| format!("capability fact '{other}' must be a boolean"))?;
            if let Some(name) = other.strip_prefix("has_") {
                return Ok(vec![FactConstraint::Capability {
                    name: name.to_owned(),
                    expected,
                }]);
            }
            if other == "is_work_profile" || other == "is_device_owner" {
                let device_owner = (other == "is_work_profile") != expected;
                let mode = if device_owner {
                    ManagementMode::DeviceOwner
                } else {
                    ManagementMode::WorkProfile
                };
                return Ok(vec![FactConstraint::ManagementMode {
                    allowed: vec![mode],
                }]);
            }
            Err(format!("unknown fact '{other}'"))
        }
        _ => Err(format!("unknown fact '{fact}'")),
    }
}
impl Conditions {
    pub fn compile_predicate(&self) -> Predicate {
        let mut constraints = Vec::new();
        for (fact, value) in &self.constraints {
            match compile_fact(fact, value) {
                Ok(compiled) => constraints.extend(compiled),
                Err(reason) => constraints.push(fact_unsupported(fact, reason)),
            }
        }
        Predicate { constraints }
    }
    pub fn validate(&self, pointer: &str) -> Vec<PolicyIssue> {
        let mut issues = Vec::new();
        for (fact, value) in &self.constraints {
            let pointer = format!("{pointer}/{fact}");
            if value.is_null() {
                issues.push(PolicyIssue::new(
                    "invalid-condition",
                    pointer.clone(),
                    format!("condition '{fact}' must have a value"),
                ));
            }
            if is_version_fact(fact) && value_to_text(value).is_none() {
                issues.push(PolicyIssue::new(
                    "invalid-condition",
                    pointer,
                    format!("condition '{fact}' must be a version string or number"),
                ));
            }
        }
        issues
    }
    pub fn canonicalize(&mut self) {}
    pub fn evaluate(&self, facts: &DeviceFacts) -> ActivationResult {
        self.compile_predicate().evaluate(facts)
    }
}
pub fn predicates_disjoint(a: &Predicate, b: &Predicate) -> bool {
    a.constraints
        .iter()
        .any(|left| b.constraints.iter().any(|right| left.disjoint_from(right)))
}
fn value_to_text(value: &Value) -> Option<String> {
    match value {
        Value::String(t) => Some(t.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
fn parse_modes(value: &Value) -> Option<Vec<ManagementMode>> {
    match value {
        Value::String(t) => parse_mode(t).map(|mode| vec![mode]),
        Value::Array(items) => items.iter().map(|i| parse_mode(i.as_str()?)).collect(),
        _ => None,
    }
}
fn parse_mode(text: &str) -> Option<ManagementMode> {
    match text {
        "device_owner" | "deviceOwner" | "DO" => Some(ManagementMode::DeviceOwner),
        "work_profile" | "workProfile" | "PO" => Some(ManagementMode::WorkProfile),
        _ => None,
    }
}
fn parse_capabilities(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(t) => Some(vec![t.clone()]),
        Value::Array(items) => items
            .iter()
            .map(|i| i.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;
    fn constraint(text: &str) -> VersionConstraint {
        VersionConstraint::parse(text).unwrap()
    }
    fn matches(text: &str, version: &str) -> bool {
        constraint(text).matches(&Version::parse(version).unwrap())
    }
    fn conditions(value: Value) -> Conditions {
        serde_json::from_value(value).unwrap()
    }
    fn facts(os_version: Option<&str>, sdk_int: Option<u32>) -> DeviceFacts {
        DeviceFacts {
            os_version: os_version.map(str::to_owned),
            sdk_int,
            management_mode: Some(ManagementMode::DeviceOwner),
            capabilities: BTreeSet::new(),
        }
    }
    fn disjoint(a: Value, b: Value) -> bool {
        predicates_disjoint(
            &conditions(a).compile_predicate(),
            &conditions(b).compile_predicate(),
        )
    }
    #[rustfmt::skip]
    #[test]
    fn trailing_zero_components_compare_equal() {
        assert!(matches("= 14", "14.0")); assert!(matches("<= 14", "14.0.0")); assert!(!matches("!= 14", "14.0")); assert!(!matches("< 14", "14.0")); assert!(matches("< 14.0.1", "14"));
    }
    #[rustfmt::skip]
    #[test]
    fn components_compare_numerically_not_lexically() {
        assert!(matches(">= 9", "10")); assert!(matches("< 8.10", "8.9")); assert!(!matches("< 8.10", "8.10.0"));
    }
    #[rustfmt::skip]
    #[test]
    fn greater_than_is_strict_at_every_component() {
        assert!(matches("> 13", "13.1")); assert!(!matches("> 13", "13")); assert!(!matches("> 13", "13.0")); assert!(matches("> 10.5", "10.6")); assert!(!matches("> 10.5", "10.5"));
    }
    #[rustfmt::skip]
    #[test]
    fn exclusivity_belongs_to_the_bound_that_wins() {
        for text in ["< 16, <= 14", "<= 14, < 16"] { assert!(matches(text, "14"), "{text} should include 14"); assert!(!matches(text, "15"), "{text} should exclude 15"); } for text in ["> 12, >= 14", ">= 14, > 12"] { assert!(matches(text, "14"), "{text} should include 14"); } assert!(!matches(">= 14, > 14", "14")); assert!(!matches("<= 14, < 14", "14"));
    }
    #[rustfmt::skip]
    #[test]
    fn ranges_include_both_ends() {
        for text in ["11-13", "11..13", "11 - 13"] { assert!(!matches(text, "10"), "{text}"); assert!(matches(text, "11"), "{text}"); assert!(matches(text, "13"), "{text}"); assert!(!matches(text, "14"), "{text}"); }
    }
    #[rustfmt::skip]
    #[test]
    fn empty_ranges_are_rejected() {
        for text in ["> 14, < 14", "> 14, <= 14", ">= 14, < 14", "14-12", "= 13, = 14"] { assert!(VersionConstraint::parse(text).is_err(), "{text}"); } assert!(VersionConstraint::parse(">= 14, <= 14").is_ok());
    }
    #[rustfmt::skip]
    #[test]
    fn malformed_versions_are_rejected() {
        for text in [">= banana", ">= 14.", ">= .14", ">= 1..2.3", "~14", ">= -1"] { assert!(VersionConstraint::parse(text).is_err(), "{text}"); }
    }
    #[rustfmt::skip]
    #[test]
    fn os_version_conditions_ignore_the_api_level() {
        let condition = conditions(json!({ "os_version": "< 15" })); assert_eq!(condition.evaluate(&facts(None, Some(34))), ActivationResult::Inactive); assert_eq!(condition.evaluate(&facts(Some("VanillaIceCream"), Some(35))), ActivationResult::Inactive); assert_eq!(condition.evaluate(&facts(Some("14"), Some(34))), ActivationResult::Active);
    }
    #[rustfmt::skip]
    #[test]
    fn sdk_int_conditions_use_only_the_api_level() {
        let condition = conditions(json!({ "sdk_int": ">= 33" })); assert_eq!(condition.evaluate(&facts(Some("99"), Some(32))), ActivationResult::Inactive); assert_eq!(condition.evaluate(&facts(Some("13"), Some(33))), ActivationResult::Active); assert_eq!(condition.evaluate(&facts(Some("13"), None)), ActivationResult::Inactive);
    }
    #[rustfmt::skip]
    #[test]
    fn numeric_condition_values_are_exact_versions() {
        let condition = conditions(json!({ "sdk_int": 34 })); assert_eq!(condition.evaluate(&facts(None, Some(34))), ActivationResult::Active); assert_eq!(condition.evaluate(&facts(None, Some(35))), ActivationResult::Inactive);
    }
    #[rustfmt::skip]
    #[test]
    fn unsupported_constraints_win_over_inactive_ones() {
        for value in [ json!({ "management_mode": "work_profile", "zz_unknown": true }), json!({ "aa_unknown": true, "management_mode": "work_profile" }), json!({ "has_nfc": "yes", "management_mode": "work_profile" }), json!({ "is_rooted": true }), json!({ "management_mode": "kiosk" }), json!({ "management_mode": [] }), json!({ "os_version": ">= soon" }), json!({ "capabilities": [1] }), ] { assert!(matches!(conditions(value.clone()).evaluate(&facts(Some("14"), Some(34))), ActivationResult::Unsupported(_)), "{value}"); }
    }
    #[rustfmt::skip]
    #[test]
    fn management_mode_and_capability_facts() {
        let device = DeviceFacts { capabilities: BTreeSet::from(["nfc".to_owned()]), ..facts(Some("14"), Some(34)) }; for (value, expected) in [ (json!({ "management_mode": "device_owner" }), true), (json!({ "management_mode": ["work_profile", "DO"] }), true), (json!({ "management_mode": "work_profile" }), false), (json!({ "is_device_owner": true }), true), (json!({ "is_work_profile": true }), false), (json!({ "is_work_profile": false }), true), (json!({ "has_nfc": true }), true), (json!({ "has_nfc": false }), false), (json!({ "has_play_services": false }), true), (json!({ "capabilities": ["nfc", "play_services"] }), false), (json!({ "requires_capabilities": "nfc" }), true), ] { let active = conditions(value.clone()).evaluate(&device) == ActivationResult::Active; assert_eq!(active, expected, "{value}"); } let unknown_mode = DeviceFacts { management_mode: None, ..device }; assert_eq!(conditions(json!({ "is_device_owner": true })).evaluate(&unknown_mode), ActivationResult::Inactive);
    }
    #[rustfmt::skip]
    #[test]
    fn adjacent_version_ranges_are_disjoint() {
        assert!(disjoint(json!({ "os_version": "< 14" }), json!({ "os_version": ">= 14" }))); assert!(disjoint(json!({ "os_version": "<= 13" }), json!({ "os_version": "> 13" }))); assert!(disjoint(json!({ "os_version": "= 14" }), json!({ "os_version": "!= 14.0" }))); assert!(!disjoint(json!({ "os_version": "<= 14" }), json!({ "os_version": ">= 14" }))); assert!(!disjoint(json!({ "os_version": "<= 13" }), json!({ "os_version": "> 12.9" })));
    }
    #[rustfmt::skip]
    #[test]
    fn different_facts_are_never_provably_disjoint() {
        assert!(!disjoint(json!({ "os_version": "< 14" }), json!({ "sdk_int": ">= 34" }))); assert!(!disjoint(json!({ "has_nfc": true }), json!({ "has_gps": false })));
    }
    #[rustfmt::skip]
    #[test]
    fn opposite_modes_and_capabilities_are_disjoint() {
        assert!(disjoint(json!({ "is_work_profile": true }), json!({ "management_mode": "device_owner" }))); assert!(disjoint(json!({ "has_nfc": true }), json!({ "has_nfc": false }))); assert!(!disjoint(json!({ "management_mode": ["device_owner", "work_profile"] }), json!({ "management_mode": "work_profile" })));
    }
}
