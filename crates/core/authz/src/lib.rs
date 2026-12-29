//! Mattrax's bindings for [`grant`]: the capabilities a tenant can grant, the
//! principals that make requests, the scopes grants cover, and the [`Authority`]
//! that mints grants.
//!
//! A [`Grant<R, S, P>`] proves that principal `P` holds requirement `R` within
//! scope `S`. Only [`Authority`] mints one, and only the server holds an
//! authority. Depot methods take a grant rather than a raw tenant or actor, so
//! the tenant and the audit actor come from the proof.
//!
//! This crate depends on no server, depot or API crate. Those depend on it.
//!
//! # Binding a resource
//!
//! A depot type that belongs to a tenant implements [`Within<Tenant>`]. Binding
//! a grant to one resource narrows its scope to that resource, and fails when
//! the resource is in another tenant:
//!
//! ```
//! use mttx_authz::{Authority, CallerIdentity, Identity, SecretsRead, Tenant};
//! use mttx_domain::audit::Credential;
//! use mttx_domain::{Actor, Permission, PermissionSet, TenantId};
//!
//! struct Secret {
//!     tenant: TenantId,
//! }
//!
//! impl mttx_authz::Within<Tenant> for Secret {
//!     fn within(&self, scope: &Tenant) -> bool {
//!         self.tenant == scope.id
//!     }
//! }
//!
//! let tenant = TenantId::from_label("tnt-example");
//! let identity = Identity::new(
//!     CallerIdentity {
//!         actor: Actor {
//!             provider: "oidc:example".to_owned(),
//!             subject: "ada".to_owned(),
//!             email: None,
//!         },
//!         claims: Default::default(),
//!     },
//!     Credential::Cookie,
//!     None,
//!     None,
//!     None,
//! );
//! let permissions: PermissionSet = [Permission::SecretsRead].into_iter().collect();
//! let read = Authority::new()
//!     .tenant::<SecretsRead, Tenant>(identity, tenant.clone(), &permissions)
//!     .expect("holds secrets:read");
//! read.bind(Secret { tenant }).expect("the secret is in the grant's tenant");
//! ```

mod authority;
mod brand;
mod capability;
mod granted;
mod implications;
mod principal;
mod requirement;
mod scope;
#[cfg(feature = "testing")]
pub mod testing;
#[cfg(test)]
mod tests;

pub use authority::{Attested, Authority, Background, SystemScope, TenantScope};
pub use brand::{Grant, MattraxAuthority};
pub use capability::{
    AllowanceRefresh, ApnsRead, ApnsWrite, AuditRead, BillingManage, DeploymentsApprove,
    DeploymentsRead, DeploymentsWrite, DeviceProtocol, DevicesManage, DevicesRead,
    DevicesSelfEnroll, MARKED_PERMISSIONS, PermissionMarker, Purge, SecretsRead, SecretsWrite,
    Sweep, SystemCapability, TenantsCreate, TenantsWrite,
};
pub use grant::{AnyOf, Capability, Denied, Implies, Mismatch, On, Requirement, Within};
pub use granted::Granted;
pub use principal::{
    AuditSource, Caller, CallerIdentity, Device, Identity, SessionKey, SessionRef, System,
};
pub use requirement::{Admin, Enroll, Held};
pub use scope::{DeletedTenant, Server, Tenant, TenantScoped};
