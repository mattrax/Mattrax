//! Access declarations: the middleware each endpoint names, and the callers they provide.
//!
//! Every `/api/v1` endpoint names exactly one of [`Public`], [`Session`],
//! [`TenantCreator`], [`TenantAdmin`], [`TenantPermission`] or
//! [`TenantPermissionIncludingDeleted`]. The [`V1`] API's policy makes the
//! compiler reject an endpoint without one.

use std::marker::PhantomData;

use mttx_domain::{Actor, Email, Permission, PermissionSet, SessionId};
use ruse::middleware::list::{Cons, Nil};
use ruse::security::{ApiKey, ApiKeyIn, ApiKeyName, Bearer, Name};
use ruse::{ApiDef, Middleware};

/// A permission as a type, so a route can name it.
pub trait PermissionMarker: 'static {
    const PERMISSION: Permission;
}

macro_rules! define_permissions {
    ($($ty:ident => $variant:ident;)+) => {
        $(
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub struct $ty;

            impl PermissionMarker for $ty {
                const PERMISSION: Permission = Permission::$variant;
            }
        )+

        /// Every permission that has a marker. The catalogue is `mttx_domain::Permission::ALL`.
        pub const MARKED_PERMISSIONS: &[Permission] = &[$(Permission::$variant),+];
    };
}

define_permissions! {
    DeploymentsRead => DeploymentsRead;
    DeploymentsWrite => DeploymentsWrite;
    DeploymentsApprove => DeploymentsApprove;
    SecretsRead => SecretsRead;
    SecretsWrite => SecretsWrite;
    DevicesRead => DevicesRead;
    DevicesManage => DevicesManage;
    DevicesSelfEnroll => DevicesSelfEnroll;
    ApnsRead => ApnsRead;
    ApnsWrite => ApnsWrite;
    TenantsWrite => TenantsWrite;
}

/// The browser's session cookie.
#[derive(Clone, Copy, Debug)]
pub struct SessionCookie;

impl Name for SessionCookie {
    const NAME: &'static str = "sessionCookie";
    const DESCRIPTION: Option<&'static str> = Some("The browser's session cookie, set at sign-in");
}

impl ApiKeyName for SessionCookie {
    const KEY: &'static str = "__Host-mattrax_session";
    const LOCATION: ApiKeyIn = ApiKeyIn::Cookie;
}

/// A DPoP-bound access token: `Authorization: DPoP <token>` plus a `DPoP` proof.
#[derive(Clone, Copy, Debug)]
pub struct DpopToken;

impl Name for DpopToken {
    const NAME: &'static str = "dpopToken";
    const DESCRIPTION: Option<&'static str> = Some(
        "A DPoP-bound token from the device flow: `Authorization: DPoP <token>` with a `DPoP` proof",
    );
}

impl ApiKeyName for DpopToken {
    const KEY: &'static str = "Authorization";
    const LOCATION: ApiKeyIn = ApiKeyIn::Header;
}

/// A bearer OIDC token from a token provider, such as GitHub Actions or AWS.
#[derive(Clone, Copy, Debug)]
pub struct BearerToken;

impl Name for BearerToken {
    const NAME: &'static str = "bearerToken";
    const DESCRIPTION: Option<&'static str> =
        Some("An OIDC token from one of the tenant's token providers");
    const FORMAT: Option<&'static str> = Some("JWT");
}

/// Schemes accepted on server routes that aren't tenant-scoped.
pub type SessionSecurity = (ApiKey<SessionCookie>, ApiKey<DpopToken>);
/// Schemes accepted on tenant-scoped routes.
pub type TenantSecurity = (
    ApiKey<SessionCookie>,
    ApiKey<DpopToken>,
    Bearer<BearerToken>,
);

/// One caller, as the request's credential showed it. Built only by the auth guards.
#[derive(Clone, Debug)]
pub struct Caller {
    actor: Actor,
    session: Option<SessionId>,
    via_server: bool,
}

impl Caller {
    /// A caller from a browser cookie or DPoP session.
    #[doc(hidden)]
    pub fn __from_session(actor: Actor, session: SessionId, via_server: bool) -> Self {
        Self {
            actor,
            session: Some(session),
            via_server,
        }
    }

