//! Storing and ending sign-ins: server sessions, keyed by server and provider
//! identity, and the Mattrax account.

use mttx_config_schema::ProviderIdentity;

use crate::client::{Client, normalise_server};
use crate::context::Context;
use crate::credentials::{Credentials, StoredAccount, StoredCredential};
use crate::error::Error;
use crate::services::Services;

/// What saving a sign-in did to the session it replaced.
#[derive(Debug)]
pub struct Stored {
    /// The normalised server URL the sign-in is stored under.
    pub server: String,
    /// The identity of the provider the sign-in came through.
    pub identity: ProviderIdentity,
    /// Whether an earlier session on the server through the same provider was replaced.
    pub replaced: bool,
    /// Why the earlier session could not be ended on the server. Its key and
    /// record are removed regardless.
    pub previous_sign_out_error: Option<Error>,
}

/// Store a new sign-in on a server. The earlier session on that server through
/// the same provider is signed out first, and its key is deleted with its
/// record. Sessions through other providers are kept.
pub async fn store_sign_in(
    context: &Context,
    server: &str,
    identity: ProviderIdentity,
    credential: StoredCredential,
) -> Result<Stored, Error> {
    let server = normalise_server(server);
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let previous = credentials.insert(server.clone(), identity.clone(), credential);
    credentials.save(context).map_err(Error::Credentials)?;
    let replaced = previous.is_some();
    let previous_sign_out_error = match previous {
        Some(previous) => end_session(context, &server, (identity.clone(), previous)).await,
        None => None,
    };
    Ok(Stored {
        server,
        identity,
        replaced,
        previous_sign_out_error,
    })
}

/// Ends `stored` on the server and deletes its key, returning why the server
/// call failed, if it did.
async fn end_session(
    context: &Context,
    server: &str,
    stored: (ProviderIdentity, StoredCredential),
) -> Option<Error> {
    let key = stored.1.key.clone();
    let client = Client::with_credential(server, context.clone(), Some(stored));
    let error = client.sign_out_stored().await.err();
    drop(client);
    let _ = key.delete();
    error
}

/// One session that was signed out.
#[derive(Debug)]
pub struct SignedOut {
    /// The identity of the provider the session came through.
    pub identity: ProviderIdentity,
    pub credential: StoredCredential,
    /// An error from ending the session on the server, if any.
    pub logout_error: Option<Error>,
}

/// The result of signing out from a server.
#[derive(Debug)]
pub struct SignOut {
    /// The normalised server URL.
    pub server: String,
    pub sessions: Vec<SignedOut>,
}

/// Ends the stored sessions on `server` (only the one through `provider`, when
/// given), then removes their records. A record is removed even when the
/// server call fails.
pub async fn sign_out(
    context: &Context,
    server: &str,
    provider: Option<&ProviderIdentity>,
) -> Result<SignOut, Error> {
    let server = normalise_server(server);
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let removed: Vec<(ProviderIdentity, StoredCredential)> = match provider {
        Some(identity) => credentials
            .remove(&server, identity)
            .map(|credential| (identity.clone(), credential))
            .into_iter()
            .collect(),
        None => credentials.remove_server(&server),
    };
    credentials.save(context).map_err(Error::Credentials)?;
    let mut sessions = Vec::new();
    for (identity, credential) in removed {
        let logout_error =
            end_session(context, &server, (identity.clone(), credential.clone())).await;
        sessions.push(SignedOut {
            identity,
            credential,
            logout_error,
        });
    }
    Ok(SignOut { server, sessions })
}

/// Stores the Mattrax account in place of any earlier one, returning the
/// account it replaced.
pub fn store_account(
    context: &Context,
    account: StoredAccount,
) -> Result<Option<StoredAccount>, Error> {
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let previous = credentials.account.replace(account);
    credentials.save(context).map_err(Error::Credentials)?;
    Ok(previous)
}

/// The result of signing out of the Mattrax account.
#[derive(Debug)]
pub struct AccountSignOut {
    /// The account that was signed in.
    pub account: Option<StoredAccount>,
    /// An error from ending the session on Cloud Services, if any.
    pub logout_error: Option<Error>,
}

/// Ends the Mattrax account's session on Cloud Services and removes it. The
/// record is removed even when Cloud Services fails.
pub async fn sign_out_account(context: &Context) -> Result<AccountSignOut, Error> {
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let account = credentials.account.take();
    credentials.save(context).map_err(Error::Credentials)?;
    let logout_error = match &account {
        Some(account) => Services::new(&account.services_url, context.clone())
            .sign_out(&account.token)
            .await
            .err(),
        None => None,
    };
    Ok(AccountSignOut {
        account,
        logout_error,
    })
}
