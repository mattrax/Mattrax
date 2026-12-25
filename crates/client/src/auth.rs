//! Storing and ending sign-ins: server sessions, keyed by server and provider
//! identity, and the Mattrax account.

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
    credential: StoredCredential,
) -> Result<Stored, Error> {
    let server = normalise_server(server);
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let previous = credentials.insert(server.clone(), credential);
    credentials.save(context).map_err(Error::Credentials)?;
    let replaced = previous.is_some();
    let previous_sign_out_error = match previous {
        Some(previous) => end_session(context, &server, previous).await,
        None => None,
    };
    Ok(Stored {
        server,
        replaced,
        previous_sign_out_error,
    })
}

/// Ends `stored` on the server and deletes its key, returning why the server
/// call failed, if it did.
async fn end_session(context: &Context, server: &str, stored: StoredCredential) -> Option<Error> {
    let key = stored.key.clone();
    let client = Client::with_credential(server, context.clone(), Some(stored));
    let error = client.sign_out_stored().await.err();
    drop(client);
    let _ = key.delete();
    error
}

/// One session that was signed out.
#[derive(Debug)]
pub struct SignedOut {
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
    provider: Option<&str>,
) -> Result<SignOut, Error> {
    let server = normalise_server(server);
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let removed = match provider {
        Some(provider) => credentials.remove(&server, provider).into_iter().collect(),
        None => credentials.remove_server(&server),
    };
    credentials.save(context).map_err(Error::Credentials)?;
    let mut sessions = Vec::new();
    for credential in removed {
        let logout_error = end_session(context, &server, credential.clone()).await;
        sessions.push(SignedOut {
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

/// Parse a human-readable duration such as `7d`, `12h` or `30m`.
pub fn parse_duration(value: &str) -> Result<std::time::Duration, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("duration is empty".to_owned());
    }
    let (number, unit) = value.split_at(value.len() - 1);
    let amount: u64 = number
        .parse()
        .map_err(|_| format!("invalid duration '{value}'; try 7d, 12h or 30m"))?;
    let seconds = match unit {
        "s" => amount,
        "m" => amount * 60,
        "h" => amount * 60 * 60,
        "d" => amount * 24 * 60 * 60,
        "w" => amount * 7 * 24 * 60 * 60,
        "y" => amount * 365 * 24 * 60 * 60,
        _ => {
            return Err(format!(
                "invalid duration unit in '{value}'; use s, m, h, d, w or y"
            ));
        }
    };
    if seconds == 0 {
        return Err("duration must be positive".to_owned());
    }
    Ok(std::time::Duration::from_secs(seconds))
}
