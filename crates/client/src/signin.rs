//! Device sign-in: the terminal shows a code and a link, the person approves it
//! in a browser, and the terminal polls until the session is granted. The
//! session is bound to a new DPoP key, which never leaves this machine.

use std::time::Duration;

use mttx_api::DeviceAuthorization;
use mttx_domain::TenantId;
use mttx_machine::{Cx, run};

use crate::auth::{Stored, store_sign_in};
use crate::client::Client;
use crate::context::Context;
use crate::credentials::StoredCredential;
use crate::error::Error;
use crate::machines::{GoneReason, SignIn, SignInEffect, SignInEvent, SignInState};

/// What running one sign-in effect produced.
pub enum Performed {
    /// The event to feed back into the machine.
    Event(SignInEvent),
    /// The code and link to show the person. Nothing is fed back.
    Announce {
        user_code: String,
        approve_url: String,
    },
    /// The session was stored. Feed back `SignInEvent::Saved(Ok(()))`.
    Saved {
        credential: StoredCredential,
        stored: Stored,
    },
}

/// Runs one sign-in effect against `server`.
pub async fn perform(
    context: &Context,
    server: &str,
    effect: SignInEffect,
) -> Result<Performed, Error> {
    let client = Client::with_credential(server, context.clone(), None);
    let event = match effect {
        SignInEffect::RequestAuthorization { tenant } => {
            SignInEvent::Authorized(client.device_authorization(tenant.as_ref()).await)
        }
        SignInEffect::OpenBrowser {
            user_code,
            approve_url,
        } => {
            return Ok(Performed::Announce {
                user_code,
                approve_url,
            });
        }
        SignInEffect::PollToken { device_code, key } => {
            SignInEvent::Polled(client.device_token_typed(&key, &device_code).await)
        }
        SignInEffect::Sleep(duration) => {
            let duration = Duration::try_from(duration)
                .map_err(|error| Error::Other(format!("invalid sleep: {error}")))?;
            tokio::time::sleep(duration).await;
            SignInEvent::Due
        }
        SignInEffect::CheckSession { token, key } => {
            SignInEvent::Session(client.session_with_key_typed(&token, &key).await)
        }
        SignInEffect::SaveCredential(credential) => {
            return Ok(
                match store_sign_in(context, client.server(), credential.clone()).await {
                    Ok(stored) => Performed::Saved { credential, stored },
                    Err(error) => Performed::Event(SignInEvent::Saved(Err(error.to_string()))),
                },
            );
        }
        SignInEffect::Abort(reason) => {
            return Err(Error::Other(match reason {
                GoneReason::Denied => "the sign-in was denied on the approval page".to_owned(),
                GoneReason::Expired | GoneReason::TimedOut => "the sign-in request expired before it was approved; run `mttx auth login` again".to_owned(),
            }));
        }
    };
    Ok(Performed::Event(event))
}

/// Signs in to `server` and stores the session, returning the credential and
/// what saving it did to the session it replaced. `announce` receives the code
/// and link before the first poll.
pub async fn sign_in_stored(
    context: &Context,
    server: &str,
    tenant: Option<&TenantId>,
    announce: impl FnOnce(&DeviceAuthorization),
) -> Result<(StoredCredential, Stored), Error> {
    let mut announce = Some(announce);
    let mut state: Option<SignInState> = None;
    let mut event = SignInEvent::Begin {
        tenant: tenant.cloned(),
    };
    let mut saved: Option<(StoredCredential, Stored)> = None;
    loop {
        let cx = Cx {
            now: context.clock.now().to_offset_date_time(),
            entropy: context,
        };
        let transition = run::<SignIn>(state.as_ref(), event, &cx)
            .map_err(|error| Error::Other(error.to_string()))?;
        let (_, next) = transition.into_parts();
        state = next.state;
        let mut next_event = None;
        for effect in next.effects {
            match perform(context, server, effect).await? {
                Performed::Event(event) => next_event = Some(event),
                Performed::Announce {
                    user_code,
                    approve_url,
                } => {
                    if let Some(callback) = announce.take() {
                        callback(&DeviceAuthorization {
                            device_code: String::new(),
                            user_code,
                            verification_uri_complete: approve_url,
                            expires_in: 0,
                            interval: 1,
                        });
                    }
                }
                Performed::Saved { credential, stored } => {
                    saved = Some((credential, stored));
                    next_event = Some(SignInEvent::Saved(Ok(())));
                }
            }
        }
        if let Some(next_event) = next_event {
            event = next_event;
        } else if matches!(state, Some(SignInState::Saved)) {
            break;
        } else {
            return Err(Error::Other("the sign-in ended unexpectedly".to_owned()));
        }
    }
    saved.ok_or_else(|| Error::Other("the sign-in saved no credential".to_owned()))
}
/// Signs in to `server`, through the tenant's sign-in options when `tenant` is
/// given. `announce` receives the code and link before the first poll, so the
/// caller can show them and open the browser. The session is stored.
pub async fn sign_in(
    context: &Context,
    server: &str,
    tenant: Option<&TenantId>,
    announce: impl FnOnce(&DeviceAuthorization),
) -> Result<StoredCredential, Error> {
    sign_in_stored(context, server, tenant, announce)
        .await
        .map(|(credential, _)| credential)
}
