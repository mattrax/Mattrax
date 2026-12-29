//! Deployment validation and lint: turning a configuration's diagnostics into the
//! issues a deployment reports, and rendering a configuration as YAML.

use mttx_api::Issue;
use mttx_config_schema::ResolvedConfig;
use mttx_policy::{Invalid, Lint};
use mttx_source::Diagnostic;
use serde_json::Value;

/// The validity errors a policy's parse diagnostics become, at `pointer`.
pub(crate) fn parse_issues(
    pointer: &str,
    source: &str,
    diagnostics: Vec<Diagnostic>,
) -> Vec<Issue> {
    diagnostics
        .into_iter()
        .map(|diagnostic| {
            Issue::error(
                "policy-parse",
                pointer,
                format!("{source}: {}", diagnostic.issue.message),
            )
        })
        .collect()
}

/// The validity errors a policy that doesn't compile becomes, at `pointer`.
pub(crate) fn invalid_issues(pointer: &str, source: &str, invalids: Vec<Invalid>) -> Vec<Issue> {
    invalids
        .into_iter()
        .map(|invalid| {
            Issue::error(
                "policy-schema",
                format!("{pointer}{}", invalid.pointer),
                format!("{source}: {}", invalid.message),
            )
        })
        .collect()
}

/// The warnings a policy's lints become, for the policy at `index`.
pub(crate) fn lint_issues(index: usize, source: &str, lints: Vec<Lint>) -> Vec<Issue> {
    lints
        .into_iter()
        .map(|lint| {
            let detail = if lint.pointer.is_empty() {
                lint.message
            } else {
                format!("{}: {}", lint.pointer, lint.message)
            };
            Issue::warning(
                lint.code,
                format!("/policies/{index}"),
                format!("{source}: {detail}"),
            )
        })
        .collect()
}

/// Splits the configuration's validation results into errors, which refuse
/// the deployment, and warnings, which the deployment records for approval.
pub(crate) fn split_validation(
    config: &ResolvedConfig,
    server: &mttx_config_schema::ServerContext,
) -> (Vec<Issue>, Vec<Issue>) {
    config
        .validate(server)
        .map_or_else(
            |issues| issues,
            mttx_config_schema::Validated::into_warnings,
        )
        .into_iter()
        .partition(Issue::is_error)
}

/// The configuration's plain `tenant.management_host`, normalised.
pub(crate) fn management_host_of(config: &ResolvedConfig) -> Option<String> {
    config
        .tenant
        .management_host
        .as_ref()
        .and_then(|text| text.as_plain())
        .and_then(mttx_config_schema::normalise_hostname)
}

/// The deployment's configuration as the YAML a tenant repository holds: `tenant.id` and
/// `tenant.server` are removed, since the client writes those, and definition sources are written
/// as their specs, without their bundles. Optional and empty values are left out by the
/// serialisation itself.
pub fn render_yaml(config: &ResolvedConfig) -> Result<Value, String> {
    let mut value = config
        .to_source_value()
        .map_err(|error| error.to_string())?;
    if let Some(tenant) = value.get_mut("tenant").and_then(Value::as_object_mut) {
        tenant.remove("id");
        tenant.remove("server");
    }
    Ok(value)
}
