//! Reading a Mattrax grant: the tenant it covers and the audit actor it records.

use mttx_domain::TenantId;
use mttx_domain::audit::{AuditActor, RequestOrigin};

use crate::{AuditSource, MattraxAuthority, TenantScoped};

/// Reads a grant's tenant, audit actor and origin. Depot code takes the tenant
/// and the actor from the grant, never from loose arguments.
pub trait Granted {
    /// The principal the grant is for.
    type Principal;
    /// The scope the grant covers.
    type Scope;

    /// The tenant the grant covers.
    fn tenant(&self) -> &TenantId
    where
        Self::Scope: TenantScoped;

    /// The actor the audit trail records for the grant's principal.
    fn actor(&self) -> AuditActor
    where
        Self::Principal: AuditSource;

    /// Where the grant's request came from, when there was one.
    fn origin(&self) -> Option<&RequestOrigin>
    where
        Self::Principal: AuditSource;
}

impl<R, P, S> Granted for grant::Grant<R, P, S, MattraxAuthority> {
    type Principal = P;
    type Scope = S;

    fn tenant(&self) -> &TenantId
    where
        S: TenantScoped,
    {
        self.scope().tenant()
    }

    fn actor(&self) -> AuditActor
    where
        P: AuditSource,
    {
        self.principal().audit_actor()
    }

    fn origin(&self) -> Option<&RequestOrigin>
    where
        P: AuditSource,
    {
        self.principal().origin()
    }
}
