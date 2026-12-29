//! Choosing the credential for a tenant: a stored session through one of the
//! tenant's providers, else the Mattrax account when the tenant offers
//! `mattrax`, else the person has to sign in.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_api::{SignInProvider, SignInProvidersQuery};
use mttx_config_schema::{MATTRAX_PROVIDER, ProviderIdentity};
use mttx_domain::TenantId;

use crate::error::Error;
use crate::host::context::Context;
use crate::host::credentials::{Credentials, StoredCredential, StoredKey};
use crate::host::dpop::DpopKey;
use crate::remote::client::Client;
use crate::remote::services::Services;
use crate::remote::transport::normalise_server;

/// Which credential a tenant command uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The stored session through the provider with this identity.
    Stored(ProviderIdentity),
    /// The Mattrax account, through `mattrax`, whose identity this is.
    Account(ProviderIdentity),
    /// Nothing stored can sign in. `mattrax` says whether signing in to the
    /// Mattrax account would.
    SignIn { mattrax: bool },
}

/// Chooses the credential for a tenant that offers `offered`, given the
/// identities of the sessions stored on its server and the Cloud Services URL
/// of the Mattrax account, when it's signed in. An offered identity that isn't
/// a provider identity is an error: the server is not one this mttx can sign in to.
pub fn choose(
    offered: &[SignInProvider],
    stored: &BTreeSet<ProviderIdentity>,
    account: Option<&str>,
) -> Result<Choice, String> {
    let offered = offered
        .iter()
        .map(|provider| {
            Ok((
                provider.identity.parse::<ProviderIdentity>()?,
                provider.id == MATTRAX_PROVIDER,
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if let Some((identity, _)) = offered
        .iter()
        .find(|(identity, _)| stored.contains(identity))
    {
        return Ok(Choice::Stored(identity.clone()));
    }
    let mattrax = offered.iter().find(|(_, mattrax)| *mattrax);
    match (mattrax, account) {
        (Some((identity, _)), Some(services_url))
            if identity.audience_for(services_url).is_some() =>
        {
            Ok(Choice::Account(identity.clone()))
        }
        _ => Ok(Choice::SignIn {
            mattrax: mattrax.is_some(),
        }),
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
        .auth_providers(SignInProvidersQuery {
            tenant: Some(tenant.clone()),
            ..Default::default()
        })
        .await?;
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let stored = credentials
        .sessions(&server)
        .map(|(identity, _)| identity.clone())
        .collect();
    let account = credentials
        .account
        .as_ref()
        .map(|account| account.services_url.as_str());
    let credential = match choose(&offered, &stored, account).map_err(Error::Other)? {
        Choice::Stored(identity) => credentials
            .get(&server, &identity)
            .cloned()
            .map(|credential| (identity, credential)),
        Choice::Account(identity) => {
            let credential = account_credential(context, &server, &identity).await?;
            Some((identity, credential))
        }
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
pub async fn mattrax_identity(
    context: &Context,
    server: &str,
) -> Result<Option<ProviderIdentity>, Error> {
    Client::new(server, context.clone())
        .auth_providers(SignInProvidersQuery::default())
        .await?
        .into_iter()
        .find(|provider| provider.id == MATTRAX_PROVIDER)
        .map(|provider| {
            provider.identity.parse().map_err(|error| {
                Error::Other(format!(
                    "{server} offered a Mattrax identity that is not a provider identity: {error}"
                ))
            })
        })
        .transpose()
}

/// After `client`'s sign-in through `mattrax` expired, a client with a fresh
/// ID token from the Mattrax account. `None` when the account isn't signed in
/// or doesn't serve that identity.
pub async fn renew(context: &Context, client: &Client) -> Result<Option<Client>, Error> {
    let Some((identity, _)) = client.stored() else {
        return Ok(None);
    };
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let server = client.server();
    if !credentials
        .account
        .is_some_and(|account| identity.audience_for(&account.services_url).is_some())
    {
        return Ok(None);
    }
    let credential = account_credential(context, server, identity).await?;
    Ok(Some(Client::with_credential(
        server,
        context.clone(),
        Some((identity.clone(), credential)),
    )))
}

/// The Mattrax account's credential on `server` through `mattrax` (whose
/// identity is `identity`): an ID token Cloud Services binds to a key made for
/// this command alone. Nothing is stored.
pub async fn account_credential(
    context: &Context,
    server: &str,
    identity: &ProviderIdentity,
) -> Result<StoredCredential, Error> {
    let server = normalise_server(server);
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let account = credentials.account.ok_or(Error::AccountSignedOut)?;
    let Some(audience) = identity.audience_for(&account.services_url) else {
        return Err(Error::Other(format!(
            "{server} signs in to Mattrax with another Cloud Services than your account's ({}); run `mttx auth login --server {server}`",
            account.services_url
        )));
    };
    let key = DpopKey::generate(&*context.entropy).map_err(Error::Credentials)?;
    let token = Services::new(&account.services_url, context.clone())
        .id_token(&account.token, &key, audience)
        .await?;
    let subject = subject_of(&token).ok_or_else(|| {
        Error::Other("Mattrax Cloud Services returned a malformed ID token".to_owned())
    })?;
    Ok(StoredCredential {
        email: account.email,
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

    const SERVICES: [&str; 3] = [
        "https://mattrax.app",
        "https://mattrax.app/",
        "https://evil.example",
    ];
    const AUDIENCES: [&str; 3] = ["sha256:aa", "sha256:bb", "sha256:cc"];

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
            mttx_config_schema::oidc_identity(issuer, audience)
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
        let stored: BTreeSet<ProviderIdentity> = stored
            .into_iter()
            .map(|seed| {
                provider(seed)
                    .identity
                    .parse()
                    .expect("a provider identity")
            })
            .collect();
        let identities: BTreeSet<ProviderIdentity> = offered
            .iter()
            .map(|provider| provider.identity.parse().expect("a provider identity"))
            .collect();
        let mattrax = offered
            .iter()
            .find(|provider| provider.id == MATTRAX_PROVIDER);
        let any_stored = identities.iter().any(|identity| stored.contains(identity));
        match choose(&offered, &stored, account)
            .expect("the offered identities are provider identities")
        {
            Choice::Stored(identity) => {
                assert!(identities.contains(&identity));
                assert!(stored.contains(&identity));
            }
            Choice::Account(identity) => {
                let services = account.expect("the account is signed in");
                assert!(!any_stored);
                assert!(identity.audience_for(services).is_some());
                assert_eq!(
                    Some(identity.to_string()),
                    mattrax.map(|p| p.identity.clone())
                );
            }
            Choice::SignIn { mattrax: offers } => {
                assert!(!any_stored);
                assert_eq!(offers, mattrax.is_some());
                let serves = mattrax.is_some_and(|provider| {
                    account.is_some_and(|services| {
                        provider
                            .identity
                            .parse::<ProviderIdentity>()
                            .expect("a provider identity")
                            .audience_for(services)
                            .is_some()
                    })
                });
                assert!(!serves);
            }
        }
    }
}
