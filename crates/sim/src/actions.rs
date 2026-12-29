//! The people in the world and the actions they take. Actions are the trace
//! format: a recorded trace is a seed and a list of these, and it replays
//! exactly under `cargo test`.

use std::sync::OnceLock;

use mttx_domain::{DeviceActionKind, Email};
use serde::{Deserialize, Serialize};

/// The people in the world. Each one signs in through the world's people
/// provider (each tenant's `sso`, or `mattrax`) and has their own email on
/// `example.test`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Alice,
    Bob,
    Mallory,
}

impl Actor {
    pub const ALL: [Actor; 3] = [Actor::Alice, Actor::Bob, Actor::Mallory];

    pub fn email(self) -> Email {
        static EMAILS: OnceLock<[Email; 3]> = OnceLock::new();
        EMAILS.get_or_init(|| {
            ["alice", "bob", "mallory"].map(|name| {
                Email::parse(format!("{name}@example.test"))
                    .expect("fixed example addresses are valid")
            })
        })[self as usize]
            .clone()
    }
}

/// A role a configuration grants through the people's provider.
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
    /// Sign in again through the people's provider, adding a session.
    SignIn { actor: Actor },
    /// Sign out one of the actor's sessions. The actor keeps at least one.
    SignOut {
        actor: Actor,
        replica: usize,
        index: usize,
    },
    /// Create a tenant with a creation grant from `creator`, whose genesis
    /// makes `actor` an administrator. An index past the last tenant creates
    /// a new one; an existing index re-sends that tenant's ID, as a retry or
    /// another creator would.
    CreateTenant {
        actor: Actor,
        replica: usize,
        tenant: usize,
        #[serde(default, skip_serializing_if = "crate::creators::Creator::is_secret")]
        creator: crate::creators::Creator,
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
        /// Parts of the configuration owned by other modules.
        #[serde(default, skip_serializing_if = "Extras::is_empty")]
        extras: Extras,
    },
    /// Approve a deployment version.
    Approve {
        actor: Actor,
        replica: usize,
        tenant: usize,
        version: u32,
        force: bool,
    },
    /// Two requests with one of the actor's sessions race on two replicas,
    /// both refreshing its claims when they're due.
    RefreshRace {
        actor: Actor,
        index: usize,
        replicas: (usize, usize),
        /// Seconds the clock moves first, so the claims can come due.
        #[serde(default)]
        wait: u64,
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
    /// Move the clock forward by whole days, past the per-step cap, so events age past their
    /// retention window and the purge runs on them.
    AgeDays { days: u64 },
    /// A tailing client attaches to every tenant's audit stream, polling it as a stream does.
    OpenTail,
    /// The tailing client detaches.
    CloseTail,
    /// `mttx auth login` on the actor's CLI: the server's device sign-in,
    /// confirmed in a browser through the IdP, after a wrong code first when
    /// `wrong_code`. With `account`, the Mattrax account's sign-in on Cloud
    /// Services, denied there when `wrong_code`.
    CliSignIn {
        actor: Actor,
        replica: usize,
        wrong_code: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        account: bool,
    },
    /// `mttx tenants list` on the actor's CLI.
    CliListTenants { actor: Actor, replica: usize },
    /// A tenant command on the actor's CLI, which chooses its credential from
    /// the tenant's providers.
    CliShowTenant {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
    /// `mttx auth logout` on the actor's CLI: every server session, or the
    /// Mattrax account with `account`.
    CliSignOut {
        actor: Actor,
        replica: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        account: bool,
    },
    /// An Android device enrolls with the tenant's enrollment URL, and
    /// `actor` confirms it in a browser, for themself or as a shared device.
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
    /// Soft-delete a tenant.
    DeleteTenant {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
    /// Restore a soft-deleted tenant.
    RestoreTenant {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
    /// An Android device enrolls by its user's work email: the server finds the
    /// tenant by the email's domain.
    EnrollByDomain {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
    /// Queue an action on an enrolled device.
    QueueDeviceAction {
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
        kind: DeviceActionKind,
    },
    /// Cancel a device's oldest queued action.
    CancelDeviceAction {
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
    },
    /// Run a periodic job now on a replica.
    RunJob { replica: usize, job: Job },
    /// Restart a replica with different environment: Cloud Services on or off.
    RestartWithEnv { replica: usize, services: bool },
    /// An attacker's page makes the actor's browser send a state-changing
    /// request, or tries to sign the browser in as someone else.
    Csrf {
        actor: Actor,
        replica: usize,
        tenant: usize,
        target: CsrfTarget,
    },
    /// Cloud Services: its own outages.
    Services(crate::services::ServicesAction),
    /// An Apple device and its enrollment.
    Apple(crate::apple::AppleAction),
    /// CI calling tenant routes with workload tokens.
    Ci(crate::ci::CiAction),
    /// A tenant's SAML sign-in provider.
    Saml(crate::saml::SamlAction),
    /// Deployments created as drafts: uploaded to, committed, abandoned or expired.
    Draft(crate::drafts::DraftAction),
}

/// Parts of a generated configuration that other modules own and test.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extras {
    /// Turn on Apple enrollment.
    #[serde(default)]
    pub apple: bool,
    /// Claim `example.test` as the tenant's domain, for enrollment by email.
    #[serde(default)]
    pub domain: bool,
    /// Token providers and the roles they grant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ci: Vec<crate::ci::CiGrant>,
    /// A SAML sign-in provider and the roles it grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saml: Option<crate::saml::SamlGrant>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A periodic job the server runs under a lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    /// Purge tenants deleted more than 30 days ago.
    Purge,
    /// Re-run lost post-commit effects.
    Sweep,
    /// The background worker pass.
    Worker,
}

/// What a cross-site page tries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CsrfTarget {
    /// Approve the tenant's newest deployment with the victim's cookie.
    Approve,
    /// Delete the tenant with the victim's cookie.
    DeleteTenant,
    /// Sign the victim out with their cookie.
    SignOut,
    /// Land the victim's browser on an SSO callback the attacker started, so
    /// it would sign in as the attacker.
    LoginAsAttacker,
}

/// What else happens around an enrollment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollTwist {
    #[default]
    None,
    /// The device tries to complete before the handoff is confirmed.
    CompleteEarly,
    /// The device completes, loses the response and completes again.
    CompleteTwice,
    /// Two completions of the same handoff race on two replicas.
    ConcurrentComplete,
    /// The agent persists its completing state, sends the completion and
    /// crashes before the reply. On restart it abandons the enrollment and
    /// deletes its key, as the engine's agent does.
    AgentCrashAfterPersist,
}
