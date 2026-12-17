//! Schema and resolution for the Mattrax deployment config file.
//!
//! Both YAML and JSON configuration files are parsed into a span-carrying node
//! tree, merged through `extends`, with `!File`/`!Secret` (and their JSON
//! object equivalents) resolved, and finally validated against the shared
//! schema in this crate.

mod diagnostic;
mod node;
mod resolve;
mod schema;

pub use diagnostic::{Diagnostic, Diagnostics, Position, SecondarySpan, SourceFile, Span};
pub use resolve::{AssetPath, Resolved, SecretRefSite, resolve};
pub use schema::{
    AndroidPolicy, Asset, AssetFile, Ci, ConfigAccount, GithubRule, OidcConfig, ResolvedConfig,
    SamlConfig, SsoConfig, SsoProtocol, SsoProvider, Support, TenantConfig, Text,
};
