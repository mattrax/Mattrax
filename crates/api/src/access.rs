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

/// A permission an API endpoint or OAuth client may require.
///
/// Scopes are `group:action` names. The same name is the OAuth scope and the
/// permission checked against the account's role.
pub trait Scope: 'static {
    /// The scope name, e.g. `deployments:read`.
    const NAME: &'static str;
    /// Human-readable description shown on the consent screen.
    const DESCRIPTION: &'static str;
}

/// One scope in [`ALL_SCOPES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopeDef {
    pub name: &'static str,
    pub description: &'static str,
}

macro_rules! define_scopes {
    ($($ty:ident => $name:literal, $description:literal;)+) => {
        $(
            /// An OAuth scope.
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub struct $ty;
            impl Scope for $ty {
                const NAME: &'static str = $name;
                const DESCRIPTION: &'static str = $description;
            }
        )+

        /// Every scope Mattrax defines, including `offline_access`.
        pub const ALL_SCOPES: &[ScopeDef] = &[
            $(
                ScopeDef {
                    name: $name,
                    description: $description,
                },
            )+
        ];

        /// Every scope, as `(name, description)` pairs for OpenAPI.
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
    FilesRead => "files:read", "Download files";
    FilesWrite => "files:write", "Upload files";
    DevicesRead => "devices:read", "View managed devices";
    DevicesManage => "devices:manage", "Manage and unenroll devices";
    EnrollmentsCreate => "enrollments:create", "Create device enrollment tokens";
    OfflineAccess => "offline_access", "Refresh access tokens without signing in again";
}

/// Look up a scope by name.
pub fn scope_def(name: &str) -> Option<&'static ScopeDef> {
    ALL_SCOPES.iter().find(|scope| scope.name == name)
}

/// The marker naming Mattrax's OAuth security scheme in OpenAPI.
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

/// The signed-in account calling an account-scoped endpoint.
#[derive(Clone, Debug)]
pub struct AccountCaller<S: Scope> {
    email: Email,
    token: TokenInfo,
    session: Option<SessionId>,
    _scope: PhantomData<fn() -> S>,
}

impl<S: Scope> AccountCaller<S> {
    /// Construct a caller from a verified token. Only auth guards call this.
    #[doc(hidden)]
    pub fn __from_auth(email: Email, token: TokenInfo, session: Option<SessionId>) -> Self {
        Self {
            email,
            token,
            session,
            _scope: PhantomData,
        }
    }

    /// The account's email address.
    pub fn email(&self) -> &Email {
        &self.email
    }

    /// The access token used for this request.
    pub fn token(&self) -> &TokenInfo {
        &self.token
    }

    /// The session that issued the token, if any.
    pub fn session(&self) -> Option<&SessionId> {
        self.session.as_ref()
    }
}

/// Who is calling a tenant-scoped endpoint.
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
    /// Construct an account caller. Only auth guards call this.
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

    /// Construct a GitHub Actions caller. Only auth guards call this.
    #[doc(hidden)]
    pub fn __from_github(actor: Actor) -> Self {
        Self {
            inner: TenantCallerKind::Github(actor),
            _scope: PhantomData,
        }
    }

    /// The actor recorded on deployments and other changes.
    pub fn actor(&self) -> Actor {
        match &self.inner {
            TenantCallerKind::Account { email, .. } => Actor::Account {
                email: email.clone(),
            },
            TenantCallerKind::Github(actor) => actor.clone(),
        }
    }

    /// The account's email, when an account made the call.
    pub fn account_email(&self) -> Option<&Email> {
        match &self.inner {
            TenantCallerKind::Account { email, .. } => Some(email),
            TenantCallerKind::Github(_) => None,
        }
    }

    /// Whether an account made the call.
    pub fn is_account(&self) -> bool {
        matches!(self.inner, TenantCallerKind::Account { .. })
    }

    /// The token metadata, when an account made the call.
    pub fn token(&self) -> Option<&TokenInfo> {
        match &self.inner {
            TenantCallerKind::Account { token, .. } => Some(token),
            TenantCallerKind::Github(_) => None,
        }
    }

    /// The session id, when an account made the call.
    pub fn session(&self) -> Option<&SessionId> {
        match &self.inner {
            TenantCallerKind::Account { session, .. } => session.as_ref(),
            TenantCallerKind::Github(_) => None,
        }
    }
}

/// A caller admitted by [`AdminOrScope`]: the server admin token or an
/// account token with the scope.
#[derive(Clone, Debug)]
pub enum AdminOrScopeCaller<S: Scope> {
    /// The server admin token (`MATTRAX_ADMIN_TOKEN`).
    Admin,
    /// A signed-in account token.
    Account(AccountCaller<S>),
}

impl<S: Scope> AdminOrScopeCaller<S> {
    /// Construct the admin caller. Only auth guards call this.
    #[doc(hidden)]
    pub fn __admin() -> Self {
        Self::Admin
    }

    /// Construct an account caller. Only auth guards call this.
    #[doc(hidden)]
    pub fn __account(caller: AccountCaller<S>) -> Self {
        Self::Account(caller)
    }
}

/// No authentication: public protocol, health and signed blob endpoints.
#[derive(Clone, Copy, Debug)]
pub struct Public;
impl Middleware for Public {
    type Provides = ();
    type Requires = ();
    type Errors = ();
    type Security = ();
}

/// A tenant-scoped endpoint requiring scope `S`.
#[derive(Clone, Copy, Debug)]
pub struct TenantScope<S: Scope>(PhantomData<fn() -> S>);
impl<S: Scope> Middleware for TenantScope<S> {
    type Provides = (TenantCaller<S>,);
    type Requires = ();
    type Errors = ();
    type Security = (OAuth2<OAuthScheme>,);
    const SCOPES: &'static [&'static str] = &[S::NAME];
}

/// An account-scoped endpoint requiring scope `S`.
#[derive(Clone, Copy, Debug)]
pub struct AccountScope<S: Scope>(PhantomData<fn() -> S>);
impl<S: Scope> Middleware for AccountScope<S> {
    type Provides = (AccountCaller<S>,);
    type Requires = ();
    type Errors = ();
    type Security = (OAuth2<OAuthScheme>,);
    const SCOPES: &'static [&'static str] = &[S::NAME];
}

/// An endpoint accepting the server admin token or an account token with
/// scope `S`.
#[derive(Clone, Copy, Debug)]
pub struct AdminOrScope<S: Scope>(PhantomData<fn() -> S>);
impl<S: Scope> Middleware for AdminOrScope<S> {
    type Provides = (AdminOrScopeCaller<S>,);
    type Requires = ();
    type Errors = ();
    type Security = (OAuth2<OAuthScheme>,);
    const SCOPES: &'static [&'static str] = &[S::NAME];
}

/// The Mattrax `/api/v1` API: every endpoint must declare exactly one of
/// [`Public`], [`TenantScope`], [`AccountScope`] or [`AdminOrScope`].
#[derive(Debug)]
pub struct V1;
impl ApiDef for V1 {
    type Middleware = ();
    type Policy = AccessPolicy;
}

/// The [`V1`] access policy, enforced by Ruse when a handler is attached.
#[derive(Debug)]
pub struct AccessPolicy;
impl ruse::Admits<Cons<Public, Nil>> for AccessPolicy {}
impl<S: Scope> ruse::Admits<Cons<TenantScope<S>, Nil>> for AccessPolicy {}
impl<S: Scope> ruse::Admits<Cons<AccountScope<S>, Nil>> for AccessPolicy {}
impl<S: Scope> ruse::Admits<Cons<AdminOrScope<S>, Nil>> for AccessPolicy {}
