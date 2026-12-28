//! Compiling YAML policies into what devices receive.

use std::fmt::Write as _;

use mttx_definitions::{Scope, WindowsFormat};
use mttx_source::{MapEntry, Node, NodeKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::catalog::Catalog;

mod apple;
mod windows;

/// Why a policy can't be compiled. These are validity errors, not lints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid {
    /// JSON pointer into the policy document.
    pub pointer: String,
    pub message: String,
}

/// Compiles an Apple YAML profile into an XML configuration profile.
/// `identifier` is the profile's stable `PayloadIdentifier`; payload
/// identifiers and UUIDs derive from it deterministically.
pub fn compile_apple_yaml(
    document: &Node,
    catalog: &Catalog,
    identifier: &str,
) -> Result<Vec<u8>, Vec<Invalid>> {
    apple::compile(document, catalog, identifier)
}

/// A compiled Windows policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsPolicy {
    pub scope: Scope,
    /// SyncML `Replace` commands, in document order. Empty when the policy is
    /// delivered as a declared configuration document.
    pub commands: Vec<WindowsCommand>,
    /// The Windows declared configuration document, when `declared: true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<String>,
}

/// One node to set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsCommand {
    /// Full URI, such as `./Device/Vendor/MSFT/Policy/Config/DeviceLock/MinDevicePasswordLength`.
    pub uri: String,
    pub format: WindowsFormat,
    /// The value as SyncML carries it.
    pub value: String,
}

/// Compiles a Windows YAML policy. `id` identifies the policy (its source key)
/// in a declared configuration document.
pub fn compile_windows(
    document: &Node,
    catalog: &Catalog,
    id: &str,
) -> Result<WindowsPolicy, Vec<Invalid>> {
    windows::compile(document, catalog, id)
}

fn invalid(pointer: &str, message: impl Into<String>) -> Invalid {
    Invalid {
        pointer: pointer.to_owned(),
        message: message.into(),
    }
}

fn child(pointer: &str, key: &str) -> String {
    format!("{pointer}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn index(pointer: &str, position: usize) -> String {
    format!("{pointer}/{position}")
}

fn map_entries<'a>(
    node: &'a Node,
    pointer: &str,
    errors: &mut Vec<Invalid>,
) -> Option<&'a [MapEntry]> {
    match &node.kind {
        NodeKind::Map(entries) => Some(entries.as_slice()),
        _ => {
            errors.push(invalid(pointer, "must be a map"));
            None
        }
    }
}

fn text<'a>(node: &'a Node, pointer: &str, errors: &mut Vec<Invalid>) -> Option<&'a str> {
    match &node.kind {
        NodeKind::String(value) => Some(value),
        _ => {
            errors.push(invalid(pointer, "must be a string"));
            None
        }
    }
}

fn field<'a>(entries: &'a [MapEntry], key: &str) -> Option<&'a MapEntry> {
    entries.iter().find(|entry| entry.key == key)
}

fn unknown_keys(entries: &[MapEntry], pointer: &str, allowed: &[&str], errors: &mut Vec<Invalid>) {
    for entry in entries {
        if !allowed.contains(&entry.key.as_str()) {
            errors.push(invalid(
                &child(pointer, &entry.key),
                format!("unknown key `{}`", entry.key),
            ));
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut digits = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(digits, "{byte:02X}");
    }
    digits
}

/// A deterministic RFC 4122 version 5 style UUID derived from `name`.
fn uuid(name: &str) -> String {
    let digest = Sha256::digest(name.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let digits = hex(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &digits[..8],
        &digits[8..12],
        &digits[12..16],
        &digits[16..20],
        &digits[20..]
    )
}
