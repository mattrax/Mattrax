//! Access declarations: the middleware each endpoint names, and the callers they provide.
//!
//! Every `/api/v1` endpoint names exactly one of [`Public`], [`Session`] or
//! [`InTenant`] with a [`Requirement`]. The [`V1`] API's policy makes the
//! compiler reject an endpoint without one.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use mttx_domain::{Actor, Email, Permission, PermissionSet, Timestamp, may_enroll};
use ruse::middleware::list::{Cons, Nil};
use ruse::security::{ApiKey, ApiKeyIn, ApiKeyName, Bearer, Name};
use ruse::{ApiDef, Middleware};
use serde::{Deserialize, Serialize};

/// A permission as a type, so a route can name it.
pub trait PermissionMarker: 'static {
    const PERMISSION: Permission;
}

/// Why a caller's permissions don't meet a [`Requirement`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    /// The caller holds only `devices:self-enroll`.
    SelfEnrollOnly,
    /// The caller lacks this permission.
    Missing(Permission),
}

/// What a tenant route demands of its caller's permissions.
pub trait Requirement: 'static {
    /// Whether the route also finds soft-deleted tenants. Only restore does.
    const INCLUDE_DELETED: bool = false;

    fn check(granted: &PermissionSet) -> Result<(), Denied>;
}

fn require<P: PermissionMarker>(granted: &PermissionSet) -> Result<(), Denied> {
    granted
        .contains(&P::PERMISSION)
        .then_some(())
        .ok_or(Denied::Missing(P::PERMISSION))
}

/// Any permission in the tenant except `devices:self-enroll` alone.
pub struct Admin;

impl Requirement for Admin {
    fn check(granted: &PermissionSet) -> Result<(), Denied> {
        granted
            .iter()
            .any(|permission| *permission != Permission::DevicesSelfEnroll)
            .then_some(())
            .ok_or(Denied::SelfEnrollOnly)
    }
}

/// Enrolling devices in the tenant: `devices:self-enroll` or `devices:manage`.
pub struct Enroll;

impl Requirement for Enroll {
    fn check(granted: &PermissionSet) -> Result<(), Denied> {
        may_enroll(granted)
            .then_some(())
            .ok_or(Denied::Missing(Permission::DevicesSelfEnroll))
    }
}

/// A soft-deleted tenant, for `P`. Only restore uses it.
pub struct Restore<P: PermissionMarker>(PhantomData<fn() -> P>);

impl<P: PermissionMarker> Requirement for Restore<P> {
    const INCLUDE_DELETED: bool = true;

    fn check(granted: &PermissionSet) -> Result<(), Denied> {
        require::<P>(granted)
    }
}

