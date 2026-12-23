//! Stored sign-in and sign-out.

use crate::client::{Client, normalise_server};
use crate::context::Context;
use crate::credentials::{Credentials, StoredCredential};
use crate::error::Error;

/// What saving a sign-in did to the session it replaced.
#[derive(Debug)]
pub struct Stored {
    /// The normalised server URL the sign-in is stored under.
    pub server: String,
    /// Whether an earlier session for the server was replaced.
    pub replaced: bool,
    /// Why the earlier session could not be ended on the server. Its key and
    /// record are removed regardless.
    pub previous_sign_out_error: Option<Error>,
}

/// Store a new sign-in for a server. The earlier session for that server is
/// signed out first, and its key is deleted with its record.
pub async fn store_sign_in(
    context: &Context,
    server: &str,
    credential: StoredCredential,
) -> Result<Stored, Error> {
    let server = normalise_server(server);
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let previous = credentials.remove(&server);
    let replaced = previous.is_some();
    let mut previous_sign_out_error = None;
    if let Some(previous) = previous {
        let key = previous.key.clone();
        let client = Client::with_credential(&server, context.clone(), Some(previous));
        if let Err(error) = client.sign_out_stored().await {
            previous_sign_out_error = Some(error);
        }
        drop(client);
        let _ = key.delete();
    }
    credentials.insert(server.clone(), credential);
    credentials.save(context).map_err(Error::Credentials)?;
    Ok(Stored {
        server,
        replaced,
        previous_sign_out_error,
    })
}

/// The result of signing out from one server.
#[derive(Debug)]
pub struct SignOut {
    /// The normalised server URL.
    pub server: String,
    /// Whether a credential was stored and has been removed.
    pub was_signed_in: bool,
    /// An error from ending the session on the server, if any.
    pub logout_error: Option<Error>,
}

/// End the stored session on the server, then remove its credential. The local
/// credential is removed even when the server call fails.
pub async fn sign_out(context: &Context, server: &str) -> Result<SignOut, Error> {
    let server = normalise_server(server);
    let mut credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let Some(stored) = credentials.remove(&server) else {
        return Ok(SignOut {
            server,
            was_signed_in: false,
            logout_error: None,
        });
    };

    let key = stored.key.clone();
    let client = Client::with_credential(&server, context.clone(), Some(stored));
    let logout_error = client.sign_out_stored().await.err();
    drop(client);
    credentials.save(context).map_err(Error::Credentials)?;
    let _ = key.delete();
    Ok(SignOut {
        server,
        was_signed_in: true,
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
