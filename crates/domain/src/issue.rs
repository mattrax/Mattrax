//! The problems and warnings reported to people: API responses, configuration
//! checks and deployment checks.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use specta::Type;

/// Every issue code the server and tools emit. Codes are part of the API: clients
/// match on them, so a code is only ever renamed by a breaking change. Emitting a
/// code missing from this list panics in debug builds.
pub const CODES: &[&str] = &[
    "access-no-role",
    "access-not-narrowed",
    "access-unknown-provider",
    "apns-certificate-expired",
    "apns-certificate-expiring",
    "asset-not-image",
    "audit-invalid-retention",
    "declaration-failed",
    "declaration-unsupported",
    "definition-availability-platform",
    "definition-bundle-invalid",
    "definition-constraint-type",
    "definition-duplicate-id",
    "definition-duplicate-key",
    "definition-duplicate-manifest",
    "definition-duplicate-value",
    "definition-empty-field",
    "definition-invalid-default",
    "definition-invalid-id",
    "definition-invalid-pattern",
    "definition-invalid-range",
    "definition-invalid-value",
    "definition-invalid-version",
    "definition-missing-items",
    "definition-missing-key",
    "definition-missing-manifest",
    "definition-missing-windows",
    "definition-unexpected-key",
    "definition-unexpected-windows",
    "definition-unsupported-format",
    "definition-unsupported-with-details",
    "definition-version-order",
    "definition-windows-format",
    "duplicate-policy-source",
    "extends-conflict",
    "extends-cycle",
    "genesis-file",
    "genesis-secret",
    "internal-error",
    "invalid-domain",
    "invalid-name",
    "invalid-secret",
    "invalid-tag",
    "io",
    "lint-android-api",
    "lint-android-mode",
    "lint-deprecated",
    "lint-edition",
    "lint-enrollment",
    "lint-length",
    "lint-os-version",
    "lint-pattern",
    "lint-platform",
    "lint-range",
    "lint-removed",
    "lint-required",
    "lint-scope",
    "lint-signature",
    "lint-supervised",
    "lint-type",
    "lint-unknown-definition",
    "lint-unknown-key",
    "lint-value",
    "management-host-changed",
    "management-host-invalid",
    "management-host-needs-domain",
    "management-host-outside-domain",
    "manifest-missing",
    "manifest-outdated",
    "mattrax-unavailable",
    "missing-apns",
    "missing-file",
    "missing-name",
    "missing-secret",
    "non-utf8",
    "not-a-file",
    "parse",
    "policy-conflict",
    "policy-conflicting-setting",
    "policy-invalid-certificate",
    "policy-invalid-condition",
    "policy-invalid-declaration",
    "policy-invalid-id",
    "policy-invalid-kind",
    "policy-invalid-setting",
    "policy-invalid-source",
    "policy-missing-setting",
    "policy-parse",
    "policy-schema",
    "policy-unclassified",
    "policy-unknown-setting",
    "policy-unsupported-platform",
    "profile-invalid",
    "profile-mdm-payload",
    "profile-too-large",
    "provider-duplicate-id",
    "provider-duplicate-identity",
    "provider-invalid-id",
    "provider-invalid-max-session-age",
    "provider-is-mattrax",
    "provider-missing-settings",
    "reserved-key",
    "role-shadows-built-in",
    "schema",
    "secret-version-required",
    "sign-in-admin-required",
    "stale-base",
    "stale-secret",
    "support-invalid-email",
    "support-invalid-name",
    "tenant-mismatch",
    "token-provider-needs-subject",
    "token-provider-overlaps-sign-in",
    "unknown-permission",
    "unknown-role",
    "unknown-tag",
    "unused-role",
    "unverified-profile",
];

/// Whether an [`Issue`] blocks the request or deployment, or is advisory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Blocks the request or deployment.
    Error,
    /// Risky, but doesn't block. Approving a deployment with warnings needs `force`.
    Warning,
}

/// One problem or warning about a request, configuration or deployment.
///
/// Clients decode codes they don't know, so `code` is not restricted to [`CODES`]
/// when read back from the API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Issue {
    /// Stable machine-readable code, such as `missing-secret`. One of [`CODES`].
    pub code: Cow<'static, str>,
    /// JSON pointer to the offending value in the request body, resolved configuration or deployment.
    /// Empty when the issue is about the whole document.
    pub pointer: String,
    /// Human-readable explanation of the problem or warning.
    pub message: String,
    pub severity: Severity,
}

impl Issue {
    /// An issue that blocks the request or deployment.
    pub fn error(
        code: &'static str,
        pointer: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::new(code, pointer, message, Severity::Error)
    }

    /// An issue that is advisory and doesn't block.
    pub fn warning(
        code: &'static str,
        pointer: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::new(code, pointer, message, Severity::Warning)
    }

    fn new(
        code: &'static str,
        pointer: impl Into<String>,
        message: impl Into<String>,
        severity: Severity,
    ) -> Self {
        debug_assert!(CODES.contains(&code), "issue code `{code}` is not in CODES");
        Self {
            code: Cow::Borrowed(code),
            pointer: pointer.into(),
            message: message.into(),
            severity,
        }
    }

    /// Whether the issue blocks the request or deployment.
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::CODES;

    #[test]
    fn codes_are_unique() {
        let unique: BTreeSet<_> = CODES.iter().collect();
        assert_eq!(unique.len(), CODES.len());
    }
}
