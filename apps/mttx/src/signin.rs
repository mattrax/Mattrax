//! Interactive terminal sign-in flow.

use mttx_client::{Client, StoredCredential};
use mttx_domain::Email;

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
            Err(mttx_client::Error::Api(api)) if api.problem.code == "wrong-code" => {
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
