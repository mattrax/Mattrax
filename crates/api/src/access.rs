//! OAuth scopes, per-endpoint access declarations and typed callers.
//!
//! Every `/api/v1` endpoint names exactly one access middleware in its type:
//! [`TenantScope`], [`AccountScope`], [`AdminOrScope`] or [`Public`]. The
//! [`V1`] API's policy makes the compiler reject an endpoint without one.

use std::marker::PhantomData;

use mttx_domain::{Actor, Email, SessionId, TokenInfo};
use ruse::middleware::list::{Cons, Nil};
use ruse::security::{Name, OAuth2, OAuth2Name, OAuthFlow, OAuthFlows};
use ruse::{ApiDef, Middleware};

pub trait Scope: 'static {
    const NAME: &'static str;
    const DESCRIPTION: &'static str;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopeDef {
    pub name: &'static str,
    pub description: &'static str,
}

macro_rules! define_scopes {
    ($($ty:ident => $name:literal, $description:literal;)+) => {
        $(
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub struct $ty;
            impl Scope for $ty {
                const NAME: &'static str = $name;
                const DESCRIPTION: &'static str = $description;
            }
        )+

        pub const ALL_SCOPES: &[ScopeDef] = &[
            $(
                ScopeDef {
                    name: $name,
                    description: $description,
                },
            )+
        ];

        pub const OAUTH_FLOW_SCOPES: &[(&str, &str)] = &[
            $(
                ($name, $description),
            )+
        ];
    };
}

define_scopes! {
    AccountRead => "account:read", "Read your account information";
    TenantsRead => "tenants:read", "View tenants";
    TenantsWrite => "tenants:write", "Create, restore and delete tenants";
    DeploymentsRead => "deployments:read", "View deployments and their configuration";
    DeploymentsWrite => "deployments:write", "Create deployments";
    DeploymentsApprove => "deployments:approve", "Approve deployments";
    DeploymentsPromote => "deployments:promote", "Promote deployments to devices";
    SecretsRead => "secrets:read", "List secrets";
    SecretsWrite => "secrets:write", "Create and delete secrets";
    DevicesRead => "devices:read", "View managed devices";
    DevicesManage => "devices:manage", "Manage and unenroll devices";
    EnrollmentsCreate => "enrollments:create", "Create device enrollment tokens";
    OfflineAccess => "offline_access", "Refresh access tokens without signing in again";
}

pub fn scope_def(name: &str) -> Option<&'static ScopeDef> {
    ALL_SCOPES.iter().find(|scope| scope.name == name)
}

/// Normalize the scopes stored on an existing grant.
///
/// Scopes that were folded into another scope are mapped to their
/// replacement, and names that are no longer defined are ignored so old
/// grants keep working.
pub fn normalize_granted_scopes(scopes: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut normalized = Vec::new();
    for scope in scopes {
        let mapped = match scope.as_str() {
            "files:read" => DeploymentsRead::NAME,
            "files:write" => DeploymentsWrite::NAME,
            other if scope_def(other).is_some() => other,
            _ => continue,
        };
        if !normalized
            .iter()
            .any(|existing: &String| existing.as_str() == mapped)
        {
            normalized.push(mapped.to_owned());
        }
    }
    normalized
}

pub fn all_scope_names() -> String {
    ALL_SCOPES
        .iter()
        .map(|scope| scope.name)
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Copy, Debug)]
pub struct OAuthScheme;
impl Name for OAuthScheme {
    const NAME: &'static str = "oauth";
    const DESCRIPTION: Option<&'static str> = Some("OAuth 2.0 bearer access token");
}
impl OAuth2Name for OAuthScheme {
    const FLOWS: OAuthFlows = OAuthFlows::authorization_code(
        OAuthFlow::authorization_code("/oauth/authorize", "/oauth/token")
            .refresh_url("/oauth/token")
            .scopes(OAUTH_FLOW_SCOPES),
    );
}

#[derive(Clone, Debug)]
pub struct AccountCaller<S: Scope> {
    email: Email,
    token: TokenInfo,
    session: Option<SessionId>,
    _scope: PhantomData<fn() -> S>,
}

impl<S: Scope> AccountCaller<S> {
    #[doc(hidden)]
    pub fn __from_auth(email: Email, token: TokenInfo, session: Option<SessionId>) -> Self {
        Self {
            email,
            token,
            session,
            _scope: PhantomData,
        }
    }

    pub fn email(&self) -> &Email {
        &self.email
    }

