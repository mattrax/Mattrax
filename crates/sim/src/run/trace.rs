//! The people in the world and the actions they take. Actions are the trace format: a recorded trace is a seed and a list of these, and it replays exactly under `cargo test`.

use http::Method;
use mttx_domain::DeviceActionKind;
use mttx_testkit::Credential;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use mttx_domain::TenantId;

use crate::access::grants::{CiAudience, CiIssuer, CiSubject, Extras, SamlGroup};
use crate::access::people::{Actor, Grant};
use crate::tenant::model::{CreatedBy, DeploymentModel};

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
        #[serde(
            default,
            skip_serializing_if = "crate::access::creators::Creator::is_secret"
        )]
        creator: crate::access::creators::Creator,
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
    Services(ServicesAction),
    /// An Apple device and its enrollment.
    Apple(AppleAction),
    /// CI calling tenant routes with workload tokens.
    Ci(CiAction),
    /// A tenant's SAML sign-in provider.
    Saml(SamlAction),
    /// Deployments created as drafts: uploaded to, committed, abandoned or expired.
    Draft(DraftAction),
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

/// A recorded trial: enough to replay it under `cargo test`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trace {
    pub seed: u64,
    /// The property the trace failed, or `None` for a trace that passes.
    pub property: Option<String>,
    pub actions: Vec<Action>,
}

/// This module's actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CiAction {
    /// A CI job calls a tenant route with a bearer token.
    Call {
        tenant: usize,
        replica: usize,
        route: CiRoute,
        token: CiToken,
    },
}

/// This module's actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SamlAction {
    /// Sign in at `/login/:tenant` through the tenant's SAML provider.
    SignIn {
        actor: Actor,
        tenant: usize,
        replica: usize,
        #[serde(default)]
        twist: SamlTwist,
    },
    /// Post the last accepted response again, later.
    ReplayLast { replica: usize },
    /// The IdP signs with a new key from now on.
    RotateKey,
    /// The IdP refuses the user's sign-ins.
    RemoveUser { actor: Actor },
    /// The IdP knows the user again.
    RestoreUser { actor: Actor },
    /// The IdP adds the user to a group, or removes them from it.
    ToggleGroup { actor: Actor, group: SamlGroup },
}

/// This module's actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServicesAction {
    /// Cloud Services' API goes down or comes back.
    Outage { down: bool },
    /// Cloud Services closes the replica's socket. With `block`, it also
    /// refuses the replica's upgrades until `reconnect`: a partition.
    Disconnect {
        replica: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        block: bool,
    },
    /// Cloud Services accepts the replica's upgrades again.
    Reconnect { replica: usize },
    /// The actor opens mattrax.app's dashboard: every server it is routed to,
    /// with the answers the connected ones give live.
    Dashboard { actor: Actor },
    /// The actor opens the tenant's billing on mattrax.app. Cloud Services asks
    /// the server live first; Checkout or the portal follows when allowed.
    Billing { actor: Actor, tenant: usize },
    /// Stripe ends the tenant's subscription.
    Lapse { tenant: usize },
    /// A hosted server reports its tenants' usage from the replica.
    Usage { replica: usize },
    /// A server key that isn't the world's connects and announces the world's origin,
    /// or disconnects. The dashboard never asks it about the world's accounts.
    Squat { on: bool },
    /// The actor has the server ask Cloud Services to sign an APNs request.
    SignApns {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
    /// The operator adds the world's key to `HOSTED_SERVER_KEYS`, or removes it,
    /// and deploys Cloud Services.
    Rehost { hosted: bool },
}

/// This module's actions. Devices are named by their index among the tenant's
/// simulated Apple devices, modulo their count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppleAction {
    /// The tenant's creator deploys and approves its active configuration with
    /// Apple enrollment turned on.
    EnableApple { replica: usize, tenant: usize },
    /// The tenant gets an APNs certificate.
    InstallApns { tenant: usize },
    /// A device enrolls: `actor` downloads the profile, the device answers the
    /// Profile Service, asks SCEP for a certificate and checks in. With
    /// `device`, an existing device enrolls again.
    Enroll {
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        #[serde(default)]
        device: Option<usize>,
        #[serde(default)]
        scep: ScepTwist,
        #[serde(default)]
        stage: Stage,
    },
    /// The device sends TokenUpdate.
    TokenUpdate {
        replica: usize,
        tenant: usize,
        device: usize,
    },
    /// The device checks in with `Idle` and answers what it gets.
    CheckIn {
        replica: usize,
        tenant: usize,
        device: usize,
        answer: Answer,
    },
    /// `actor` queues an action for the device through the tenant API.
    QueueAction {
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
        action: DeviceActionKind,
    },
    /// `actor` cancels the device's oldest pending action.
    CancelAction {
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
    },
    /// The device removes its MDM profile and sends CheckOut.
    CheckOut {
        replica: usize,
        tenant: usize,
        device: usize,
    },
}

