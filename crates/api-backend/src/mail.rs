//! Sign-in email delivery.

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use lettre::message::Mailbox;
use lettre::message::header::ContentType;
use lettre::transport::smtp::AsyncSmtpTransport;
use lettre::{AsyncTransport, Message, Tokio1Executor};
use mttx_domain::Email;

/// Anything that can go wrong sending a sign-in code.
#[derive(Debug)]
pub struct MailError(String);

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MailError {}

/// Delivers sign-in codes.
#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send_code(&self, to: &Email, code: &str) -> Result<(), MailError>;
}

/// Writes sign-in codes to the server log.
#[derive(Debug, Default)]
pub struct LogMailer;

#[async_trait]
impl Mailer for LogMailer {
    async fn send_code(&self, to: &Email, code: &str) -> Result<(), MailError> {
        println!("[mail] sign-in code for {to}: {code}");
        Ok(())
    }
}

/// Sends sign-in codes over SMTP.
#[derive(Clone)]
pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send_code(&self, to: &Email, code: &str) -> Result<(), MailError> {
        let to: Mailbox = to
            .as_str()
            .parse()
            .map_err(|error| MailError(format!("invalid recipient '{to}': {error}")))?;
        let message = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject("Your Mattrax sign-in code")
            .header(ContentType::TEXT_PLAIN)
            .body(format!(
                "Your Mattrax sign-in code is {code}.\n\nIt expires in 10 minutes. If you did not try to sign in you can ignore this email.\n"
            ))
            .map_err(|error| MailError(format!("could not build email: {error}")))?;
        self.transport
            .send(message)
            .await
            .map_err(|error| MailError(format!("could not send email: {error}")))?;
        Ok(())
    }
}

/// Build the mailer from `MATTRAX_SMTP_URL` and `MATTRAX_EMAIL_FROM`.
///
/// `MATTRAX_SMTP_URL=log:` logs codes. Returns `None` when email login is disabled.
pub fn from_env() -> Result<Option<Arc<dyn Mailer>>, MailError> {
    let url = std::env::var("MATTRAX_SMTP_URL").ok();
    let Some(url) = url
        .map(|value| value.trim().to_owned())
        .filter(|v| !v.is_empty())
    else {
        return Ok(None);
    };
    if url == "log:" || url == "log" {
        return Ok(Some(Arc::new(LogMailer)));
    }

    let from = std::env::var("MATTRAX_EMAIL_FROM")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            MailError("MATTRAX_EMAIL_FROM must be set when MATTRAX_SMTP_URL is set".to_owned())
        })?;
    let from: Mailbox = from
        .parse()
        .map_err(|error| MailError(format!("invalid MATTRAX_EMAIL_FROM: {error}")))?;

    let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(&url)
        .map_err(|error| MailError(format!("invalid MATTRAX_SMTP_URL: {error}")))?
        .build();

    Ok(Some(Arc::new(SmtpMailer { transport, from })))
}