    pub fn token(&self) -> &TokenInfo {
        &self.token
    }

    pub fn session(&self) -> Option<&SessionId> {
        self.session.as_ref()
    }
}

#[derive(Clone, Debug)]
pub struct TenantCaller<S: Scope> {
    inner: TenantCallerKind,
    _scope: PhantomData<fn() -> S>,
}

#[derive(Clone, Debug)]
enum TenantCallerKind {
    Account {
        email: Email,
        token: TokenInfo,
        session: Option<SessionId>,
    },
    Github(Actor),
}

impl<S: Scope> TenantCaller<S> {
    #[doc(hidden)]
    pub fn __from_account(email: Email, token: TokenInfo, session: Option<SessionId>) -> Self {
        Self {
            inner: TenantCallerKind::Account {
                email,
                token,
                session,
            },
            _scope: PhantomData,
        }
    }

    #[doc(hidden)]
    pub fn __from_github(actor: Actor) -> Self {
        Self {
            inner: TenantCallerKind::Github(actor),
            _scope: PhantomData,
        }
    }

    pub fn actor(&self) -> Actor {
        match &self.inner {
            TenantCallerKind::Account { email, .. } => Actor::Account {
                email: email.clone(),
            },
            TenantCallerKind::Github(actor) => actor.clone(),
        }
    }

    pub fn account_email(&self) -> Option<&Email> {
        match &self.inner {
            TenantCallerKind::Account { email, .. } => Some(email),
            TenantCallerKind::Github(_) => None,
        }
    }

    pub fn is_account(&self) -> bool {
        matches!(self.inner, TenantCallerKind::Account { .. })
    }

    pub fn token(&self) -> Option<&TokenInfo> {
        match &self.inner {
            TenantCallerKind::Account { token, .. } => Some(token),
            TenantCallerKind::Github(_) => None,
        }
    }

    pub fn session(&self) -> Option<&SessionId> {
        match &self.inner {
            TenantCallerKind::Account { session, .. } => session.as_ref(),
            TenantCallerKind::Github(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum AdminOrScopeCaller<S: Scope> {
    Admin,
    Account(AccountCaller<S>),
}

impl<S: Scope> AdminOrScopeCaller<S> {
    #[doc(hidden)]
    pub fn __admin() -> Self {
        Self::Admin
    }

    #[doc(hidden)]
    pub fn __account(caller: AccountCaller<S>) -> Self {
        Self::Account(caller)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Public;
impl Middleware for Public {
    type Provides = ();
    type Requires = ();
    type Errors = ();
    type Security = ();
}

#[derive(Clone, Copy, Debug)]
pub struct TenantScope<S: Scope>(PhantomData<fn() -> S>);
impl<S: Scope> Middleware for TenantScope<S> {
    type Provides = (TenantCaller<S>,);
    type Requires = ();
    type Errors = ();
    type Security = (OAuth2<OAuthScheme>,);
    const SCOPES: &'static [&'static str] = &[S::NAME];
}

#[derive(Clone, Copy, Debug)]
pub struct AccountScope<S: Scope>(PhantomData<fn() -> S>);
impl<S: Scope> Middleware for AccountScope<S> {
    type Provides = (AccountCaller<S>,);
    type Requires = ();
    type Errors = ();
    type Security = (OAuth2<OAuthScheme>,);
    const SCOPES: &'static [&'static str] = &[S::NAME];
}

#[derive(Clone, Copy, Debug)]
pub struct AdminOrScope<S: Scope>(PhantomData<fn() -> S>);
impl<S: Scope> Middleware for AdminOrScope<S> {
    type Provides = (AdminOrScopeCaller<S>,);
    type Requires = ();
    type Errors = ();
    type Security = (OAuth2<OAuthScheme>,);
    const SCOPES: &'static [&'static str] = &[S::NAME];
}

#[derive(Debug)]
pub struct V1;
impl ApiDef for V1 {
    type Middleware = ();
    type Policy = AccessPolicy;
}

#[derive(Debug)]
pub struct AccessPolicy;
impl ruse::Admits<Cons<Public, Nil>> for AccessPolicy {}
impl<S: Scope> ruse::Admits<Cons<TenantScope<S>, Nil>> for AccessPolicy {}
impl<S: Scope> ruse::Admits<Cons<AccountScope<S>, Nil>> for AccessPolicy {}
impl<S: Scope> ruse::Admits<Cons<AdminOrScope<S>, Nil>> for AccessPolicy {}
