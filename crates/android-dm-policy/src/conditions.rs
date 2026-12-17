//! Conditions and activation predicates.
//!
//! Conditions are data: a conjunction of typed constraints over facts the
//! device reports. There is no scripting. Unknown facts or operators make a
//! predicate evaluate to `Unsupported` instead of quietly returning false.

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionConstraint {
    /// Inclusive lower bound.
    pub min: Option<Version>,
    /// Exclusive upper bound.
    pub max: Option<Version>,
    /// Exact inequality restrictions are represented as min/max; `ne` keeps
    /// an explicit exclusion.
    pub excluded: Vec<Version>,
    /// Whether the upper bound is exclusive.
    pub exclusive_max: bool,
}

/// A numeric dotted version, compared component-wise and never lexically.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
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

impl VersionConstraint {
    /// Parse operators such as `> 10`, `>= 11`, `< 14`, `<= 13`, `= 12`,
    /// `11-13`, `11..13`, or comma-separated conjunctions.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut constraint = Self {
            min: None,
            max: None,
            excluded: Vec::new(),
            exclusive_max: false,
        };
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
                constraint.apply_min(start.clone());
                constraint.apply_max(end, true);
                continue;
            }
            let ops = [">=", "<=", "==", "!=", ">", "<", "="];
            let mut matched = false;
            for op in ops {
                if let Some(rest) = clause.strip_prefix(op) {
                    let version = Version::parse(rest)
                        .ok_or_else(|| format!("invalid version '{}'", rest.trim()))?;
                    match op {
                        ">=" => constraint.apply_min(version),
                        ">" => constraint.apply_min(Version(version_major_plus_one(version.0))),
                        "<=" => constraint.apply_max(version, true),
                        "<" => constraint.apply_max(version, false),
                        "=" | "==" => {
                            constraint.apply_min(version.clone());
                            constraint.apply_max(version, true);
                        }
                        "!=" => constraint.excluded.push(version),
                        _ => {}
                    }
                    matched = true;
                    break;
                }
            }
            if matched {
                continue;
            }
            let version = Version::parse(clause)
                .ok_or_else(|| format!("invalid version constraint '{clause}'"))?;
            constraint.apply_min(version.clone());
            constraint.apply_max(version, true);
        }
        if let (Some(min), Some(max)) = (&constraint.min, &constraint.max) {
            if min > max || (constraint.exclusive_max && min == max) {
                return Err("version range is empty".to_owned());
            }
        }
        Ok(constraint)
    }

    fn apply_min(&mut self, min: Version) {
        if self.min.as_ref().is_none_or(|existing| min > *existing) {
            self.min = Some(min);
        }
    }

    fn apply_max(&mut self, max: Version, inclusive: bool) {
        if !inclusive {
            // Represent an exclusive upper bound by the next major version only
            // when the bound has a single component; otherwise keep the bound and
            // mark exclusivity.
            self.exclusive_max = true;
        }
        if self.max.as_ref().is_none_or(|existing| max < *existing) {
            self.max = Some(max);
        }
    }

    pub fn matches(&self, version: &Version) -> bool {
        if let Some(min) = &self.min {
            if version < min {
                return false;
            }
        }
        if let Some(max) = &self.max {
            if version > max {
                return false;
            }
            if self.exclusive_max && version == max {
                return false;
            }
        }
        if self.excluded.iter().any(|excluded| excluded == version) {
            return false;
        }
        true
    }

    /// Whether no version can satisfy both constraints.
    pub fn is_disjoint(&self, other: &Self) -> bool {
        let min = match (&self.min, &other.min) {
            (Some(a), Some(b)) => Some(if a >= b { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        if let Some(min) = min {
            for (upper, exclusive) in [
                (&self.max, self.exclusive_max),
                (&other.max, other.exclusive_max),
            ] {
                if let Some(upper) = upper
                    && (min > upper || (min == upper && exclusive))
                {
                    return true;
                }
            }
        }
        // A single-point constraint can be tested directly against the other
        // constraint and its exclusions.
        for (point, other_constraint) in [(self, other), (other, self)] {
            if let (Some(a), Some(b)) = (&point.min, &point.max)
                && a == b
                && !point.exclusive_max
                && !point.excluded.contains(a)
                && !other_constraint.matches(a)
            {
                return true;
            }
        }
        false
    }
}

fn version_major_plus_one(parts: Vec<u64>) -> Vec<u64> {
    let mut parts = parts;
    if let Some(first) = parts.first_mut() {
        *first += 1;
        parts.truncate(1);
        parts
    } else {
        vec![0]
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

    pub fn version(&self) -> Option<Version> {
        if let Some(os) = &self.os_version {
            if let Some(version) = Version::parse(os) {
                return Some(version);
            }
        }
        self.sdk_int.map(Version::from_u32)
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
            match fact.as_str() {
                "os_version" | "android_version" | "sdk_int" => {
                    let text = value_to_text(value);
                    match text.and_then(|text| VersionConstraint::parse(&text).ok()) {
                        Some(constraint) => constraints.push(FactConstraint::Version {
                            fact: fact.clone(),
                            constraint,
                        }),
                        None => constraints.push(FactConstraint::Unsupported {
                            fact: fact.clone(),
                            reason: format!("invalid version constraint for '{fact}'"),
                        }),
                    }
                }
                "management_mode" => match parse_modes(value) {
                    Some(allowed) if !allowed.is_empty() => {
                        constraints.push(FactConstraint::ManagementMode { allowed })
                    }
                    _ => constraints.push(FactConstraint::Unsupported {
                        fact: fact.clone(),
                        reason:
                            "management_mode must be work_profile, device_owner or a list of them"
                                .to_owned(),
                    }),
                },
                "capabilities" | "requires_capabilities" => match parse_capabilities(value) {
                    Some(names) => {
                        for name in names {
                            constraints.push(FactConstraint::Capability {
                                name,
                                expected: true,
                            });
                        }
                    }
                    None => constraints.push(FactConstraint::Unsupported {
                        fact: fact.clone(),
                        reason: "capabilities must be a capability name or list of names"
                            .to_owned(),
                    }),
                },
                other if other.starts_with("has_") || other.starts_with("is_") => {
                    let expected = match value {
                        Value::Bool(value) => *value,
                        _ => {
                            constraints.push(FactConstraint::Unsupported {
                                fact: other.to_owned(),
                                reason: format!("capability fact '{other}' must be a boolean"),
                            });
                            continue;
                        }
                    };
                    if let Some(name) = other.strip_prefix("has_") {
                        constraints.push(FactConstraint::Capability {
                            name: name.to_owned(),
                            expected,
                        });
                    } else if other == "is_work_profile" {
                        constraints.push(FactConstraint::ManagementMode {
                            allowed: if expected {
                                vec![ManagementMode::WorkProfile]
                            } else {
                                vec![ManagementMode::DeviceOwner]
                            },
                        });
                    } else if other == "is_device_owner" {
                        constraints.push(FactConstraint::ManagementMode {
                            allowed: if expected {
                                vec![ManagementMode::DeviceOwner]
                            } else {
                                vec![ManagementMode::WorkProfile]
                            },
                        });
                    } else {
                        constraints.push(FactConstraint::Unsupported {
                            fact: other.to_owned(),
                            reason: format!("unknown fact '{other}'"),
                        });
                    }
                }
                other => constraints.push(FactConstraint::Unsupported {
                    fact: other.to_owned(),
                    reason: format!("unknown fact '{other}'"),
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

impl Predicate {
    /// Evaluate the conjunction. Unsupported short-circuits as `Unsupported`.
    pub fn evaluate(&self, facts: &DeviceFacts) -> ActivationResult {
        for constraint in &self.constraints {
            match constraint {
                FactConstraint::Unsupported { reason, .. } => {
                    return ActivationResult::Unsupported(reason.clone());
                }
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
    for left in &a.constraints {
        for right in &b.constraints {
            match (left, right) {
                (
                    FactConstraint::Version {
                        fact: fa,
                        constraint: ca,
                    },
                    FactConstraint::Version {
                        fact: fb,
                        constraint: cb,
                    },
                ) if fa == fb => {
                    if ca.is_disjoint(cb) {
                        return true;
                    }
                }
                (
                    FactConstraint::ManagementMode { allowed: a },
                    FactConstraint::ManagementMode { allowed: b },
                ) => {
                    if !a.iter().any(|mode| b.contains(mode)) {
                        return true;
                    }
                }
                (
                    FactConstraint::Capability {
                        name: an,
                        expected: ae,
                    },
                    FactConstraint::Capability {
                        name: bn,
                        expected: be,
                    },
                ) if an == bn && ae != be => return true,
                _ => {}
            }
        }
    }
    false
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
