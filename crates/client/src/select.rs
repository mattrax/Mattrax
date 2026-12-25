//! Choosing the credential for a tenant: a stored session through one of the
//! tenant's providers, else the Mattrax account when the tenant offers
//! `mattrax`, else the person has to sign in.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_api::SignInProvider;
use mttx_domain::TenantId;

use crate::client::{Client, normalise_server};
use crate::context::Context;
use crate::credentials::{Credentials, StoredCredential, StoredKey};
use crate::dpop::DpopKey;
use crate::error::Error;
use crate::services::Services;

/// The ID of the built-in Mattrax SSO provider.
pub const MATTRAX_PROVIDER: &str = "mattrax";

/// Which credential a tenant command uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The stored session through the provider with this identity.
    Stored(String),
    /// The Mattrax account, through `mattrax`, whose identity this is.
    Account(String),
    /// Nothing stored can sign in. `mattrax` says whether signing in to the
    /// Mattrax account would.
    SignIn { mattrax: bool },
}

/// Whether the Mattrax account of `services_url` can sign in to `server`
/// through a `mattrax` provider with `identity`: its issuer must be the
/// account's Cloud Services and its audience the server's origin, so an ID
/// token is never minted for a server that names another issuer.
pub fn account_serves(identity: &str, services_url: &str, server: &str) -> bool {
    let Some((issuer, audience)) = identity
        .strip_prefix("oidc:")
        .and_then(|rest| rest.rsplit_once('#'))
    else {
        return false;
    };
    mttx_config_schema::normalise_issuer(issuer)
        == mttx_config_schema::normalise_issuer(services_url)
        && audience.trim_end_matches('/') == normalise_server(server)
}

/// Chooses the credential for a tenant on `server` that offers `offered`,
/// given the identities of the sessions stored on it and the Cloud Services
/// URL of the Mattrax account, when it's signed in.
pub fn choose(
    offered: &[SignInProvider],
    stored: &BTreeSet<String>,
    account: Option<&str>,
    server: &str,
) -> Choice {
    if let Some(provider) = offered
        .iter()
        .find(|provider| stored.contains(&provider.identity))
    {
        return Choice::Stored(provider.identity.clone());
    }
    let mattrax = offered
        .iter()
        .find(|provider| provider.id == MATTRAX_PROVIDER);
    let serves = |provider: &&SignInProvider| {
        account.is_some_and(|services_url| account_serves(&provider.identity, services_url, server))
    };
    match mattrax {
        Some(provider) if serves(&provider) => Choice::Account(provider.identity.clone()),
        _ => Choice::SignIn {
            mattrax: mattrax.is_some(),
        },
    }
}

/// A client for `tenant` on `server` with the credential [`choose`] picks. A
/// token from the environment or CI takes precedence over every stored one.
pub async fn tenant_client(
    context: &Context,
    server: &str,
    tenant: &TenantId,
) -> Result<Client, Error> {
    let server = normalise_server(server);
    if context.oidc_token.is_some() || context.github_oidc.is_some() {
        return Ok(Client::new(server, context.clone()));
    }
    let offered = Client::new(&server, context.clone())
        .auth_providers(Some(tenant))
        .await?;
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let stored = credentials
        .sessions(&server)
        .map(|credential| credential.provider.clone())
        .collect();
    let account = credentials
        .account
        .as_ref()
        .map(|account| account.services_url.as_str());
    let credential = match choose(&offered, &stored, account, &server) {
        Choice::Stored(identity) => credentials.get(&server, &identity).cloned(),
        Choice::Account(identity) => Some(account_credential(context, &server, &identity).await?),
        Choice::SignIn { mattrax } => {
            return Err(Error::TenantSignInNeeded {
                server,
                tenant: tenant.clone(),
                mattrax,
            });
        }
    };
    Ok(Client::with_credential(server, context.clone(), credential))
}

/// The identity of `mattrax` on `server`, when Cloud Services is on there.
pub async fn mattrax_identity(context: &Context, server: &str) -> Result<Option<String>, Error> {
    Ok(Client::new(server, context.clone())
        .auth_providers(None)
        .await?
        .into_iter()
        .find(|provider| provider.id == MATTRAX_PROVIDER)
        .map(|provider| provider.identity))
}

/// After `client`'s sign-in through `mattrax` expired, a client with a fresh
/// ID token from the Mattrax account. `None` when the account isn't signed in
/// or doesn't serve that identity.
pub async fn renew(context: &Context, client: &Client) -> Result<Option<Client>, Error> {
    let Some(stored) = client.stored() else {
        return Ok(None);
    };
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let server = client.server();
    if !credentials
        .account
        .is_some_and(|account| account_serves(&stored.provider, &account.services_url, server))
    {
        return Ok(None);
    }
    let credential = account_credential(context, server, &stored.provider).await?;
    Ok(Some(Client::with_credential(
        server,
        context.clone(),
        Some(credential),
    )))
}

