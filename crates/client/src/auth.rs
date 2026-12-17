//! High-level authentication and credential management.

use std::time::Duration;

use crate::client::{Client, normalise_server};
use crate::credentials::{Credentials, StoredCredential};
use crate::error::Error;

/// A stored credential for one server.
#[derive(Debug)]
pub struct SignOut {
    /// The normalised server URL.
    pub server: String,
    /// Whether a credential was stored and has been removed.
    pub was_signed_in: bool,
    /// An error from revoking the session on the server, if any.
    pub logout_error: Option<Error>,
}

/// Sign in with a personal token, verifying it with `getSession`.
pub async fn sign_in_token(server: &str, token: &str) -> Result<StoredCredential, Error> {
    let mut client = Client::with_token(server, token.to_owned())?;
    let session = client.get_session().await?;
    Ok(StoredCredential::Personal {
        email: session.account.email,
        token: token.to_owned(),
    })
}

/// Store a credential for the normalised server URL.
pub fn save_credential(server: &str, credential: StoredCredential) -> Result<String, Error> {
    let key = normalise_server(server);
    let mut credentials = Credentials::load().map_err(Error::Credentials)?;
    credentials.insert(key.clone(), credential);
    credentials.save().map_err(Error::Credentials)?;
    Ok(key)
}

/// Remove the stored credential for a server and revoke its session if it is
/// a session credential.
pub async fn sign_out(server: &str) -> Result<SignOut, Error> {
    let server = normalise_server(server);
    let mut credentials = Credentials::load().map_err(Error::Credentials)?;
    let Some(credential) = credentials.remove(&server) else {
        return Ok(SignOut {
            server,
            was_signed_in: false,
            logout_error: None,
        });
    };

    let mut logout_error = None;
    if let StoredCredential::Session { refresh_token, .. } = &credential {
        let mut client = Client::new(&server)?;
        if let Err(error) = client.logout(refresh_token).await {
            logout_error = Some(error);
        }
    }
    credentials.save().map_err(Error::Credentials)?;
    Ok(SignOut {
        server,
        was_signed_in: true,
        logout_error,
    })
}

/// Parse a human-readable duration such as `7d`, `12h` or `30m`.
pub fn parse_duration(value: &str) -> Result<Duration, String> {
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
    Ok(Duration::from_secs(seconds))
}
