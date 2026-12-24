//! Signing in to a Mattrax account on Cloud Services: the terminal shows a code
//! and a link, the person approves it on mattrax.app, and the terminal polls
//! until the account's token is granted. Runs the `AccountSignIn` machine.

use std::time::Duration;

use mttx_machine::{Cx, run};

use crate::auth::store_account;
use crate::context::Context;
use crate::credentials::StoredAccount;
use crate::error::Error;
use crate::machines::{
    AccountPoll, AccountSignIn, AccountSignInEffect, AccountSignInEvent, AccountSignInState,
    GoneReason,
};
use crate::services::{AccountPollError, Services};

/// Signs in to the Mattrax account at the context's Cloud Services and stores
/// it in place of any earlier one. `announce` receives the code and the link
/// to approve it at, once.
pub async fn sign_in_account(
    context: &Context,
    mut announce: impl FnMut(&str, &str),
) -> Result<StoredAccount, Error> {
    let services = Services::from_context(context)?;
    let mut state: Option<AccountSignInState> = None;
    let mut event = AccountSignInEvent::Begin;
    let mut saved = None;
    loop {
        let cx = Cx {
            now: context.clock.now().to_offset_date_time(),
            entropy: context,
        };
        let transition = run::<AccountSignIn>(state.as_ref(), event, &cx)
            .map_err(|error| Error::Other(error.to_string()))?;
        let (_, next) = transition.into_parts();
        state = next.state;
        let mut next_event = None;
        for effect in next.effects {
            next_event = match effect {
                AccountSignInEffect::RequestCode => Some(AccountSignInEvent::Authorized(
                    services
                        .device_code()
                        .await
                        .map_err(|error| error.to_string()),
                )),
                AccountSignInEffect::Announce {
                    user_code,
                    approve_url,
                } => {
                    announce(&user_code, &approve_url);
                    next_event
                }
                AccountSignInEffect::PollToken { device_code } => Some(AccountSignInEvent::Polled(
                    services
                        .device_token(&device_code)
                        .await
                        .map_err(|error| match error {
                            AccountPollError::Pending => AccountPoll::Pending,
                            AccountPollError::SlowDown => AccountPoll::SlowDown,
                            AccountPollError::Expired => AccountPoll::Expired,
                            AccountPollError::Denied => AccountPoll::Denied,
                            AccountPollError::Failed(error) => {
                                AccountPoll::Failed(error.to_string())
                            }
                        }),
                )),
                AccountSignInEffect::Sleep(duration) => {
                    let duration = Duration::try_from(duration)
                        .map_err(|error| Error::Other(format!("invalid sleep: {error}")))?;
                    tokio::time::sleep(duration).await;
                    Some(AccountSignInEvent::Due)
                }
                AccountSignInEffect::FetchAccount { token } => Some(AccountSignInEvent::Account(
                    services
                        .account_email(&token)
                        .await
                        .map_err(|error| error.to_string()),
                )),
                AccountSignInEffect::Save { token, email } => {
                    let account = StoredAccount {
                        services_url: services.url().to_owned(),
                        token,
                        email,
                    };
                    let result = store_account(context, account.clone())
                        .map(drop)
                        .map_err(|error| error.to_string());
                    if result.is_ok() {
                        saved = Some(account);
                    }
                    Some(AccountSignInEvent::Saved(result))
                }
                AccountSignInEffect::Abort(reason) => {
                    return Err(Error::Other(match reason {
                        GoneReason::Denied => "the sign-in was denied on the approval page".to_owned(),
                        GoneReason::Expired | GoneReason::TimedOut => "the sign-in request expired before it was approved; run `mttx auth login` again".to_owned(),
                    }));
                }
            };
        }
        match next_event {
            Some(next) => event = next,
            None if matches!(state, Some(AccountSignInState::Saved)) => break,
            None => return Err(Error::Other("the sign-in ended unexpectedly".to_owned())),
        }
    }
    saved.ok_or_else(|| Error::Other("the sign-in saved no account".to_owned()))
}
