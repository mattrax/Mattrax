//! Renders the grants a deployment declares into its generated configuration: the Apple enrollment, the CI token providers and their access entries.

use serde_json::{Value, json};

use crate::access::{
    AWS_ACCOUNT, AWS_NAMESPACE, CI_GROUP, CUSTOM_AUDIENCE, CiAudience, CiGrant, CiIssuer,
    REPOSITORY_ID,
};

/// Adds this module's part of a generated configuration.
pub(crate) fn extend_apple(enabled: bool, config: &mut Value) {
    if enabled {
        config["tenant"]["apple"] = json!({ "enrollment": {} });
    }
}

/// Adds this module's part of a generated configuration: one token provider
/// per issuer and audience, the custom roles the entries use, and the entries.
pub(crate) fn extend_ci(grants: &[CiGrant], config: &mut Value) {
    if grants.is_empty() {
        return;
    }
    let tenant = &mut config["tenant"];
    let mut providers = tenant
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut roles = tenant
        .get("roles")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut access = tenant
        .get("access")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for grant in grants {
        let id = provider_id(grant);
        if !providers
            .iter()
            .any(|provider| provider.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            let mut oidc = json!({ "issuer": grant.issuer.url() });
            if grant.audience == CiAudience::Custom {
                oidc["audience"] = json!(CUSTOM_AUDIENCE);
            }
            providers.push(json!({ "id": id, "oidc": oidc }));
        }
        if let Some(permissions) = grant.role.custom() {
            roles.insert(grant.role.name().to_owned(), json!(permissions));
        }
        let mut entry = json!({
            "provider": id,
            "subject": grant.subject.value(),
            "role": grant.role.name(),
        });
        if grant.claim
            && let Some(claims) = entry_claims(grant.issuer)
        {
            entry["claims"] = claims;
        }
        access.push(entry);
    }
    tenant["providers"] = Value::Array(providers);
    tenant["roles"] = Value::Object(roles);
    tenant["access"] = Value::Array(access);
}

/// The claim a narrowing entry on `issuer` requires, as configuration JSON.
pub(crate) fn entry_claims(issuer: CiIssuer) -> Option<Value> {
    match issuer {
        CiIssuer::Github => Some(json!({ "repository_id": REPOSITORY_ID })),
        CiIssuer::Aws => Some(json!({ AWS_NAMESPACE: { "aws_account": AWS_ACCOUNT } })),
        CiIssuer::Custom => Some(json!({ "groups": CI_GROUP })),
        CiIssuer::Unknown => None,
    }
}

/// The provider ID a CI grant's token provider is listed under.
fn provider_id(grant: &CiGrant) -> String {
    match grant.audience {
        CiAudience::Custom => format!("ci-{}-aud", grant.issuer.name()),
        _ => format!("ci-{}", grant.issuer.name()),
    }
}
