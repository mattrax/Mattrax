//! Scopes: what a grant covers.

use grant::On;
use mttx_domain::TenantId;

/// A live tenant: the scope of almost every tenant route and depot operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tenant {
    /// The tenant.
    pub id: TenantId,
}

/// A soft-deleted tenant. Only restore and purge act on one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedTenant {
    /// The tenant.
    pub id: TenantId,
}

/// Every tenant on the server, for system tasks that span tenants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Server;

/// A scope that names one tenant.
pub trait TenantScoped {
    /// The tenant the scope names.
    fn tenant(&self) -> &TenantId;
}

impl From<TenantId> for Tenant {
    fn from(id: TenantId) -> Self {
        Self { id }
    }
}

impl From<TenantId> for DeletedTenant {
    fn from(id: TenantId) -> Self {
        Self { id }
    }
}

impl TenantScoped for Tenant {
    fn tenant(&self) -> &TenantId {
        &self.id
    }
}

impl TenantScoped for DeletedTenant {
    fn tenant(&self) -> &TenantId {
        &self.id
    }
}

impl<T, S: TenantScoped> TenantScoped for On<T, S> {
    fn tenant(&self) -> &TenantId {
        self.outer().tenant()
    }
}
