//! Device sign-in (RFC 8628) to a server or to the Mattrax account: the
//! terminal shows a code and a link, the person approves it in a browser, and
//! the terminal polls until it is granted. A server session is bound to a new
//! DPoP key, which never leaves this machine.

use std::time::Duration;

use mttx_api::PostOAuthTokenError;
use mttx_domain::TenantId;
use mttx_machine::{Cx, run as run_machine};

use crate::auth::{Stored, store_account, store_sign_in};
use crate::client::Client;
use crate::context::Context;
use crate::credentials::{StoredAccount, StoredCredential};
use crate::dpop::{KeyStore, create_key};
use crate::error::{CallError, Error};
use crate::machines::{
    Approval, Authorization, GoneReason, Identity, Poll, Save, SignIn, SignInEffect, SignInEvent,
    SignInState, Target,
};
use crate::services::Services;

/// What a sign-in tells the person running it.
pub enum Notice<'a> {
    /// The code and link to approve, before the first poll.
    Approve(&'a Approval),
    /// A hardware key was asked for, and a software key made instead.
    SoftwareKey { reason: &'a str },
}

pub(crate) enum Signed {
    Session(StoredCredential, Stored),
    Account(StoredAccount),
}

pub(crate) enum Remote {
    Server {
        client: Box<Client>,
        keys: KeyStore,
        tenant: Option<TenantId>,
    },
    Account(Services),
}

impl Remote {
    async fn authorize(&self, tenant: Option<&TenantId>) -> Result<Authorization, String> {
        match self {
            Self::Server { client, .. } => client
                .device_authorization(tenant)
                .await
                .map(|authorization| Authorization {
                    device_code: authorization.device_code,
                    approval: Approval {
                        user_code: authorization.user_code,
                        verification_uri_complete: authorization.verification_uri_complete,
                    },
                    expires_in: authorization.expires_in,
                    interval: authorization.interval,
                })
                .map_err(|error| error.to_string()),
            Self::Account(services) => services.device_code().await.map_err(|e| e.to_string()),
        }
    }

    async fn poll(&self, device_code: &str, key: Option<&crate::DpopKey>) -> Result<String, Poll> {
        match (self, key) {
            (Self::Server { client, .. }, Some(key)) => client
                .device_token_typed(key, device_code)
                .await
                .map(|grant| grant.access_token)
                .map_err(|error| match error {
                    CallError::Api(failure) => match failure.error {
                        PostOAuthTokenError::AuthorizationPending => Poll::Pending,
                        PostOAuthTokenError::AccessDenied | PostOAuthTokenError::InvalidGrant => {
                            Poll::Denied
                        }
                        PostOAuthTokenError::ExpiredToken => Poll::Expired,
                        PostOAuthTokenError::ServerError | PostOAuthTokenError::Unrecognised => {
                            Poll::Failed(failure.into_error().to_string())
                        }
                    },
                    CallError::Other(error) => Poll::Failed(error.to_string()),
                }),
            (Self::Account(services), None) => services.device_token(device_code).await,
            _ => Err(Poll::Failed("the sign-in has no key".to_owned())),
        }
    }

    async fn identify(
        &self,
        token: &str,
        key: Option<&crate::DpopKey>,
    ) -> Result<Identity, String> {
        match (self, key) {
            (Self::Server { client, .. }, Some(key)) => client
                .session_with_key(token, key)
                .await
                .map(Identity::Session)
                .map_err(|error| error.to_string()),
            (Self::Account(services), None) => services
                .account_email(token)
                .await
                .map(|email| Identity::Account { email })
                .map_err(|error| error.to_string()),
            _ => Err("the sign-in has no key".to_owned()),
        }
    }
}

pub(crate) async fn sign_in_to(
    context: &Context,
    remote: Remote,
    mut notify: impl FnMut(Notice<'_>),
) -> Result<Signed, Error> {
    let target = match &remote {
        Remote::Server { tenant, .. } => Target::Server {
            tenant: tenant.clone(),
        },
        Remote::Account(_) => Target::Account,
    };
    let mut announced = false;
    let mut state: Option<SignInState> = None;
    let mut event = SignInEvent::Begin(target);
    let mut signed = None;
    loop {
        let cx = Cx {
            now: context.clock.now().to_offset_date_time(),
            entropy: context,
        };
        let (_, next) = run_machine::<SignIn>(state.as_ref(), event, &cx)
            .map_err(|error| Error::Other(error.to_string()))?
            .into_parts();
        state = next.state;
        let mut next_event = None;
        for effect in next.effects {
            next_event = match effect {
                SignInEffect::CreateKey => {
                    let Remote::Server { keys, .. } = &remote else {
                        return Err(Error::Other("the account needs no key".to_owned()));
                    };
                    Some(SignInEvent::KeyCreated(
                        create_key(*keys, &*context.entropy).map(|made| {
                            if let Some(reason) = &made.hardware_unavailable {
                                notify(Notice::SoftwareKey { reason });
                            }
                            made.key
                        }),
                    ))
                }
                SignInEffect::RequestAuthorization { tenant } => Some(SignInEvent::Authorized(
                    remote.authorize(tenant.as_ref()).await,
                )),
                SignInEffect::Announce(approval) => {
                    if !announced {
                        announced = true;
                        notify(Notice::Approve(&approval));
                    }
                    next_event
                }
                SignInEffect::PollToken { device_code, key } => Some(SignInEvent::Polled(
                    remote.poll(&device_code, key.as_ref()).await,
                )),
                SignInEffect::Sleep(duration) => {
                    let duration = Duration::try_from(duration)
                        .map_err(|error| Error::Other(format!("invalid sleep: {error}")))?;
                    tokio::time::sleep(duration).await;
                    Some(SignInEvent::Due)
                }
                SignInEffect::Identify { token, key } => Some(SignInEvent::Identified(
                    remote.identify(&token, key.as_ref()).await,
                )),
                SignInEffect::Save(save) => {
                    let stored = match (save, &remote) {
                        (Save::Session(credential), Remote::Server { client, .. }) => {
                            store_sign_in(context, client.server(), credential.clone())
                                .await
                                .map(|stored| Signed::Session(credential, stored))
                        }
                        (Save::Account { token, email }, Remote::Account(services)) => {
                            let account = StoredAccount {
                                services_url: services.url().to_owned(),
                                token,
                                email,
                            };
                            store_account(context, account.clone())
                                .map(|_| Signed::Account(account))
                        }
                        _ => Err(Error::Other(
                            "the sign-in saved for another target".to_owned(),
                        )),
                    };
                    let result = stored.map(|stored| signed = Some(stored));
                    Some(SignInEvent::Saved(
                        result.map_err(|error| error.to_string()),
                    ))
                }
                SignInEffect::Abort(reason) => {
                    return Err(Error::Other(match reason {
                        GoneReason::Denied => "the sign-in was denied on the approval page".to_owned(),
                        GoneReason::Expired | GoneReason::TimedOut => "the sign-in request expired before it was approved; run `mttx auth login` again".to_owned(),
                    }));
                }
            };
        }
        match next_event {
            Some(next) => event = next,
            None if matches!(state, Some(SignInState::Saved)) => break,
            None => return Err(Error::Other("the sign-in ended unexpectedly".to_owned())),
        }
    }
    signed.ok_or_else(|| Error::Other("the sign-in saved nothing".to_owned()))
}

/// Signs in to `server` with a key in `keys`, through the tenant's sign-in
/// options when `tenant` is given, and stores the session.
pub async fn sign_in_stored(
    context: &Context,
    server: &str,
    tenant: Option<&TenantId>,
    keys: KeyStore,
    notify: impl FnMut(Notice<'_>),
) -> Result<(StoredCredential, Stored), Error> {
    let remote = Remote::Server {
        client: Box::new(Client::new(server, context.clone())),
        keys,
        tenant: tenant.cloned(),
    };
    match sign_in_to(context, remote, notify).await? {
        Signed::Session(credential, stored) => Ok((credential, stored)),
        Signed::Account(_) => Err(Error::Other("the sign-in stored an account".to_owned())),
    }
}

/// Signs in to `server` with a software key. `announce` receives the code and
/// link before the first poll. The session is stored.
pub async fn sign_in(
    context: &Context,
    server: &str,
    tenant: Option<&TenantId>,
    announce: impl FnOnce(&Approval),
) -> Result<StoredCredential, Error> {
    let mut announce = Some(announce);
    sign_in_stored(context, server, tenant, KeyStore::Software, |notice| {
        if let Notice::Approve(approval) = notice
            && let Some(announce) = announce.take()
        {
            announce(approval);
        }
    })
    .await
    .map(|(credential, _)| credential)
}