/// The Mattrax account's credential on `server` through `mattrax` (whose
/// identity is `identity`): an ID token Cloud Services binds to a key made for
/// this command alone. Nothing is stored.
pub async fn account_credential(
    context: &Context,
    server: &str,
    identity: &str,
) -> Result<StoredCredential, Error> {
    let server = normalise_server(server);
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let account = credentials.account.ok_or(Error::AccountSignedOut)?;
    if !account_serves(identity, &account.services_url, &server) {
        return Err(Error::Other(format!(
            "{server} signs in to Mattrax with another Cloud Services than your account's ({}); run `mttx auth login --server {server}`",
            account.services_url
        )));
    }
    let key = DpopKey::generate(&*context.entropy).map_err(Error::Credentials)?;
    let token = Services::new(&account.services_url, context.clone())
        .id_token(&account.token, &key, &server)
        .await?;
    let subject = subject_of(&token).ok_or_else(|| {
        Error::Other("Mattrax Cloud Services returned a malformed ID token".to_owned())
    })?;
    Ok(StoredCredential {
        email: account.email,
        provider: identity.to_owned(),
        subject,
        token,
        key: StoredKey::from_key(&key),
    })
}

fn subject_of(id_token: &str) -> Option<String> {
    let payload = URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    claims.get("sub")?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use mttx_api::SignInProtocol;

    use super::*;

    const SERVER: &str = "https://mdm.example";
    const SERVICES: [&str; 3] = [
        "https://mattrax.app",
        "https://mattrax.app/",
        "https://evil.example",
    ];
    const AUDIENCES: [&str; 3] = [SERVER, "https://mdm.example/", "https://other.example"];

    fn matches(identity: &str, services: &str) -> bool {
        let (issuer, audience) = identity
            .strip_prefix("oidc:")
            .and_then(|rest| rest.rsplit_once('#'))
            .expect("an OIDC identity");
        issuer.trim_end_matches('/') == services.trim_end_matches('/')
            && audience.trim_end_matches('/') == SERVER
    }

    fn provider(seed: u8) -> SignInProvider {
        let index = seed % 6;
        let id = if index == 0 {
            MATTRAX_PROVIDER.to_owned()
        } else {
            format!("p{index}")
        };
        let identity = if index == 0 {
            let issuer = SERVICES[usize::from(seed / 6) % SERVICES.len()];
            let audience = AUDIENCES[usize::from(seed / 18) % AUDIENCES.len()];
            format!("oidc:{issuer}#{audience}")
        } else {
            format!("oidc:https://idp{index}.example#mdm")
        };
        SignInProvider {
            name: id.clone(),
            identity,
            id,
            protocol: SignInProtocol::Oidc,
        }
    }

    #[tear_pbt::test]
    fn the_chosen_credential_is_always_one_the_tenant_offers(
        offered: Vec<u8>,
        stored: Vec<u8>,
        account: Option<u8>,
    ) {
        let account = account.map(|seed| SERVICES[usize::from(seed) % SERVICES.len()]);
        let offered: Vec<SignInProvider> = offered.into_iter().map(provider).collect();
        let stored: BTreeSet<String> = stored
            .into_iter()
            .map(|seed| provider(seed).identity)
            .collect();
        let identities: BTreeSet<&str> = offered
            .iter()
            .map(|provider| provider.identity.as_str())
            .collect();
        let mattrax = offered
            .iter()
            .find(|provider| provider.id == MATTRAX_PROVIDER);
        let any_stored = offered
            .iter()
            .any(|provider| stored.contains(&provider.identity));
        match choose(&offered, &stored, account, SERVER) {
            Choice::Stored(identity) => {
                assert!(identities.contains(identity.as_str()));
                assert!(stored.contains(&identity));
            }
            Choice::Account(identity) => {
                let services = account.expect("the account is signed in");
                assert!(!any_stored);
                assert!(matches(&identity, services));
                assert_eq!(
                    Some(identity.as_str()),
                    mattrax.map(|p| p.identity.as_str())
                );
            }
            Choice::SignIn { mattrax: offers } => {
                assert!(!any_stored);
                assert_eq!(offers, mattrax.is_some());
                let serves = mattrax.is_some_and(|provider| {
                    account.is_some_and(|services| matches(&provider.identity, services))
                });
                assert!(!serves);
            }
        }
    }
}
