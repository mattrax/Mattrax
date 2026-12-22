//! Schema and resolution for the Mattrax deployment config file.
//!
//! Both YAML and JSON configuration files are parsed into a span-carrying node
//! tree, merged through `extends`, with `!File`/`!Secret` (and their JSON
//! object equivalents) resolved, and finally validated against the shared
//! schema in `mttx-config-schema`.

mod diagnostic;
mod files;
mod node;
mod resolve;

pub use diagnostic::{
    Diagnostic, Diagnostics, Position, SecondarySpan, Severity, SourceFile, Span,
};
pub use files::{CONFIG_NAMES, ConfigFiles, DiskFiles, discover};
pub use mttx_config_schema::{
    AccessEntry, AndroidConfig, AndroidEnrollment, AndroidEnrollmentMode, AndroidPolicy,
    AppleConfig, AppleEnrollment, ApplePolicy, ApplePolicyContent, Asset, AssetFile, ClaimValue,
    ConfigSecretRef, OidcConfig, PolicyEntry, Provider, ResolvedConfig, SamlConfig, ServerProvider,
    ServerProviderKind, Support, TenantConfig, Text,
};
pub use resolve::{AssetPath, Resolved, SecretRefSite, resolve};
