//! Principals: who or what makes a request, and the sign-in it came through.

use std::collections::BTreeMap;

use mttx_domain::audit::{AuditActor, Credential, RequestOrigin, SessionHint, SystemTask};
use mttx_domain::{Actor, DeviceId, DevicePlatform, Email, PermissionSet, Timestamp};
use serde::{Deserialize, Serialize};

/// Who a provider says the caller is: its actor and the verified claims.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallerIdentity {
    /// The provider's identity for the caller.
    #[serde(flatten)]
    pub actor: Actor,
    /// The verified claims, as JSON.
    #[serde(default)]
    pub claims: BTreeMap<String, serde_json::Value>,
}

/// The stored session a request used, keyed by the hash of its secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionKey(pub String);

/// A caller's sign-in: its session, and when the session's claims were last
/// checked with the provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRef {
    /// The stored session. `None` for a Mattrax SSO ID token, which has none.
    pub key: Option<SessionKey>,
    /// When the provider last confirmed the session's claims.
    pub claims_checked_at: Timestamp,
}

/// One caller as the request's credential showed it: who it is, and the session
/// it came through, if any. Built only by the auth guards.
#[derive(Clone, Debug)]
pub struct Caller {
    identity: CallerIdentity,
    session: Option<SessionRef>,
    expires_at: Option<Timestamp>,
}

impl Caller {
    /// Builds a caller from a verified identity and its session.
    #[doc(hidden)]
    pub fn __new(identity: CallerIdentity, session: Option<SessionRef>) -> Self {
        Self {
            identity,
            session,
            expires_at: None,
        }
    }

    /// Ends the credential at `expires_at`: a bearer or Mattrax SSO token's `exp`.
    pub fn with_expiry(mut self, expires_at: Option<Timestamp>) -> Self {
        self.expires_at = expires_at;
        self
    }

    /// When the credential stops being valid, if it expires.
    pub fn expires_at(&self) -> Option<Timestamp> {
        self.expires_at
    }

    /// Who is calling: the identity the provider asserted.
    pub fn identity(&self) -> &CallerIdentity {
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

/// A signed-in caller making one request: who it is, how it presented its
/// credential, the sign-in it came through, and where the request came from.
#[derive(Clone, Debug)]
pub struct Identity {
    actor: Actor,
    credential: Credential,
    session: Option<SessionRef>,
    claims: BTreeMap<String, serde_json::Value>,
    origin: Option<RequestOrigin>,
    permissions: PermissionSet,
    expires_at: Option<Timestamp>,
}

impl Identity {
    /// Builds the principal for one request.
    pub fn new(
        identity: CallerIdentity,
        credential: Credential,
        session: Option<SessionRef>,
        origin: Option<RequestOrigin>,
    ) -> Self {
        Self {
            actor: identity.actor,
            credential,
            session,
            claims: identity.claims,
            origin,
            permissions: PermissionSet::new(),
            expires_at: None,
        }
    }

    /// Ends the credential at `expires_at`, when it has one.
    pub fn with_expiry(mut self, expires_at: Option<Timestamp>) -> Self {
        self.expires_at = expires_at;
        self
    }

    /// When the credential stops being valid, if it expires.
    pub fn expires_at(&self) -> Option<Timestamp> {
        self.expires_at
    }

    /// Whether the credential has expired by `now`: it stops at its `exp` instant.
    pub fn is_expired_at(&self, now: Timestamp) -> bool {
        self.expires_at.is_some_and(|expires_at| now >= expires_at)
    }

    /// The identity the provider asserted.
    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// The verified email address, if the provider asserted one.
    pub fn email(&self) -> Option<&Email> {
        self.actor.email.as_ref()
    }

    /// How the caller presented its credential.
    pub fn credential(&self) -> Credential {
        self.credential
    }

    /// The sign-in the request used. Absent for a Mattrax SSO ID token.
    pub fn session(&self) -> Option<&SessionRef> {
        self.session.as_ref()
    }

    /// The verified claims, as JSON.
    pub fn claims(&self) -> &BTreeMap<String, serde_json::Value> {
        &self.claims
    }

    /// Where the request came from, when there was a request.
    pub fn origin(&self) -> Option<&RequestOrigin> {
        self.origin.as_ref()
    }

    /// The permissions the tenant's access rules gave this caller in the grant's tenant.
    /// Empty until [`Authority`](crate::Authority) checks the identity into a grant.
    pub fn permissions(&self) -> &PermissionSet {
        &self.permissions
    }

    /// Records the permissions a check evaluated for this identity.
    pub(crate) fn with_permissions(mut self, permissions: PermissionSet) -> Self {
        self.permissions = permissions;
        self
    }

    /// The short prefix of the session's key that audit events record, so events
    /// from one sign-in can be correlated without exposing the session.
    pub fn session_hint(&self) -> Option<SessionHint> {
        self.session
            .as_ref()
            .and_then(|session| session.key.as_ref())
            .map(|key| SessionHint::from_session_hash(&key.0))
    }
}

/// A managed device acting through the device protocol, after the device has
/// authenticated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// The device.
    pub device: DeviceId,
    /// The device's platform.
    pub platform: DevicePlatform,
    /// Where the request came from.
    pub origin: Option<RequestOrigin>,
}

/// The server acting on its own, in a background task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct System {
    /// The task.
    pub task: SystemTask,
}

/// What the audit trail records for a principal.
pub trait AuditSource {
    /// The actor the audit event names.
    fn audit_actor(&self) -> AuditActor;

    /// Where the request came from, when there was one.
    fn origin(&self) -> Option<&RequestOrigin>;
}

impl AuditSource for Identity {
    fn audit_actor(&self) -> AuditActor {
        AuditActor::identity(&self.actor, self.credential, self.session_hint())
    }

    fn origin(&self) -> Option<&RequestOrigin> {
        self.origin.as_ref()
    }
}

impl AuditSource for Device {
    fn audit_actor(&self) -> AuditActor {
        AuditActor::Device {
            device: self.device.clone(),
            platform: self.platform,
        }
    }

    fn origin(&self) -> Option<&RequestOrigin> {
        self.origin.as_ref()
    }
}

impl AuditSource for System {
    fn audit_actor(&self) -> AuditActor {
        AuditActor::System { task: self.task }
    }

    fn origin(&self) -> Option<&RequestOrigin> {
        None
    }
}
