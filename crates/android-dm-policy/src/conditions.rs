//! Conditions and activation predicates.
//!
//! Conditions are data: a conjunction of typed constraints over facts the
//! device reports. There is no scripting. Unknown facts or operators make a
//! predicate evaluate to `Unsupported` instead of quietly returning false.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::PolicyIssue;
use crate::registry::ManagementMode;

/// The `conditions:` block of a policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct Conditions {
    pub constraints: BTreeMap<String, Value>,
}

/// A parsed version constraint over OS version or API level.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct VersionConstraint {
    /// The tightest lower bound.
    pub min: Option<VersionBound>,
    /// The tightest upper bound.
    pub max: Option<VersionBound>,
    /// Versions excluded with `!=`.
    pub excluded: Vec<Version>,
}

/// One end of a version range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionBound {
    pub version: Version,
    pub inclusive: bool,
}

/// A numeric dotted version, compared component-wise and never lexically.
/// Missing components count as zero, so `14`, `14.0` and `14.0.0` are equal.
#[derive(Clone, Debug)]
pub struct Version(pub Vec<u64>);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        for part in text.split('.') {
            if part.is_empty() {
                return None;
            }
            parts.push(part.parse::<u64>().ok()?);
        }
        Some(Self(parts))
    }

    pub fn from_u32(value: u32) -> Self {
        Self(vec![u64::from(value)])
    }

    pub fn as_major(&self) -> u64 {
        self.0.first().copied().unwrap_or(0)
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
        let len = self.0.len().max(other.0.len());
        for index in 0..len {
            let left = self.0.get(index).copied().unwrap_or(0);
            let right = other.0.get(index).copied().unwrap_or(0);
            match left.cmp(&right) {
                Ordering::Equal => {}
                ordering => return ordering,
            }
        }
        Ordering::Equal
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, part) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(".")?;
            }
            write!(f, "{part}")?;
        }
        Ok(())
    }
}

impl VersionBound {
    fn inclusive(version: Version) -> Self {
        Self {
            version,
            inclusive: true,
        }
    }

    fn exclusive(version: Version) -> Self {
        Self {
            version,
            inclusive: false,
        }
    }

    /// Whether `version` is on the allowed side of this bound, used as a
    /// lower bound when `lower` is true and as an upper bound otherwise.
    fn admits(&self, version: &Version, lower: bool) -> bool {
        match version.cmp(&self.version) {
            Ordering::Equal => self.inclusive,
            Ordering::Greater => lower,
            Ordering::Less => !lower,
        }
    }
}

impl VersionConstraint {
    /// Parse operators such as `> 10`, `>= 11`, `< 14`, `<= 13`, `= 12`,
    /// `!= 12`, `11-13`, `11..13`, or comma-separated conjunctions.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut constraint = Self::default();
        for clause in text.split(',') {
            let clause = clause.trim();
            if clause.is_empty() {
                continue;
            }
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
                constraint.apply_min(VersionBound::inclusive(start));
                constraint.apply_max(VersionBound::inclusive(end));
                continue;
            }
            // Two-character operators come first so `>=` is not read as `>`.
            let operator = [">=", "<=", "==", "!=", ">", "<", "="]
                .into_iter()
                .find_map(|op| clause.strip_prefix(op).map(|rest| (op, rest)));
            let Some((op, rest)) = operator else {
                let version = Version::parse(clause)
                    .ok_or_else(|| format!("invalid version constraint '{clause}'"))?;
                constraint.apply_min(VersionBound::inclusive(version.clone()));
                constraint.apply_max(VersionBound::inclusive(version));
                continue;
            };
            let version =
                Version::parse(rest).ok_or_else(|| format!("invalid version '{}'", rest.trim()))?;
            match op {
                ">=" => constraint.apply_min(VersionBound::inclusive(version)),
                ">" => constraint.apply_min(VersionBound::exclusive(version)),
                "<=" => constraint.apply_max(VersionBound::inclusive(version)),
                "<" => constraint.apply_max(VersionBound::exclusive(version)),
                "!=" => constraint.excluded.push(version),
                // `=` and `==`.
                _ => {
                    constraint.apply_min(VersionBound::inclusive(version.clone()));
                    constraint.apply_max(VersionBound::inclusive(version));
                }
            }
        }
        if constraint.bounds_empty() {
            return Err("version range is empty".to_owned());
        }
        Ok(constraint)
    }

    /// Keep the tighter lower bound. At equal versions an exclusive bound is
    /// tighter than an inclusive one.
    fn apply_min(&mut self, bound: VersionBound) {
        let tighter = match &self.min {
            None => true,
            Some(existing) => {
                bound.version > existing.version
                    || (bound.version == existing.version && !bound.inclusive)
            }
        };
        if tighter {
            self.min = Some(bound);
        }
    }

    /// Keep the tighter upper bound. At equal versions an exclusive bound is
    /// tighter than an inclusive one.
    fn apply_max(&mut self, bound: VersionBound) {
        let tighter = match &self.max {
            None => true,
            Some(existing) => {
                bound.version < existing.version
                    || (bound.version == existing.version && !bound.inclusive)
            }
        };
        if tighter {
            self.max = Some(bound);
        }
    }

    fn bounds_empty(&self) -> bool {
        match (&self.min, &self.max) {
            (Some(min), Some(max)) => {
                min.version > max.version
                    || (min.version == max.version && !(min.inclusive && max.inclusive))
            }
            _ => false,
        }
    }

    pub fn matches(&self, version: &Version) -> bool {
        if let Some(min) = &self.min
            && !min.admits(version, true)
        {
            return false;
        }
        if let Some(max) = &self.max
            && !max.admits(version, false)
        {
            return false;
        }
        !self.excluded.iter().any(|excluded| excluded == version)
    }

    /// Whether no version can satisfy both constraints.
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
        // A single-point range is empty when either side excludes the point.
        if let (Some(min), Some(max)) = (&combined.min, &combined.max)
            && min.version == max.version
        {
            return self
                .excluded
                .iter()
                .chain(&other.excluded)
                .any(|excluded| *excluded == min.version);
        }
        false
    }
}

