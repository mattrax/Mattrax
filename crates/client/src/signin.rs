//! Device sign-in: the terminal shows a code and a link, the person approves it
//! in a browser, and the terminal polls until the session is granted. The
//! session is bound to a new DPoP key, which never leaves this machine.

use std::time::Duration;

use mttx_api::DeviceAuthorization;
use mttx_domain::TenantId;

use crate::client::{Client, DeviceTokenOutcome};
use crate::context::Context;
use crate::credentials::{StoredCredential, StoredKey};
use crate::dpop::DpopKey;
use crate::error::Error;
use crate::wait::{self, Polled};
use mttx_machine::Answer;

/// Signs in to `server`, through the tenant's sign-in options when `tenant` is
/// given. `announce` receives the code and link before the first poll, so the
/// caller can show them and open the browser.
pub async fn sign_in(
    context: &Context,
    server: &str,
    tenant: Option<&TenantId>,
    announce: impl FnOnce(&DeviceAuthorization),
) -> Result<StoredCredential, Error> {
    let key = DpopKey::generate(context.entropy.as_ref()).map_err(Error::Other)?;
    let client = Client::with_credential(server, context.clone(), None);
    let authorization = client.device_authorization(tenant).await?;
    announce(&authorization);

    let deadline = context
        .clock
        .now()
        .add_seconds(i64::try_from(authorization.expires_in).unwrap_or(i64::MAX));
    let interval = Duration::from_secs(authorization.interval.max(1));
    let mut refusal = None;
    let polled = wait::until(context, interval, deadline, async || {
        match client
            .device_token(&key, &authorization.device_code)
            .await?
        {
            DeviceTokenOutcome::Granted(grant) => Ok(Answer::Ready(grant)),
            DeviceTokenOutcome::Pending => Ok(Answer::Pending),
            outcome @ (DeviceTokenOutcome::Denied | DeviceTokenOutcome::Expired) => {
                refusal = Some(outcome);
                Ok(Answer::Refused)
            }
        }
    })
    .await?;

    let grant = match polled {
        Polled::Ready(grant) => grant,
        Polled::Refused => {
            return Err(match refusal {
                Some(DeviceTokenOutcome::Expired) => Error::Other(
                    "the sign-in request expired before it was approved; run `mttx auth login` again"
                        .to_owned(),
                ),
                _ => Error::Other("the sign-in was denied on the approval page".to_owned()),
            });
        }
        Polled::TimedOut => {
            return Err(Error::Other(
                "the sign-in request expired before it was approved; run `mttx auth login` again"
                    .to_owned(),
            ));
        }
    };

    let session = client.session_with_key(&grant.access_token, &key).await?;
    Ok(StoredCredential {
        email: session.email.map(|email| email.to_string()),
        provider: session.provider,
        subject: session.subject,
        token: grant.access_token,
        key: StoredKey::from_key(&key),
    })
}