macro_rules! define_permissions {
    ($($ty:ident => $variant:ident;)+) => {
        $(
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub struct $ty;

            impl PermissionMarker for $ty {
                const PERMISSION: Permission = Permission::$variant;
            }

            impl Requirement for $ty {
                fn check(granted: &PermissionSet) -> Result<(), Denied> {
                    require::<$ty>(granted)
                }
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
    BillingManage => BillingManage;
    AuditRead => AuditRead;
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
        "A DPoP-bound token from the device flow, or a Mattrax SSO ID token for this server whose `cnf.jkt` names the proof's key: `Authorization: DPoP <token>` with a `DPoP` proof",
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

/// Who signed in or presented a token: the provider's identity and its verified claims.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    #[serde(flatten)]
    pub actor: Actor,
    /// The verified claims, as JSON.
    #[serde(default)]
    pub claims: BTreeMap<String, serde_json::Value>,
}

/// The stored session a request used, as the server keys it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionKey(pub String);

/// A caller's sign-in: its session and when the session's claims were last
/// checked with the provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRef {
    /// The stored session. `None` for a Mattrax SSO ID token, which has none.
    pub key: Option<SessionKey>,
    pub claims_checked_at: Timestamp,
}

/// One caller, as the request's credential showed it: who it is, and the
/// session it came through, if any. Built only by the auth guards.
#[derive(Clone, Debug)]
pub struct Caller {
    identity: Identity,
    session: Option<SessionRef>,
}

impl Caller {
    #[doc(hidden)]
    pub fn __new(identity: Identity, session: Option<SessionRef>) -> Self {
        Self { identity, session }
    }

    /// Who is calling: the identity the provider asserted.
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Who is calling, as the audit trail records it.
    pub fn actor(&self) -> &Actor {
        &self.identity.actor
    }

    /// The verified email address, if the provider asserted one.
    pub fn email(&self) -> Option<&Email> {
        self.identity.actor.email.as_ref()
    }

    /// The session the request used. Absent for bearer tokens.
    pub fn session(&self) -> Option<&SessionRef> {
        self.session.as_ref()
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

    pub fn session(&self) -> Option<&SessionRef> {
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

/// A tenant route: the `:tenant` path's tenant, and the caller's permissions there meet `R`.
pub struct InTenant<R: Requirement>(PhantomData<fn() -> R>);

impl<R: Requirement> Middleware for InTenant<R> {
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
impl<R: Requirement> ruse::Admits<Cons<InTenant<R>, Nil>> for AccessPolicy {}

#[doc(hidden)]
pub use ruse as __ruse;

/// A ruse client over `$transport` at `$base` that presents a credential for
/// every access marker the endpoints name. The credentials registered here are
/// empty: the transport supplies the real one per request.
#[macro_export]
macro_rules! api_client {
    ($transport:expr, $base:expr) => {{
        use $crate::__ruse::client::Client;
        use $crate::__ruse::one_of::{Three, Two};
        use $crate::__ruse::security::Redacted;
        use $crate::access::{
            Admin, ApnsRead, ApnsWrite, DeploymentsApprove, DeploymentsRead, DeploymentsWrite,
            DevicesManage, DevicesRead, DevicesSelfEnroll, Enroll, InTenant, Restore, SecretsRead,
            SecretsWrite, Session, TenantsWrite,
        };
        let empty = || Redacted::new(String::new());
        let session_credentials = || Two::A(empty());
        let tenant_credentials = || Three::A(empty());
        Client::new($transport)
            .base_url($base)
            .authenticate::<Session>(session_credentials())
            .authenticate::<InTenant<Admin>>(tenant_credentials())
            .authenticate::<InTenant<ApnsRead>>(tenant_credentials())
            .authenticate::<InTenant<ApnsWrite>>(tenant_credentials())
            .authenticate::<InTenant<DeploymentsApprove>>(tenant_credentials())
            .authenticate::<InTenant<DeploymentsRead>>(tenant_credentials())
            .authenticate::<InTenant<DeploymentsWrite>>(tenant_credentials())
            .authenticate::<InTenant<DevicesManage>>(tenant_credentials())
            .authenticate::<InTenant<DevicesRead>>(tenant_credentials())
            .authenticate::<InTenant<DevicesSelfEnroll>>(tenant_credentials())
            .authenticate::<InTenant<Enroll>>(tenant_credentials())
            .authenticate::<InTenant<SecretsRead>>(tenant_credentials())
            .authenticate::<InTenant<SecretsWrite>>(tenant_credentials())
            .authenticate::<InTenant<TenantsWrite>>(tenant_credentials())
            .authenticate::<InTenant<Restore<ApnsRead>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<ApnsWrite>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<DeploymentsApprove>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<DeploymentsRead>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<DeploymentsWrite>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<DevicesManage>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<DevicesRead>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<DevicesSelfEnroll>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<SecretsRead>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<SecretsWrite>>>(tenant_credentials())
            .authenticate::<InTenant<Restore<TenantsWrite>>>(tenant_credentials())
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_permission_has_a_marker() {
        assert_eq!(MARKED_PERMISSIONS, Permission::ALL);
    }
}
