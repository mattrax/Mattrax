//! Device sign-in (RFC 8628) to a server or to the Mattrax account: the
//! terminal shows a code and a link, the person confirms it in a browser, and
//! the terminal polls until it is granted. A server session is bound to a new
//! DPoP key, which never leaves this machine.

use std::convert::Infallible;
use std::time::Duration;

use mttx_api::{DeviceAuthorizationRequest, PostOAuthTokenError};
use mttx_config_schema::ProviderIdentity;
use mttx_domain::TenantId;
use mttx_machine::{Cx, run as run_machine};

use crate::auth::{Stored, store_account, store_sign_in};
use crate::error::{CallError, Error};
use crate::host::context::Context;
use crate::host::credentials::{StoredAccount, StoredCredential};
use crate::host::dpop::{DpopKey, KeyStore, create_key};
use crate::machines::{
    AccountFlow, AccountSave, Authorization, Flow, GoneReason, Handoff, Poll, ServerFlow,
    ServerGrant, SignIn, SignInEffect, SignInEvent,
};
use crate::remote::client::Client;
use crate::remote::services::Services;

/// What a sign-in tells the person running it.
pub enum Notice<'a> {
    /// The code and link to confirm, before the first poll.
    Handoff(&'a Handoff),
    /// A hardware key was asked for, and a software key made instead.
    SoftwareKey { reason: &'a str },
}

/// The calls one sign-in makes to its remote, and where it saves.
pub(crate) trait Remote<F: Flow> {
    fn create_key(
        &self,
        context: &Context,
        notify: &mut dyn FnMut(Notice<'_>),
    ) -> Result<F::Key, String>;
    async fn authorize(&self, start: &F::Start) -> Result<Authorization, String>;
    async fn poll(&self, device_code: &str, key: &F::Key) -> Result<F::Grant, Poll>;
    async fn identify(&self, pending: &F::Pending) -> Result<Option<String>, String>;
    async fn save(&self, context: &Context, save: F::Save) -> Result<F::Saved, Error>;
}

pub(crate) struct ServerRemote {
    pub(crate) client: Box<Client>,
    pub(crate) keys: KeyStore,
}

impl Remote<ServerFlow> for ServerRemote {
    fn create_key(
        &self,
        context: &Context,
        notify: &mut dyn FnMut(Notice<'_>),
    ) -> Result<DpopKey, String> {
        let made = create_key(self.keys, &*context.entropy)?;
        if let Some(reason) = &made.hardware_unavailable {
            notify(Notice::SoftwareKey { reason });
        }
        Ok(made.key)
    }

    async fn authorize(&self, tenant: &Option<TenantId>) -> Result<Authorization, String> {
        self.client
            .device_authorization(DeviceAuthorizationRequest {
                tenant: tenant.clone(),
            })
            .await
            .map(|authorization| Authorization {
                device_code: authorization.device_code,
                handoff: Handoff {
                    user_code: authorization.user_code,
                    verification_uri_complete: authorization.verification_uri_complete,
                },
                expires_in: authorization.expires_in,
                interval: authorization.interval,
            })
            .map_err(|error| error.to_string())
    }

    async fn poll(&self, device_code: &str, key: &DpopKey) -> Result<ServerGrant, Poll> {
        let grant =
            self.client
                .device_token(key, device_code)
                .await
                .map_err(|error| match error {
                    CallError::Api(failure) => {
                        let text = failure.to_string();
                        match failure.error {
                            PostOAuthTokenError::AuthorizationPending => Poll::Pending,
                            PostOAuthTokenError::AccessDenied
                            | PostOAuthTokenError::InvalidGrant => Poll::Denied,
                            PostOAuthTokenError::ExpiredToken => Poll::Expired,
                            PostOAuthTokenError::ServerError
                            | PostOAuthTokenError::Unrecognised => Poll::Failed(text),
                        }
                    }
                    CallError::Other(error) => Poll::Failed(error.to_string()),
                })?;
        let identity = grant.actor.provider.parse().map_err(Poll::Failed)?;
        Ok(ServerGrant {
            token: grant.access_token,
            identity,
            email: grant.actor.email.map(|email| email.to_string()),
            subject: grant.actor.subject,
        })
    }

    async fn identify(&self, pending: &Infallible) -> Result<Option<String>, String> {
        match *pending {}
    }

    async fn save(
        &self,
        context: &Context,
        (identity, credential): (ProviderIdentity, StoredCredential),
    ) -> Result<(StoredCredential, Stored), Error> {
        let stored =
            store_sign_in(context, self.client.server(), identity, credential.clone()).await?;
        Ok((credential, stored))
    }
}

pub(crate) struct AccountRemote {
    pub(crate) services: Services,
}

impl Remote<AccountFlow> for AccountRemote {
    fn create_key(&self, _: &Context, _: &mut dyn FnMut(Notice<'_>)) -> Result<(), String> {
        Ok(())
    }

    async fn authorize(&self, _: &()) -> Result<Authorization, String> {
        self.services
            .device_code()
            .await
            .map_err(|error| error.to_string())
    }

    async fn poll(&self, device_code: &str, _: &()) -> Result<String, Poll> {
        self.services.device_token(device_code).await
    }

    async fn identify(&self, token: &String) -> Result<Option<String>, String> {
        self.services
            .account_email(token)
            .await
            .map_err(|error| error.to_string())
    }

    async fn save(&self, context: &Context, save: AccountSave) -> Result<StoredAccount, Error> {
        let account = StoredAccount {
            services_url: self.services.url().to_owned(),
            token: save.token,
            email: save.email,
        };
        store_account(context, account.clone())?;
        Ok(account)
    }
}

pub(crate) async fn sign_in_to<F: Flow, R: Remote<F>>(
    context: &Context,
    remote: R,
    start: F::Start,
    mut notify: impl FnMut(Notice<'_>),
) -> Result<F::Saved, Error> {
    let mut announced = false;
    let mut state = None;
    let mut event = SignInEvent::Begin(start);
    loop {
        let cx = Cx {
            now: context.clock.now().to_offset_date_time(),
            entropy: context,
        };
        let (_, next) = run_machine::<SignIn<F>>(state.as_ref(), event, &cx)
            .map_err(|error| Error::Other(error.to_string()))?
            .into_parts();
        state = next.state;
        let mut next_event = None;
        for effect in next.effects {
            next_event = match effect {
                SignInEffect::CreateKey => Some(SignInEvent::KeyCreated(
                    remote.create_key(context, &mut notify),
                )),
                SignInEffect::RequestAuthorization { start } => {
                    Some(SignInEvent::Authorized(remote.authorize(&start).await))
                }
                SignInEffect::Announce(handoff) => {
                    if !announced {
                        announced = true;
                        notify(Notice::Handoff(&handoff));
                    }
                    next_event
                }
                SignInEffect::PollToken { device_code, key } => {
                    Some(SignInEvent::Polled(remote.poll(&device_code, &key).await))
                }
                SignInEffect::Sleep(duration) => {
                    let duration = Duration::try_from(duration)
                        .map_err(|error| Error::Other(format!("invalid sleep: {error}")))?;
                    tokio::time::sleep(duration).await;
                    Some(SignInEvent::Due)
                }
                SignInEffect::Identify { pending } => {
                    Some(SignInEvent::Identified(remote.identify(&pending).await))
                }
                SignInEffect::Save(save) => Some(SignInEvent::Saved(
                    remote
                        .save(context, save)
                        .await
                        .map_err(|error| error.to_string()),
                )),
                SignInEffect::Finish(saved) => return Ok(saved),
                SignInEffect::Abort(reason) => {
                    return Err(Error::Other(match reason {
                        GoneReason::Denied => {
                            "the sign-in was denied on the handoff page".to_owned()
                        }
                        GoneReason::Expired | GoneReason::TimedOut => "the sign-in request expired before it was confirmed; run `mttx auth login` again".to_owned(),
                    }));
                }
            };
        }
        event =
            next_event.ok_or_else(|| Error::Other("the sign-in ended unexpectedly".to_owned()))?;
    }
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
    let remote = ServerRemote {
        client: Box::new(Client::new(server, context.clone())),
        keys,
    };
    sign_in_to::<ServerFlow, _>(context, remote, tenant.cloned(), notify).await
}

/// Signs in to `server` with a software key. `announce` receives the code and
/// link before the first poll. The session is stored.
pub async fn sign_in(
    context: &Context,
    server: &str,
    tenant: Option<&TenantId>,
    announce: impl FnOnce(&Handoff),
) -> Result<StoredCredential, Error> {
    let mut announce = Some(announce);
    sign_in_stored(context, server, tenant, KeyStore::Software, |notice| {
        if let Notice::Handoff(handoff) = notice
            && let Some(announce) = announce.take()
        {
            announce(handoff);
        }
    })
    .await
    .map(|(credential, _)| credential)
}
