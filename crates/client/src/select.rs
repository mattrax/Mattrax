//! Choosing the credential for a tenant: a stored session through one of the
//! tenant's providers, else a session exchanged for the Mattrax account when
//! the tenant offers `mattrax`, else the person has to sign in.

use std::collections::BTreeSet;

use mttx_api::SignInProvider;
use mttx_domain::TenantId;

use crate::client::{Client, normalise_server};
use crate::context::Context;
use crate::credentials::{Credentials, StoredCredential, StoredKey};
use crate::dpop::{DpopKey, KeyStore, create_key};
use crate::error::{CallError, Error};
use crate::services::Services;

/// The ID of the built-in Mattrax SSO provider.
pub const MATTRAX_PROVIDER: &str = "mattrax";

/// Which credential a tenant command uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The stored session through the provider with this identity.
    Stored(String),
    /// A new session through `mattrax`, whose identity this is, exchanged for
    /// the Mattrax account.
    Exchange(String),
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
        Some(provider) if serves(&provider) => Choice::Exchange(provider.identity.clone()),
        _ => Choice::SignIn {
            mattrax: mattrax.is_some(),
        },
    }
}

/// A client for `tenant` on `server` with the credential [`choose`] picks. A
/// token from the environment or CI takes precedence over every stored one.
/// An exchanged session is stored, with a key made in `keys`.
pub async fn tenant_client(
    context: &Context,
    server: &str,
    tenant: &TenantId,
    keys: KeyStore,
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
    match choose(&offered, &stored, account, &server) {
        Choice::Stored(identity) => Ok(Client::with_credential(
            &server,
            context.clone(),
            credentials.get(&server, &identity).cloned(),
        )),
        Choice::Exchange(identity) => {
            let credential = exchange_account(context, &server, &identity, keys).await?;
            Ok(Client::with_credential(
                server,
                context.clone(),
                Some(credential),
            ))
        }
        Choice::SignIn { mattrax } => Err(Error::TenantSignInNeeded {
            server,
            tenant: tenant.clone(),
            mattrax,
        }),
    }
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

/// After a session through `mattrax` expired, exchanges the Mattrax account
/// for a new one with the same key. `None` when `client`'s session isn't
/// through `mattrax`, or the account isn't signed in.
pub async fn reexchange(
    context: &Context,
    client: &Client,
    keys: KeyStore,
) -> Result<Option<Client>, Error> {
    let Some(stored) = client.stored() else {
        return Ok(None);
    };
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    if credentials.account.is_none() {
        return Ok(None);
    }
    let server = client.server();
    if mattrax_identity(context, server).await?.as_deref() != Some(stored.provider.as_str()) {
        return Ok(None);
    }
    let credential = exchange_account(context, server, &stored.provider, keys).await?;
    Ok(Some(Client::with_credential(
        server,
        context.clone(),
        Some(credential),
    )))
}

/// Exchanges the Mattrax account for a session on `server` through `mattrax`
/// (whose identity is `identity`) and stores it. The key of a session already
/// stored there is kept; otherwise a key is made in `keys`.
pub async fn exchange_account(
    context: &Context,
    server: &str,
    identity: &str,
    keys: KeyStore,
) -> Result<StoredCredential, Error> {
    let server = normalise_server(server);
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let account = credentials.account.clone().ok_or(Error::AccountSignedOut)?;
    if !account_serves(identity, &account.services_url, &server) {
        return Err(Error::Other(format!(
            "{server} signs in to Mattrax with another Cloud Services than your account's ({}); run `mttx auth login --server {server}`",
            account.services_url
        )));
    }
    let previous = credentials.get(&server, identity).cloned();
    let key = match &previous {
        Some(previous) => previous.key.load().map_err(Error::Credentials)?,
        None => {
            create_key(keys, &*context.entropy)
                .map_err(Error::Credentials)?
                .key
        }
    };
    let id_token = Services::new(&account.services_url, context.clone())
        .id_token(&account.token, &server)
        .await?;
    let client = Client::new(&server, context.clone());
    let exchanged = exchange(&client, &key, &id_token).await;
    let credential = match exchanged {
        Ok(credential) => credential,
        Err(error) => {
            if previous.is_none() {
                let _ = StoredKey::from_key(&key).delete();
            }
            return Err(error);
        }
    };
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    credentials.insert(server, credential.clone());
    credentials.save(context).map_err(Error::Credentials)?;
    Ok(credential)
}

async fn exchange(
    client: &Client,
    key: &DpopKey,
    id_token: &str,
) -> Result<StoredCredential, Error> {
    let grant = client
        .exchange_id_token(key, id_token)
        .await
        .map_err(CallError::into_error)?;
    let session = client.session_with_key(&grant.access_token, key).await?;
    Ok(StoredCredential {
        email: session.email.as_ref().map(ToString::to_string),
        provider: session.provider,
        subject: session.subject,
        token: grant.access_token,
        key: StoredKey::from_key(key),
    })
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
            Choice::Exchange(identity) => {
                let services = account.expect("exchanging needs the account");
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
