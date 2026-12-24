//! The state `mttx init` keeps between runs, and the genesis configuration it
//! creates a tenant with.
//!
//! The tenant ID is chosen and recorded in `<config>.pending` before the server
//! is asked to create it. A run that stops part way resumes from this file, so a
//! retry can't create a second tenant. Only `mttx init --abandon` removes it.

use std::path::{Path, PathBuf};

use mttx_config::ResolvedConfig;
use mttx_domain::{Email, TenantId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::context::Context;
use crate::error::Error;
use crate::files::Mode;
use crate::select::MATTRAX_PROVIDER;

/// A tenant `mttx init` has started creating.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingInit {
    /// The normalised server URL the tenant is created on.
    pub server: String,
    pub name: String,
    pub tenant_id: TenantId,
    /// Who grants the creation. A retry must be granted by the same creator.
    pub creator: PendingCreator,
    /// The genesis configuration's choices, with a creator key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genesis: Option<Genesis>,
}

/// Who grants a tenant's creation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PendingCreator {
    /// A local creator key, by key ID.
    Key { id: String },
    /// Cloud Services, for the signed-in Mattrax account.
    Services,
}

/// What a key grant's genesis configuration grants: the first administrator,
/// by email or subject, through one sign-in provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Genesis {
    pub provider: GenesisProvider,
    pub administrator: GenesisAdministrator,
}

/// How the genesis `administrator` entry narrows to the first administrator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "kebab-case")]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum GenesisProvider {
    /// Mattrax SSO, when Cloud Services is on.
    Mattrax,
    /// An OpenID Connect provider.
    Oidc { issuer: String, client_id: String },
}

/// The ID the genesis configuration gives an OpenID Connect provider.
pub const GENESIS_OIDC_PROVIDER: &str = "sso";

/// The genesis configuration for a key grant: the provider, and an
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
    let entry = match &genesis.administrator {
        GenesisAdministrator::Email { email } => json!({
            "role": "administrator",
            "provider": provider,
            "email": email.as_str(),
        }),
        GenesisAdministrator::Subject { subject } => json!({
            "role": "administrator",
            "provider": provider,
            "subject": subject,
        }),
    };
    Ok(serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": name,
            "providers": providers,
            "access": [entry],
        },
    }))?)
}

/// The pending file beside the configuration: `mattrax.yaml` gives
/// `mattrax.yaml.pending`.
pub fn pending_path(config: &Path) -> PathBuf {
    let mut name = config
        .file_name()
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    name.push(".pending");
    config.with_file_name(name)
}

pub fn read_pending(context: &Context, path: &Path) -> Result<Option<PendingInit>, Error> {
    match context.files.read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|error| {
            Error::Other(format!(
                "could not read '{}': {error}; delete it and run `mttx init` again, or use --abandon",
                path.display()
            ))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Other(format!(
            "could not read '{}': {error}",
            path.display()
        ))),
    }
}

pub fn write_pending(context: &Context, path: &Path, pending: &PendingInit) -> Result<(), Error> {
    let bytes = serde_json::to_vec_pretty(pending)?;
    context
        .files
        .write(path, &bytes, Mode::Private)
        .map_err(|error| Error::Other(format!("could not write '{}': {error}", path.display())))
}

pub fn remove_pending(context: &Context, path: &Path) -> Result<(), Error> {
    context
        .files
        .remove(path)
        .map_err(|error| Error::Other(format!("could not remove '{}': {error}", path.display())))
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
    let mut out = String::with_capacity(exported.len() + 128);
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
    for line in rest {
        out.push_str(line);
        out.push('\n');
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
            services_url: (!oidc).then(|| "https://mattrax.app".to_owned()),
        };
        let errors: Vec<_> = config
            .validate(&server)
            .into_iter()
            .filter(|issue| !issue.warning)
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