fn split_dash_range(clause: &str) -> Option<(&str, &str)> {
    let (start, end) = clause.split_once('-')?;
    let start = start.trim();
    let end = end.trim();
    if start.is_empty() || end.is_empty() {
        return None;
    }
    Some((start, end))
}

/// One parsed constraint in a predicate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FactConstraint {
    /// `os_version` / `android_version` / `sdk_int`.
    Version {
        fact: String,
        constraint: VersionConstraint,
    },
    /// `management_mode`.
    ManagementMode { allowed: Vec<ManagementMode> },
    /// `capabilities` or a boolean `has_*` fact.
    Capability { name: String, expected: bool },
    /// An unknown fact or operator. The declaration is reported unsupported
    /// rather than treated as false.
    Unsupported { fact: String, reason: String },
}

impl FactConstraint {
    /// Whether no device can satisfy both constraints.
    fn disjoint_from(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Version { fact, constraint },
                Self::Version {
                    fact: other_fact,
                    constraint: other_constraint,
                },
            ) => fact == other_fact && constraint.is_disjoint(other_constraint),
            (Self::ManagementMode { allowed }, Self::ManagementMode { allowed: other }) => {
                !allowed.iter().any(|mode| other.contains(mode))
            }
            (
                Self::Capability { name, expected },
                Self::Capability {
                    name: other_name,
                    expected: other_expected,
                },
            ) => name == other_name && expected != other_expected,
            _ => false,
        }
    }
}

/// A conjunction of constraints evaluated against device facts.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Predicate {
    pub constraints: Vec<FactConstraint>,
}

impl Predicate {
    pub fn is_empty(&self) -> bool {
        self.constraints.is_empty()
    }
}

/// The result of evaluating a predicate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivationResult {
    Active,
    Inactive,
    Unsupported(String),
}

/// Facts reported by a device. Facts are not trusted for authorisation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeviceFacts {
    /// Android release version, e.g. `14` or `14.0`.
    #[serde(default)]
    pub os_version: Option<String>,
    /// Android API level, e.g. `34`.
    #[serde(default)]
    pub sdk_int: Option<u32>,
    /// Current management mode.
    #[serde(default)]
    pub management_mode: Option<ManagementMode>,
    /// Capabilities the device and app can provide, e.g. `play_services`.
    #[serde(default)]
    pub capabilities: BTreeSet<String>,
}

impl DeviceFacts {
    pub fn capability(&self, name: &str) -> bool {
        self.capabilities.contains(name)
    }

    /// The Android release version. API levels are a different scale, so a
    /// missing or unparseable release version is not replaced by `sdk_int`.
    pub fn version(&self) -> Option<Version> {
        self.os_version.as_deref().and_then(Version::parse)
    }
}

