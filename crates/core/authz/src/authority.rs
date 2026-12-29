//! The authority: the one place that mints Mattrax grants.

use std::sync::Arc;

use grant::{Minter, Requirement};
use mttx_domain::{PermissionSet, TenantId};

use crate::{
    DeletedTenant, Denied, Device, DeviceProtocol, Grant, Held, Identity, MattraxAuthority, Server,
    System, SystemCapability, Tenant, TenantsCreate,
};

/// Mints every Mattrax grant. It holds the only [`Minter`] for
/// [`MattraxAuthority`], so a grant is evidence that this type checked it.
///
/// The server composes one instance at start-up and passes it to the routes that
/// check tenant access and to the background jobs, which take a [`Background`]
/// view of it. Nothing else may call [`Authority::new`]: whoever holds an
/// authority can mint any grant, so depot and handler code takes grants as
/// arguments and ApiState holds no authority.
///
/// The permission set passed to [`tenant`](Self::tenant) must be the one the
/// tenant's access rules evaluated for this identity in this tenant. The authority
/// checks the set it is given and stores it in the grant's identity. It does not
/// evaluate access itself.
#[derive(Clone)]
pub struct Authority {
    minter: Arc<Minter<MattraxAuthority>>,
}

impl Authority {
    /// Creates the authority. The server calls this once, at composition. See the
    /// type's docs for who may hold one.
    #[expect(
        clippy::new_without_default,
        reason = "a default authority would let any caller mint grants; construction is explicit"
    )]
    pub fn new() -> Self {
        Self {
            minter: Arc::new(Minter::new(MattraxAuthority(()))),
        }
    }

    /// Checks `permissions` against `R` for `identity` in `tenant`, and mints a grant
    /// over `S`, a live tenant or a soft-deleted one, only if the set holds `R`.
    pub fn tenant<R: Requirement, S: TenantScope>(
        &self,
        identity: Identity,
        tenant: TenantId,
        permissions: &PermissionSet,
    ) -> Result<Grant<R, S>, Denied> {
        self.minter.check_and_mint(
            &Held(permissions),
            identity.with_permissions(permissions.clone()),
            S::from(tenant),
        )
    }

    /// Mints the grant for a principal the server established by authentication: a new
    /// tenant's creator, or a device that authenticated over the device protocol. Nothing is
    /// checked here, because the authentication is the requirement. `tenant` is the tenant the
    /// principal may act on: the one it created, or the one it authenticated in.
    pub fn attest<R: Attested>(
        &self,
        principal: R::Principal,
        tenant: TenantId,
    ) -> Grant<R, Tenant, R::Principal> {
        self.minter.mint(principal, Tenant { id: tenant })
    }

    /// The authority as background jobs hold it: it mints only system grants.
    pub fn background(&self) -> Background {
        Background {
            authority: self.clone(),
        }
    }
}

/// A requirement the server establishes by authentication alone, so its grant needs no
/// permission check. Sealed, so only the requirements this crate names are attested.
pub trait Attested: Requirement + sealed::Sealed {
    /// The principal the attestation is for.
    type Principal;
}

/// A scope a tenant's access check mints a grant over: a live tenant or a
/// soft-deleted one. Sealed, so only the scopes this crate defines qualify.
pub trait TenantScope: From<TenantId> + sealed::Sealed {}

/// A scope a system task's grant may cover: one tenant, or the whole server.
/// Sealed, so a job cannot mint over a scope this crate does not define.
pub trait SystemScope: sealed::Sealed {}

mod sealed {
    pub trait Sealed {}

    impl Sealed for super::TenantsCreate {}
    impl Sealed for super::DeviceProtocol {}
    impl Sealed for super::Tenant {}
    impl Sealed for super::DeletedTenant {}
    impl Sealed for super::Server {}
}

impl Attested for TenantsCreate {
    type Principal = Identity;
}

impl Attested for DeviceProtocol {
    type Principal = Device;
}

impl TenantScope for Tenant {}
impl TenantScope for DeletedTenant {}
impl SystemScope for Tenant {}
impl SystemScope for Server {}

/// The authority as background jobs hold it. It mints only system grants, for a
/// task acting on the server or on one tenant; it has no way to mint a grant for a
/// person or a device.
#[derive(Clone)]
pub struct Background {
    authority: Authority,
}

impl Background {
    /// Mints the grant for a system task acting on `scope`: one tenant, or the whole
    /// server. The capability names its task, which the grant records as its audit actor.
    pub fn system<C: SystemCapability, S: SystemScope>(&self, scope: S) -> Grant<C, S, System> {
        self.authority.minter.mint(System { task: C::TASK }, scope)
    }
}