/// One step with drafts. Tenants are named by their creation order, and a draft
/// by its index among the tenant's abandoned drafts, so a shrink can't name a
/// draft that isn't there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftAction {
    /// An administrator starts a deployment whose icon is one of `FILES`, or no
    /// file. `upload` sends the files the server asks for; `commit` commits
    /// the draft, and without it the draft is abandoned.
    Create {
        actor: Actor,
        replica: usize,
        tenant: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<usize>,
        upload: bool,
        commit: bool,
    },
    /// Commits an abandoned draft, as a client does.
    Resume {
        actor: Actor,
        replica: usize,
        tenant: usize,
        draft: usize,
    },
    /// Commits an abandoned draft while a purge runs on `purge`.
    ResumeRacingPurge {
        actor: Actor,
        replica: usize,
        tenant: usize,
        draft: usize,
        purge: usize,
    },
}

/// What a request sent to the server is meant to make the model record.
#[derive(Clone, Debug)]
pub(crate) enum Intent {
    /// A tenant creation: the ID it asks for, who asked, and the creator the
    /// server records if it trusts the grant.
    Creation {
        id: TenantId,
        actor: Actor,
        created_by: Option<CreatedBy>,
    },
    /// A deployment on tenant index `tenant`. Its version is 0 until the depot names it.
    Deployment {
        tenant: usize,
        deployment: DeploymentModel,
    },
}

/// The tenant route a CI job calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiRoute {
    /// `GET /tenants/:tenant/deployments`.
    Read,
    /// `POST /tenants/:tenant/deployments` with the active configuration.
    Write,
    /// `POST /tenants/:tenant/deployments/:deployment/approve`.
    Approve { version: u32, force: bool },
}

/// A token a CI job presents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiToken {
    pub issuer: CiIssuer,
    pub audience: CiAudience,
    pub subject: CiSubject,
    /// Whether the token carries the value its issuer's narrowing entries pin.
    #[serde(default)]
    pub claim: bool,
    /// Whether `exp` is already past.
    #[serde(default)]
    pub expired: bool,
    /// Whether the payload was changed after signing.
    #[serde(default)]
    pub tampered: bool,
}

/// What else happens around a SAML sign-in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamlTwist {
    #[default]
    None,
    /// After it's accepted, the same response is posted again to another replica.
    Replay,
    /// The IdP answers with a transient NameID.
    Transient,
    /// The assertion is changed after signing.
    Tampered,
    /// The response isn't a SAML response at all.
    Garbage,
    /// The assertion is signed by a key the metadata doesn't carry.
    ForeignKey,
}

/// What happens around an enrollment's SCEP request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScepTwist {
    #[default]
    None,
    /// A request with a made-up challenge first, which must fail.
    WrongChallenge,
    /// The challenge is sent again after it was used, which must fail.
    Replay,
    /// Two requests with the same challenge race on two replicas: one wins.
    Concurrent,
}

/// How far an enrollment goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Stop with the SCEP certificate, before Authenticate.
    Certificate,
    /// Stop after Authenticate, before TokenUpdate.
    Authenticated,
    /// TokenUpdate, then the first check-in, as a woken device does.
    #[default]
    Enrolled,
}

/// The device's answer to the first command of a check-in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    #[default]
    Acknowledged,
    Error,
    NotNow,
    Lost,
}

impl Answer {
    pub(crate) fn status(self) -> &'static str {
        match self {
            Self::Acknowledged => "Acknowledged",
            Self::Error => "Error",
            Self::NotNow => "NotNow",
            Self::Lost => "Lost",
        }
    }
}

pub(crate) struct Prepared {
    pub(crate) action: Action,
    pub(crate) replica: usize,
    pub(crate) method: Method,
    pub(crate) path: String,
    pub(crate) credential: Credential,
    pub(crate) body: Option<Value>,
    pub(crate) actor: Actor,
    pub(crate) tenant: Option<usize>,
    pub(crate) intent: Option<Intent>,
}

impl Prepared {
    /// The index of the existing tenant a request names.
    pub(crate) fn tenant_index(&self) -> usize {
        self.tenant
            .expect("a tenant-scoped request names an existing tenant")
    }
}

/// Whether an action is a single request whose lost or crashed outcome the
/// world can read back from the depot. Only these get crash and timeout fates.
pub fn crashable(action: &Action) -> bool {
    matches!(
        action,
        Action::CreateTenant { .. }
            | Action::Deploy { .. }
            | Action::Approve { .. }
            | Action::DeleteTenant { .. }
            | Action::RestoreTenant { .. }
            | Action::QueueDeviceAction { .. }
            | Action::CancelDeviceAction { .. }
    )
}

/// The replica a client action goes to, or `None` for an action the world
/// applies at once (the clock, the IdP, restarts, periodic jobs, multi-request
/// flows such as enrollment and the CLI).
pub(crate) fn destination(action: &Action) -> Option<usize> {
    match action {
        Action::CreateTenant { replica, .. }
        | Action::Deploy { replica, .. }
        | Action::Approve { replica, .. }
        | Action::DeleteTenant { replica, .. }
        | Action::RestoreTenant { replica, .. }
        | Action::QueueDeviceAction { replica, .. }
        | Action::CancelDeviceAction { replica, .. }
        | Action::SignOut { replica, .. }
        | Action::CrossSiteWrite { replica, .. }
        | Action::Csrf { replica, .. }
        | Action::CheckIn { replica, .. }
        | Action::EnrollByDomain { replica, .. } => Some(*replica),
        Action::ConcurrentApprove { replicas, .. } => Some(replicas.0),
        _ => None,
    }
}