    /// A caller from a bearer token. Tokens have no session.
    #[doc(hidden)]
    pub fn __from_bearer(actor: Actor) -> Self {
        Self {
            actor,
            session: None,
            via_server: false,
        }
    }

    /// Who is calling: the identity the provider asserted.
    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// The verified email address, if the provider asserted one.
    pub fn email(&self) -> Option<&Email> {
        self.actor.email.as_ref()
    }

    /// The session the request used. Absent for bearer tokens.
    pub fn session(&self) -> Option<&SessionId> {
        self.session.as_ref()
    }

    /// Whether the identity came through the server's sign-in provider.
    pub fn via_server(&self) -> bool {
        self.via_server
    }
}

/// A caller in one tenant, with the permissions its roles grant there.
#[derive(Clone, Debug)]
pub struct TenantCaller {
    caller: Caller,
    permissions: PermissionSet,
}

impl TenantCaller {
    #[doc(hidden)]
    pub fn __new(caller: Caller, permissions: PermissionSet) -> Self {
        Self {
            caller,
            permissions,
        }
    }

    pub fn caller(&self) -> &Caller {
        &self.caller
    }

    pub fn actor(&self) -> &Actor {
        self.caller.actor()
    }

    pub fn email(&self) -> Option<&Email> {
        self.caller.email()
    }

    pub fn session(&self) -> Option<&SessionId> {
        self.caller.session()
    }

    pub fn permissions(&self) -> &PermissionSet {
        &self.permissions
    }

    pub fn has(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }
}

/// Endpoints anyone may call, with or without a credential.
#[derive(Clone, Copy, Debug)]
pub struct Public;

impl Middleware for Public {
    type Provides = ();
    type Requires = ();
    type Errors = ();
    type Security = ();
}

/// Endpoints for a signed-in session (a cookie or a DPoP token).
#[derive(Clone, Copy, Debug)]
pub struct Session;

impl Middleware for Session {
    type Provides = (Caller,);
    type Requires = ();
    type Errors = ();
    type Security = SessionSecurity;
}

/// Creating a tenant: a session that came through the server's provider and matches `MATTRAX_LOGIN_CLAIM`.
#[derive(Clone, Copy, Debug)]
pub struct TenantCreator;

impl Middleware for TenantCreator {
    type Provides = (Caller,);
    type Requires = ();
    type Errors = ();
    type Security = SessionSecurity;
}

/// Any permission in the tenant except `devices:self-enroll` alone.
#[derive(Clone, Copy, Debug)]
pub struct TenantAdmin;

impl Middleware for TenantAdmin {
    type Provides = (TenantCaller,);
    type Requires = ();
    type Errors = ();
    type Security = TenantSecurity;
}

/// A named permission in the tenant from the `:tenant` path.
#[derive(Clone, Copy, Debug)]
pub struct TenantPermission<P: PermissionMarker>(PhantomData<fn() -> P>);

impl<P: PermissionMarker> Middleware for TenantPermission<P> {
    type Provides = (TenantCaller,);
    type Requires = ();
    type Errors = ();
    type Security = TenantSecurity;
    const SCOPES: &'static [&'static str] = &[];
}

/// Like [`TenantPermission`], but also finds deleted tenants. Only restore uses it.
#[derive(Clone, Copy, Debug)]
pub struct TenantPermissionIncludingDeleted<P: PermissionMarker>(PhantomData<fn() -> P>);

impl<P: PermissionMarker> Middleware for TenantPermissionIncludingDeleted<P> {
    type Provides = (TenantCaller,);
    type Requires = ();
    type Errors = ();
    type Security = TenantSecurity;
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
impl ruse::Admits<Cons<Session, Nil>> for AccessPolicy {}
impl ruse::Admits<Cons<TenantCreator, Nil>> for AccessPolicy {}
impl ruse::Admits<Cons<TenantAdmin, Nil>> for AccessPolicy {}
impl<P: PermissionMarker> ruse::Admits<Cons<TenantPermission<P>, Nil>> for AccessPolicy {}
impl<P: PermissionMarker> ruse::Admits<Cons<TenantPermissionIncludingDeleted<P>, Nil>>
    for AccessPolicy
{
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_permission_has_a_marker() {
        assert_eq!(MARKED_PERMISSIONS, Permission::ALL);
    }
}
