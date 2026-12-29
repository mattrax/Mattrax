//! Access declarations: the middleware each endpoint names, and the grants they provide.
//!
//! Every `/api/v1` endpoint names exactly one of [`Public`], [`Session`],
//! [`InTenant`] or [`InDeletedTenant`] with a requirement. The [`V1`] API's
//! policy makes the compiler reject an endpoint without one. A tenant middleware
//! provides a [`Grant`] for its requirement, so a handler can only receive the
//! proof for the requirement its route names.
//!
//! The permission markers, principals, scopes and grants are defined in
//! `mttx-authz` and re-exported here under their existing names.
use std::marker::PhantomData;

use ruse::middleware::list::{Cons, Nil};
use ruse::security::{ApiKey, ApiKeyIn, ApiKeyName, Bearer, Name};
use ruse::{ApiDef, Middleware};

pub use mttx_authz::{
    Admin, ApnsRead, ApnsWrite, AuditRead, BillingManage, Caller, CallerIdentity as Identity,
    DeletedTenant, DeploymentsApprove, DeploymentsRead, DeploymentsWrite, DevicesManage,
    DevicesRead, DevicesSelfEnroll, Enroll, Grant, MARKED_PERMISSIONS, PermissionMarker,
    Requirement, SecretsRead, SecretsWrite, SessionKey, SessionRef, TenantsWrite,
};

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
/// Provides the grant for `R` over that tenant.
pub struct InTenant<R: Requirement>(PhantomData<fn() -> R>);

impl<R: Requirement> Middleware for InTenant<R> {
    type Provides = (Grant<R>,);
    type Requires = ();
    type Errors = ();
    type Security = TenantSecurity;
}

/// A soft-deleted tenant, for `R`. Only restore uses it. Provides the grant for
/// `R` over the deleted tenant, a different scope from a live tenant's.
pub struct InDeletedTenant<R: Requirement>(PhantomData<fn() -> R>);

impl<R: Requirement> Middleware for InDeletedTenant<R> {
    type Provides = (Grant<R, DeletedTenant>,);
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
impl<R: Requirement> ruse::Admits<Cons<InDeletedTenant<R>, Nil>> for AccessPolicy {}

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
            Admin, ApnsRead, ApnsWrite, AuditRead, DeploymentsApprove, DeploymentsRead,
            DeploymentsWrite, DevicesManage, DevicesRead, DevicesSelfEnroll, Enroll,
            InDeletedTenant, InTenant, SecretsRead, SecretsWrite, Session, TenantsWrite,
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
            .authenticate::<InTenant<AuditRead>>(tenant_credentials())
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
            .authenticate::<InDeletedTenant<ApnsRead>>(tenant_credentials())
            .authenticate::<InDeletedTenant<ApnsWrite>>(tenant_credentials())
            .authenticate::<InDeletedTenant<DeploymentsApprove>>(tenant_credentials())
            .authenticate::<InDeletedTenant<DeploymentsRead>>(tenant_credentials())
            .authenticate::<InDeletedTenant<DeploymentsWrite>>(tenant_credentials())
            .authenticate::<InDeletedTenant<DevicesManage>>(tenant_credentials())
            .authenticate::<InDeletedTenant<DevicesRead>>(tenant_credentials())
            .authenticate::<InDeletedTenant<DevicesSelfEnroll>>(tenant_credentials())
            .authenticate::<InDeletedTenant<SecretsRead>>(tenant_credentials())
            .authenticate::<InDeletedTenant<SecretsWrite>>(tenant_credentials())
            .authenticate::<InDeletedTenant<TenantsWrite>>(tenant_credentials())
    }};
}

#[cfg(test)]
mod tests {
    use mttx_domain::Permission;

    use super::*;

    #[test]
    fn every_permission_has_a_marker() {
        assert_eq!(MARKED_PERMISSIONS, Permission::ALL);
    }
}