/// The typed value of a fact in a condition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FactValue {
    String(String),
    Bool(bool),
    Number(u64),
    List(Vec<String>),
}

impl Conditions {
    /// Parse into a predicate. Structural and operator errors become
    /// `Unsupported` constraints so the engine reports the declaration as
    /// unsupported rather than evaluating it wrongly.
    pub fn compile_predicate(&self) -> Predicate {
        let mut constraints = Vec::new();
        for (fact, value) in &self.constraints {
            match compile_fact(fact, value) {
                Ok(compiled) => constraints.extend(compiled),
                Err(reason) => constraints.push(FactConstraint::Unsupported {
                    fact: fact.clone(),
                    reason,
                }),
            }
        }
        Predicate { constraints }
    }

    /// Validate conditions structurally. Unknown facts are not a validation
    /// error; they evaluate as unsupported on the device.
    pub fn validate(&self, pointer: &str) -> Vec<PolicyIssue> {
        let mut issues = Vec::new();
        for (fact, value) in &self.constraints {
            if value.is_null() {
                issues.push(PolicyIssue::new(
                    "invalid-condition",
                    format!("{pointer}/{fact}"),
                    format!("condition '{fact}' must have a value"),
                ));
            }
            if (fact == "os_version" || fact == "android_version" || fact == "sdk_int")
                && value_to_text(value).is_none()
            {
                issues.push(PolicyIssue::new(
                    "invalid-condition",
                    format!("{pointer}/{fact}"),
                    format!("condition '{fact}' must be a version string or number"),
                ));
            }
        }
        issues
    }

    pub fn canonicalize(&mut self) {
        // BTreeMap already provides deterministic key order.
    }

    /// Evaluate the predicate against facts.
    pub fn evaluate(&self, facts: &DeviceFacts) -> ActivationResult {
        self.compile_predicate().evaluate(facts)
    }
}

/// Compile one condition entry. An error is the reason the entry is
/// unsupported.
fn compile_fact(fact: &str, value: &Value) -> Result<Vec<FactConstraint>, String> {
    match fact {
        "os_version" | "android_version" | "sdk_int" => value_to_text(value)
            .and_then(|text| VersionConstraint::parse(&text).ok())
            .map(|constraint| {
                vec![FactConstraint::Version {
                    fact: fact.to_owned(),
                    constraint,
                }]
            })
            .ok_or_else(|| format!("invalid version constraint for '{fact}'")),
        "management_mode" => parse_modes(value)
            .filter(|allowed| !allowed.is_empty())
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
        _ if fact.starts_with("has_") || fact.starts_with("is_") => {
            let expected = value
                .as_bool()
                .ok_or_else(|| format!("capability fact '{fact}' must be a boolean"))?;
            let constraint = if let Some(name) = fact.strip_prefix("has_") {
                FactConstraint::Capability {
                    name: name.to_owned(),
                    expected,
                }
            } else if fact == "is_work_profile" {
                FactConstraint::ManagementMode {
                    allowed: if expected {
                        vec![ManagementMode::WorkProfile]
                    } else {
                        vec![ManagementMode::DeviceOwner]
                    },
                }
            } else if fact == "is_device_owner" {
                FactConstraint::ManagementMode {
                    allowed: if expected {
                        vec![ManagementMode::DeviceOwner]
                    } else {
                        vec![ManagementMode::WorkProfile]
                    },
                }
            } else {
                return Err(format!("unknown fact '{fact}'"));
            };
            Ok(vec![constraint])
        }
        _ => Err(format!("unknown fact '{fact}'")),
    }
}

impl Predicate {
    /// Evaluate the conjunction. Any unsupported constraint makes the result
    /// `Unsupported`, whatever the other constraints evaluate to.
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
        for constraint in &self.constraints {
            match constraint {
                FactConstraint::Unsupported { .. } => {}
                FactConstraint::Version { fact, constraint } => {
                    let version = if fact == "sdk_int" {
                        facts.sdk_int.map(Version::from_u32)
                    } else {
                        facts.version()
                    };
                    let Some(version) = version else {
                        return ActivationResult::Inactive;
                    };
                    if !constraint.matches(&version) {
                        return ActivationResult::Inactive;
                    }
                }
                FactConstraint::ManagementMode { allowed } => {
                    let Some(mode) = facts.management_mode else {
                        return ActivationResult::Inactive;
                    };
                    if !allowed.contains(&mode) {
                        return ActivationResult::Inactive;
                    }
                }
                FactConstraint::Capability { name, expected } => {
                    if facts.capability(name) != *expected {
                        return ActivationResult::Inactive;
                    }
                }
            }
        }
        ActivationResult::Active
    }
}

