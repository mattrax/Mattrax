//! Schema and resolution for the Mattrax deployment config file.
//!
//! Both YAML and JSON configuration files are parsed into a span-carrying node
//! tree, merged through `extends`, with `!File`/`!Secret` (and their JSON
//! object equivalents) resolved, and finally validated against the shared
//! schema in `mttx-config-schema`.

mod files;
mod resolve;

pub use files::{CONFIG_NAMES, ConfigFiles, DiskFiles, discover};
pub use mttx_config_schema::{
    AccessEntry, AndroidConfig, AndroidEnrollment, AndroidEnrollmentMode, AndroidPolicy,
    AppleConfig, AppleEnrollment, ApplePolicy, ApplePolicyContent, Asset, AssetFile, ClaimValue,
    ConfigSecretRef, DefinitionSource, DefinitionSourceSpec, GithubSource, OidcConfig, PolicyEntry,
    PolicyPlatform, Provider, ResolvedConfig, SamlConfig, ServerContext, Support, TenantConfig,
    Text, WindowsPolicy, WindowsPolicyContent, parse_github,
};
pub use mttx_source::{Diagnostic, Diagnostics, Position, SecondarySpan, SourceFile, Span};
pub use resolve::{AssetPath, DefinitionSpecSite, Resolved, SecretRefSite, resolve};
