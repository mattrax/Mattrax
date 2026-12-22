//! The people in the world and the actions they take. Actions are the trace
//! format: a recorded trace is a seed and a list of these, and it replays
//! exactly under `cargo test`.

use serde::{Deserialize, Serialize};

/// The people in the world. Each one signs in through the server's provider
/// and has their own email on `example.test`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Alice,
    Bob,
    Mallory,
}

impl Actor {
    pub const ALL: [Actor; 3] = [Actor::Alice, Actor::Bob, Actor::Mallory];

    pub fn email(self) -> String {
        let name = match self {
            Actor::Alice => "alice",
            Actor::Bob => "bob",
            Actor::Mallory => "mallory",
        };
        format!("{name}@example.test")
    }
}

/// A role a configuration grants on the server's provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Administrator,
    SelfEnrollment,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Administrator => "administrator",
            Role::SelfEnrollment => "self-enrollment",
        }
    }
}

/// One access entry of a generated configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub actor: Actor,
    pub role: Role,
}

/// One step of a trial. Tenants are named by their creation order, and a
/// deployment by its version. An index that names nothing yet makes the step a
/// no-op, so a trace stays valid after a shrink removes earlier steps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
    /// Sign in again through the server's provider, adding a session.
    SignIn { actor: Actor },
    /// Sign out one of the actor's sessions. The actor keeps at least one.
    SignOut {
        actor: Actor,
        replica: usize,
        index: usize,
    },
    /// Create a tenant. An index past the last tenant creates a new one; an
    /// existing index re-sends that tenant's ID, as a retry or another person would.
    CreateTenant {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
    /// Store a configuration as a pending deployment. The tenant's creator stays
    /// an administrator in every configuration.
    Deploy {
        actor: Actor,
        replica: usize,
        tenant: usize,
        grants: Vec<Grant>,
    },
    /// Approve a deployment version.
    Approve {
        actor: Actor,
        replica: usize,
        tenant: usize,
        version: u32,
        force: bool,
    },
    /// Two forced approvals of different versions race on two replicas.
    ConcurrentApprove {
        tenant: usize,
        first: u32,
        second: u32,
        replicas: (usize, usize),
    },
    /// A state-changing request from another site, carrying the actor's
    /// session cookie.
    CrossSiteWrite {
        actor: Actor,
        replica: usize,
        tenant: usize,
        index: usize,
    },
    /// Restart a replica with empty caches, on the same depot.
    Restart { replica: usize },
    /// Move the clock forward. Kept under the OIDC recheck interval.
    Advance { seconds: u64 },
}
