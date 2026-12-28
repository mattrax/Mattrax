//! Reading a Mattrax grant: the tenant it covers and the audit actor it records.

use mttx_domain::audit::{AuditActor, AuditData, AuditEvent, Outcome, RequestOrigin};
use mttx_domain::{AuditEventId, TenantId, Timestamp};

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

/// The audit event for a change `grant` covers. The tenant, actor and origin come
/// from the grant, so the caller supplies only the event's identifier, time,
/// outcome and details. Pure: identifier and time are passed in.
pub fn audit_event<G>(
    grant: &G,
    id: AuditEventId,
    at: Timestamp,
    outcome: Outcome,
    data: AuditData,
) -> AuditEvent
where
    G: Granted,
    G::Principal: AuditSource,
    G::Scope: TenantScoped,
{
    AuditEvent::new(
        id,
        grant.tenant().clone(),
        at,
        grant.actor(),
        grant.origin().cloned(),
        outcome,
        data,
    )
}
