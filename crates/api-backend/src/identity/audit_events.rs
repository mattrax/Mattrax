//! The audit events for requests a tenant refuses.

use mttx_authz::{AuditSource, Denied, Identity};
use mttx_domain::audit::{AuditData, AuditEvent, Outcome};
use mttx_domain::{AuditEventId, TenantId, Timestamp};

/// The event for a request a tenant refused: its caller is authenticated but lacks
/// what the route needs. A refusal mints no grant, so the event is built from the
/// identity the request presented. Attached to `tenant`.
pub(crate) fn access_denied(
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
        identity.origin.clone(),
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
