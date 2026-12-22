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
pub use files::{ConfigFiles, DiskFiles};
pub use mttx_config_schema::{
    AndroidConfig, AndroidEnrollment, AndroidEnrollmentMode, AndroidPolicy, AppleConfig,
    AppleEnrollment, ApplePolicy, ApplePolicyContent, Asset, AssetFile, Ci, ConfigAccount,
    ConfigSecretRef, GithubRule, OidcConfig, PolicyEntry, ResolvedConfig, SamlConfig, SsoConfig,
    SsoProtocol, SsoProvider, Support, TenantConfig, Text,
};
pub use resolve::{AssetPath, Resolved, SecretRefSite, resolve};