/// Whether two predicates provably cannot both be active.
pub fn predicates_disjoint(a: &Predicate, b: &Predicate) -> bool {
    a.constraints
        .iter()
        .any(|left| b.constraints.iter().any(|right| left.disjoint_from(right)))
}

fn value_to_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn parse_modes(value: &Value) -> Option<Vec<ManagementMode>> {
    match value {
        Value::String(text) => parse_mode(text).map(|mode| vec![mode]),
        Value::Array(items) => {
            let mut modes = Vec::new();
            for item in items {
                let text = item.as_str()?;
                modes.push(parse_mode(text)?);
            }
            Some(modes)
        }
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
        Value::String(text) => Some(vec![text.clone()]),
        Value::Array(items) => {
            let mut names = Vec::new();
            for item in items {
                names.push(item.as_str()?.to_owned());
            }
            Some(names)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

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

    #[test]
    fn trailing_zero_components_compare_equal() {
        assert!(matches("= 14", "14.0"));
        assert!(matches("<= 14", "14.0.0"));
        assert!(!matches("!= 14", "14.0"));
        assert!(!matches("< 14", "14.0"));
        assert!(matches("< 14.0.1", "14"));
    }

    #[test]
    fn components_compare_numerically_not_lexically() {
        assert!(matches(">= 9", "10"));
        assert!(matches("< 8.10", "8.9"));
        assert!(!matches("< 8.10", "8.10.0"));
    }

    #[test]
    fn greater_than_is_strict_at_every_component() {
        assert!(matches("> 13", "13.1"));
        assert!(!matches("> 13", "13"));
        assert!(!matches("> 13", "13.0"));
        assert!(matches("> 10.5", "10.6"));
        assert!(!matches("> 10.5", "10.5"));
    }

    #[test]
    fn exclusivity_belongs_to_the_bound_that_wins() {
        for text in ["< 16, <= 14", "<= 14, < 16"] {
            assert!(matches(text, "14"), "{text} should include 14");
            assert!(!matches(text, "15"), "{text} should exclude 15");
        }
        for text in ["> 12, >= 14", ">= 14, > 12"] {
            assert!(matches(text, "14"), "{text} should include 14");
        }
        assert!(!matches(">= 14, > 14", "14"));
        assert!(!matches("<= 14, < 14", "14"));
    }

    #[test]
    fn ranges_include_both_ends() {
        for text in ["11-13", "11..13", "11 - 13"] {
            assert!(!matches(text, "10"), "{text}");
            assert!(matches(text, "11"), "{text}");
            assert!(matches(text, "13"), "{text}");
            assert!(!matches(text, "14"), "{text}");
        }
    }

    #[test]
    fn empty_ranges_are_rejected() {
        for text in [
            "> 14, < 14",
            "> 14, <= 14",
            ">= 14, < 14",
            "14-12",
            "= 13, = 14",
        ] {
            assert!(VersionConstraint::parse(text).is_err(), "{text}");
        }
        assert!(VersionConstraint::parse(">= 14, <= 14").is_ok());
    }

    #[test]
    fn malformed_versions_are_rejected() {
        for text in [">= banana", ">= 14.", ">= .14", ">= 1..2.3", "~14", ">= -1"] {
            assert!(VersionConstraint::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn os_version_conditions_ignore_the_api_level() {
        let condition = conditions(json!({ "os_version": "< 15" }));
        // API level 34 is Android 14, but 34 is not a release version.
        assert_eq!(
            condition.evaluate(&facts(None, Some(34))),
            ActivationResult::Inactive
        );
        assert_eq!(
            condition.evaluate(&facts(Some("VanillaIceCream"), Some(35))),
            ActivationResult::Inactive
        );
        assert_eq!(
            condition.evaluate(&facts(Some("14"), Some(34))),
            ActivationResult::Active
        );
    }

    #[test]
    fn sdk_int_conditions_use_only_the_api_level() {
        let condition = conditions(json!({ "sdk_int": ">= 33" }));
        assert_eq!(
            condition.evaluate(&facts(Some("99"), Some(32))),
            ActivationResult::Inactive
        );
        assert_eq!(
            condition.evaluate(&facts(Some("13"), Some(33))),
            ActivationResult::Active
        );
        assert_eq!(
            condition.evaluate(&facts(Some("13"), None)),
            ActivationResult::Inactive
        );
    }

    #[test]
    fn numeric_condition_values_are_exact_versions() {
        let condition = conditions(json!({ "sdk_int": 34 }));
        assert_eq!(
            condition.evaluate(&facts(None, Some(34))),
            ActivationResult::Active
        );
        assert_eq!(
            condition.evaluate(&facts(None, Some(35))),
            ActivationResult::Inactive
        );
    }

    #[test]
    fn unsupported_constraints_win_over_inactive_ones() {
        // `management_mode` sorts before `zz_unknown` and is inactive for a
        // device owner, but the unknown fact must still be reported.
        for value in [
            json!({ "management_mode": "work_profile", "zz_unknown": true }),
            json!({ "aa_unknown": true, "management_mode": "work_profile" }),
            json!({ "has_nfc": "yes", "management_mode": "work_profile" }),
            json!({ "is_rooted": true }),
            json!({ "management_mode": "kiosk" }),
            json!({ "management_mode": [] }),
            json!({ "os_version": ">= soon" }),
            json!({ "capabilities": [1] }),
        ] {
            assert!(
                matches!(
                    conditions(value.clone()).evaluate(&facts(Some("14"), Some(34))),
                    ActivationResult::Unsupported(_)
                ),
                "{value}"
            );
        }
    }

    #[test]
    fn management_mode_and_capability_facts() {
        let device = DeviceFacts {
            capabilities: BTreeSet::from(["nfc".to_owned()]),
            ..facts(Some("14"), Some(34))
        };
        for (value, expected) in [
            (json!({ "management_mode": "device_owner" }), true),
            (json!({ "management_mode": ["work_profile", "DO"] }), true),
            (json!({ "management_mode": "work_profile" }), false),
            (json!({ "is_device_owner": true }), true),
            (json!({ "is_work_profile": true }), false),
            (json!({ "is_work_profile": false }), true),
            (json!({ "has_nfc": true }), true),
            (json!({ "has_nfc": false }), false),
            (json!({ "has_play_services": false }), true),
            (json!({ "capabilities": ["nfc", "play_services"] }), false),
            (json!({ "requires_capabilities": "nfc" }), true),
        ] {
            let active = conditions(value.clone()).evaluate(&device) == ActivationResult::Active;
            assert_eq!(active, expected, "{value}");
        }
        let unknown_mode = DeviceFacts {
            management_mode: None,
            ..device
        };
        assert_eq!(
            conditions(json!({ "is_device_owner": true })).evaluate(&unknown_mode),
            ActivationResult::Inactive
        );
    }

    #[test]
    fn adjacent_version_ranges_are_disjoint() {
        assert!(disjoint(
            json!({ "os_version": "< 14" }),
            json!({ "os_version": ">= 14" })
        ));
        assert!(disjoint(
            json!({ "os_version": "<= 13" }),
            json!({ "os_version": "> 13" })
        ));
        assert!(disjoint(
            json!({ "os_version": "= 14" }),
            json!({ "os_version": "!= 14.0" })
        ));
        assert!(!disjoint(
            json!({ "os_version": "<= 14" }),
            json!({ "os_version": ">= 14" })
        ));
        assert!(!disjoint(
            json!({ "os_version": "<= 13" }),
            json!({ "os_version": "> 12.9" })
        ));
    }

    #[test]
    fn different_facts_are_never_provably_disjoint() {
        assert!(!disjoint(
            json!({ "os_version": "< 14" }),
            json!({ "sdk_int": ">= 34" })
        ));
        assert!(!disjoint(
            json!({ "has_nfc": true }),
            json!({ "has_gps": false })
        ));
    }

    #[test]
    fn opposite_modes_and_capabilities_are_disjoint() {
        assert!(disjoint(
            json!({ "is_work_profile": true }),
            json!({ "management_mode": "device_owner" })
        ));
        assert!(disjoint(
            json!({ "has_nfc": true }),
            json!({ "has_nfc": false })
        ));
        assert!(!disjoint(
            json!({ "management_mode": ["device_owner", "work_profile"] }),
            json!({ "management_mode": "work_profile" })
        ));
    }
}
