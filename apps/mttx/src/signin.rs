//! Shared email and token sign-in flow.

use mttx_domain::Email;

use crate::client::Client;
use crate::credentials::{Credentials, StoredCredential};
use crate::error::Error;
use crate::prompt;

/// Sign in with an email code, prompting for the email and code.
pub async fn sign_in_email(
    server: &str,
    email_arg: Option<String>,
) -> Result<StoredCredential, Error> {
    let mut client = Client::new(server)?;
    let email_text = if let Some(email) = email_arg {
        email
    } else {
        let suggested = prompt::git_config("user.email");
        let answer = match &suggested {
            Some(email) => prompt::ask(&format!("Email [{email}]: "))?,
            None => prompt::ask("Email: ")?,
        };
        if answer.is_empty() {
            suggested.ok_or_else(|| "an email address is required".to_owned())?
        } else {
            answer
        }
    };
    let email = Email::parse(&email_text).map_err(|error| error.to_string())?;

    let response = client.start_login(email.clone()).await?;
    println!("Check your email for a six-digit sign-in code.");
    loop {
        let code = prompt::ask("Code: ")?;
        match client.verify_login(&response.login_id, &code).await {
            Ok(session) => {
                return Ok(StoredCredential::Session {
                    email: session.account.email,
                    access_token: session.tokens.access_token,
                    refresh_token: session.tokens.refresh_token,
                    access_expires_at: session.tokens.access_expires_at,
                    refresh_expires_at: session.tokens.refresh_expires_at,
                });
            }
            Err(crate::client::Error::Api(api)) if api.problem.code == "wrong-code" => {
                if let Some(left) = api.problem.attempts_left {
                    eprintln!("Incorrect code; {left} attempt(s) left.");
                } else {
                    eprintln!("Incorrect code.");
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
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
    let key = crate::client::normalise_server(server);
    let mut credentials = Credentials::load().map_err(|error| crate::error::msg(error))?;
    credentials.insert(key.clone(), credential);
    credentials.save().map_err(|error| crate::error::msg(error))?;
    Ok(key)
}
