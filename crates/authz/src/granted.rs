//! Reading a Mattrax grant: the tenant it covers and the audit actor it records.

use mttx_domain::audit::{AuditActor, AuditData, AuditEvent, Outcome, RequestOrigin};
use mttx_domain::{AuditEventId, TenantId, Timestamp};

use crate::{AuditSource, Denied, Identity, MattraxAuthority, TenantScoped};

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

/// The event for a request a tenant refused: its caller is authenticated but lacks
/// what the route needs. A refusal mints no grant, so the event is built from the
/// identity the request presented. Attached to `tenant`.
pub fn access_denied_event(
    identity: &Identity,
    tenant: TenantId,
    id: AuditEventId,
    at: Timestamp,
    denied: &Denied,
    path: &str,
) -> AuditEvent {
    let needed = describe_denial(denied);
    AuditEvent::new(
        id,
        tenant,
        at,
        identity.audit_actor(),
        identity.origin().cloned(),
        Outcome::Denied {
            reason: format!("lacks {needed}"),
        },
        AuditData::AuthAccessDenied {
            permission: Some(needed),
            path: path.to_owned(),
        },
    )
}

fn describe_denial(denied: &Denied) -> String {
    denied
        .missing()
        .iter()
        .map(|name| (*name).to_owned())
        .chain(
            denied
                .any_of()
                .iter()
                .map(|group| format!("one of {}", group.join(" or "))),
        )
        .collect::<Vec<_>>()
        .join(" and ")
}
