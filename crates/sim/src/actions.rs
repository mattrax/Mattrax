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
        /// The configuration's `max_devices`.
        #[serde(default)]
        max_devices: Option<u32>,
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
    /// Move the clock forward, from seconds up to two days: past the claim
    /// refresh interval and past `max_session_age`.
    Advance { seconds: u64 },
    /// `mttx auth login` on the actor's CLI: the device sign-in, approved in a
    /// browser through the IdP, after a wrong code first when `wrong_code`.
    CliSignIn {
        actor: Actor,
        replica: usize,
        wrong_code: bool,
    },
    /// `mttx tenants list` on the actor's CLI.
    CliListTenants { actor: Actor, replica: usize },
    /// `mttx auth logout` on the actor's CLI.
    CliSignOut { actor: Actor, replica: usize },
    /// An Android device enrolls with the tenant's enrollment token, and
    /// `actor` approves it in a browser, for themself or as a shared device.
    EnrollAndroid {
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        twist: EnrollTwist,
    },
    /// An enrolled Android device syncs. With `replay`, its envelope is sent
    /// again to another replica.
    CheckIn {
        replica: usize,
        tenant: usize,
        device: usize,
        replay: bool,
    },
    /// The IdP removes the user: it refuses their sign-ins and refreshes.
    IdpRemove { actor: Actor },
    /// The IdP knows the user again.
    IdpRestore { actor: Actor },
    /// The IdP goes down, or comes back.
    IdpOutage { down: bool },
}

/// What else happens around an enrollment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollTwist {
    #[default]
    None,
    /// The device tries to complete before the approval.
    CompleteEarly,
    /// The device completes, loses the response and completes again.
    CompleteTwice,
    /// Two completions of the same approval race on two replicas.
    ConcurrentComplete,
}
