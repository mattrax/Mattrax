//! The genesis configuration `mttx init` creates a tenant with, and the
//! configuration it writes from the server's export.

use mttx_config::ResolvedConfig;
use mttx_domain::{Email, TenantId};
use serde_json::json;

use crate::error::Error;
use mttx_config_schema::MATTRAX_PROVIDER;

/// What a setup secret's genesis configuration grants: the first administrator,
/// by email or subject, through one sign-in provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Genesis {
    pub provider: GenesisProvider,
    pub administrator: GenesisAdministrator,
}

/// How the genesis `administrator` entry narrows to the first administrator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GenesisAdministrator {
    /// A verified email address. An OpenID Connect provider must send
    /// `email_verified: true` for it to match.
    Email { email: Email },
    /// The provider's subject (`sub`).
    Subject { subject: String },
}

/// Which the person chose to narrow the first administrator by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdministratorBy {
    Email,
    Subject,
}

/// The sign-in provider of a genesis configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GenesisProvider {
    /// Mattrax SSO, when Cloud Services is on.
    Mattrax,
    /// An OpenID Connect provider.
    Oidc { issuer: String, client_id: String },
}

/// The definition sources a new configuration lists.
pub const DEFAULT_DEFINITIONS: &str =
    "definitions:\n  - github: mattrax/configurations@1.0.0-beta.1\n";

/// The ID the genesis configuration gives an OpenID Connect provider.
pub const GENESIS_OIDC_PROVIDER: &str = "sso";

/// The genesis configuration for a setup secret: the provider, and an
/// `administrator` access entry through it narrowed to the administrator's
/// email or subject.
pub fn genesis_config(
    tenant: &TenantId,
    name: &str,
    genesis: &Genesis,
) -> Result<ResolvedConfig, Error> {
    let (providers, provider) = match &genesis.provider {
        GenesisProvider::Mattrax => (json!([]), MATTRAX_PROVIDER),
        GenesisProvider::Oidc { issuer, client_id } => (
            json!([{
                "id": GENESIS_OIDC_PROVIDER,
                "oidc": { "issuer": issuer, "client_id": client_id },
            }]),
            GENESIS_OIDC_PROVIDER,
        ),
    };
    let (field, value) = match &genesis.administrator {
        GenesisAdministrator::Email { email } => ("email", email.as_str()),
        GenesisAdministrator::Subject { subject } => ("subject", subject.as_str()),
    };
    let mut entry = json!({ "role": "administrator", "provider": provider });
    entry[field] = json!(value);
    Ok(serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": name,
            "providers": providers,
            "access": [entry],
        },
    }))?)
}

/// Adds the client-side `tenant.id` and `tenant.server` to a configuration the
/// server exported. The export's `tenant:` block comes first, so they go
/// straight after it. `server` is omitted for Mattrax Cloud.
pub fn render_config(
    exported: &str,
    tenant_id: &TenantId,
    server: Option<&str>,
) -> Result<String, Error> {
    let mut lines = exported.lines();
    let mut out = String::with_capacity(exported.len() + 256);
    out.push_str("# yaml-language-server: $schema=");
    out.push_str(mttx_config_schema::MATTRAX_CONFIG_SCHEMA_URL);
    out.push('\n');
    let mut found = false;
    for line in lines.by_ref() {
        out.push_str(line);
        out.push('\n');
        if line == "tenant:" {
            found = true;
            break;
        }
    }
    if !found {
        return Err(Error::Other(
            "the server's configuration has no tenant block".to_owned(),
        ));
    }
    let rest: Vec<&str> = lines.collect();
    if rest
        .iter()
        .any(|line| line.starts_with("  id:") || line.starts_with("  server:"))
    {
        return Err(Error::Other(
            "the server's configuration already sets tenant.id or tenant.server".to_owned(),
        ));
    }
    out.push_str(&format!("  id: {tenant_id}\n"));
    if let Some(server) = server {
        out.push_str(&format!("  server: {}\n", serde_json::to_string(server)?));
    }
    let has_definitions = rest.contains(&"definitions:");
    for line in rest {
        out.push_str(line);
        out.push('\n');
    }
    if !has_definitions {
        out.push_str(DEFAULT_DEFINITIONS);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use mttx_config::ServerContext;

    use super::*;

    const TENANT: &str = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";

    #[tear_pbt::test]
    fn a_genesis_configuration_validates_and_grants_its_administrator(
        local: String,
        oidc: bool,
        client: String,
        subject: Option<String>,
    ) {
        let local: String = local
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(20)
            .collect();
        let local = if local.is_empty() {
            "admin".to_owned()
        } else {
            local
        };
        let administrator = Email::parse(format!("{local}@example.com"))
            .unwrap_or_else(|_| unreachable!("the address is well formed"));
        let client_id: String = client.chars().filter(char::is_ascii_alphanumeric).collect();
        let client_id = if client_id.is_empty() {
            "mdm".to_owned()
        } else {
            client_id
        };
        let provider = if oidc {
            GenesisProvider::Oidc {
                issuer: "https://idp.example.com".to_owned(),
                client_id,
            }
        } else {
            GenesisProvider::Mattrax
        };
        let tenant = TenantId::parse(TENANT).unwrap_or_else(|_| unreachable!("valid ID"));
        let subject = subject
            .map(|subject| subject.trim().to_owned())
            .filter(|subject| !subject.is_empty() && !subject.chars().any(char::is_control));
        let narrowing = match &subject {
            Some(subject) => GenesisAdministrator::Subject {
                subject: subject.clone(),
            },
            None => GenesisAdministrator::Email {
                email: administrator.clone(),
            },
        };
        let genesis = Genesis {
            provider,
            administrator: narrowing,
        };
        let config = genesis_config(&tenant, "Acme", &genesis)
            .unwrap_or_else(|error| unreachable!("{error}"));
        let server = ServerContext::Known {
            public_url: "https://mdm.example.com".to_owned(),
            mattrax: (!oidc).then(|| mttx_config_schema::MattraxSso {
                services_url: "https://mattrax.app".to_owned(),
                key_id: "sha256:aa".to_owned(),
            }),
        };
        let errors: Vec<_> = config
            .validate(&server)
            .map_or_else(
                |issues| issues,
                mttx_config_schema::Validated::into_warnings,
            )
            .into_iter()
            .filter(mttx_domain::Issue::is_error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
        let [entry] = config.tenant.access.as_slice() else {
            unreachable!("one access entry")
        };
        assert_eq!(entry.role.as_deref(), Some("administrator"));
        match &subject {
            Some(subject) => {
                assert_eq!(entry.subject.as_deref(), Some(subject.as_str()));
                assert_eq!(entry.email, None);
            }
            None => {
                assert_eq!(entry.email.as_deref(), Some(administrator.as_str()));
                assert_eq!(entry.subject, None);
            }
        }
    }
}
