//! The tenant audit log's event model.
//!
//! An audit event records who acted, from where, what they did and how it ended.
//! This module is pure: it builds events and their summary lines and does no I/O.
//! The depot stores events, and [`query`] filters them.

pub mod follow;
mod net;
pub mod query;
pub mod tail;

use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use specta::Type;

use crate::{
    Actor, AuditEventId, CommandId, DeploymentId, DeviceActionKind, DeviceActionType, DeviceId,
    DevicePlatform, Email, Issue, SecretName, SecretVersion, Sha256, TenantId, Timestamp,
};

pub use follow::{Follow, OVERLAP_SECONDS, Start};
pub use net::{IpAddress, IpNet};
pub use query::AuditFilter;

/// One audit event: who did what, from where, and how it ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AuditEvent {
    /// The event's identifier: `aud_` followed by a ULID.
    pub id: AuditEventId,
    /// The tenant the event belongs to.
    pub tenant: TenantId,
    /// When the event happened.
    pub at: Timestamp,
    /// Who or what acted.
    pub actor: AuditActor,
    /// Where the request came from. Absent for events without a request, such as background work.
    pub origin: Option<RequestOrigin>,
    /// Whether the action succeeded, failed or was denied.
    pub outcome: Outcome,
    /// One line describing the event, for people and `grep`.
    pub summary: String,
    /// What happened, with its details. Its `kind` names the event's kind.
    #[serde(flatten)]
    pub data: AuditData,
}

impl AuditEvent {
    /// Builds an event and derives its summary line.
    pub fn new(
        id: AuditEventId,
        tenant: TenantId,
        at: Timestamp,
        actor: AuditActor,
        origin: Option<RequestOrigin>,
        outcome: Outcome,
        data: AuditData,
    ) -> Self {
        let text = summary(&data, &actor, &outcome);
        Self {
            id,
            tenant,
            at,
            actor,
            origin,
            outcome,
            summary: text,
            data,
        }
    }
}

/// Who or what acted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuditActor {
    /// A person or CI identity, signed in through a provider.
    Identity {
        /// The identity key of the provider the caller signed in through.
        provider: String,
        /// The provider's subject for the caller.
        subject: String,
        /// The verified email address, when the provider asserted one.
        email: Option<Email>,
        /// How the caller presented its credential.
        credential: Credential,
        /// A short, non-reversible prefix of the session, to correlate events of one sign-in.
        session: Option<SessionHint>,
    },
    /// A managed device, acting through the device protocol.
    Device {
        /// The device.
        device: DeviceId,
        /// The device's platform.
        platform: DevicePlatform,
    },
    /// Server background work.
    System {
        /// The background task.
        task: SystemTask,
    },
}

impl AuditActor {
    /// An identity actor from the caller's identity and how it presented its credential.
    pub fn identity(actor: &Actor, credential: Credential, session: Option<SessionHint>) -> Self {
        Self::Identity {
            provider: actor.provider.clone(),
            subject: actor.subject.clone(),
            email: actor.email.clone(),
            credential,
            session,
        }
    }

    /// The kind of actor: `identity`, `device` or `system`.
    pub fn kind(&self) -> &'static str {
        self.actor_kind().as_str()
    }

    pub(crate) fn actor_kind(&self) -> ActorKind {
        match self {
            Self::Identity { .. } => ActorKind::Identity,
            Self::Device { .. } => ActorKind::Device,
            Self::System { .. } => ActorKind::System,
        }
    }
}

/// The kind of actor, without its details.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Identity,
    Device,
    System,
}

impl ActorKind {
    /// Every actor kind.
    pub const ALL: [Self; 3] = [Self::Identity, Self::Device, Self::System];

    /// The name, such as `identity`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Device => "device",
            Self::System => "system",
        }
    }

    /// Looks an actor kind up by its name.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

/// How an identity presented its credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Credential {
    /// The browser's session cookie.
    Cookie,
    /// A DPoP-bound token from the CLI's device flow.
    Dpop,
    /// A bearer token, presented by CI.
    Bearer,
    /// A short-lived Mattrax SSO ID token from Cloud Services.
    MattraxToken,
}

impl Credential {
    /// Every credential.
    pub const ALL: [Self; 4] = [Self::Cookie, Self::Dpop, Self::Bearer, Self::MattraxToken];

    /// The name, such as `mattrax_token`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cookie => "cookie",
            Self::Dpop => "dpop",
            Self::Bearer => "bearer",
            Self::MattraxToken => "mattrax_token",
        }
    }

    /// Looks a credential up by its name.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|credential| credential.as_str() == value)
    }
}

/// The first 12 characters of a session's hash: enough to correlate events of one sign-in, not enough to use the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct SessionHint(String);

impl SessionHint {
    /// The hint for a session hash.
    pub fn from_session_hash(hash: &str) -> Self {
        Self(hash.chars().take(12).collect())
    }

    /// The hint's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A server background task that acts on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SystemTask {
    /// Deletes expired audit events and deleted tenants.
    Purge,
    /// Sweeps stale work, such as abandoned drafts.
    Sweep,
    /// Refreshes device allowances from Cloud Services.
    AllowanceRefresh,
    /// Creates the first deployment of a new tenant.
    Genesis,
    /// Activates an approved deployment.
    Approval,
}

impl SystemTask {
    /// Every system task.
    pub const ALL: [Self; 5] = [
        Self::Purge,
        Self::Sweep,
        Self::AllowanceRefresh,
        Self::Genesis,
        Self::Approval,
    ];

    /// The name, such as `allowance_refresh`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Purge => "purge",
            Self::Sweep => "sweep",
            Self::AllowanceRefresh => "allowance_refresh",
            Self::Genesis => "genesis",
            Self::Approval => "approval",
        }
    }
}

/// What a handoff was for: a CLI sign-in, or an Android device's enrollment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HandoffKind {
    /// A sign-in for `mttx`.
    Cli,
    /// The enrollment of an Android device.
    Android,
}

/// Where a request came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RequestOrigin {
    /// The client address, after any trusted proxies.
    pub ip: IpAddress,
    /// The `User-Agent` header the client sent.
    pub user_agent: Option<String>,
    /// Where the client is, when a trusted proxy supplied it.
    pub location: Option<Location>,
}

/// Where a client is, from headers a trusted proxy sets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Location {
    /// The country code, such as `AU`.
    pub country: Option<String>,
    /// The region or state.
    pub region: Option<String>,
    /// The city.
    pub city: Option<String>,
}

/// Whether an action succeeded, failed or was denied, and why when it did not succeed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outcome {
    /// The action completed.
    Success,
    /// The action was attempted and failed.
    Failure {
        /// A stable code for the failure, such as `MDMErrorDomain 12021`.
        code: String,
        /// What went wrong, for people.
        message: String,
    },
    /// The action was refused before it ran.
    Denied {
        /// Why it was refused.
        reason: String,
    },
}

impl Outcome {
    /// The outcome without its details.
    pub fn kind(&self) -> OutcomeKind {
        match self {
            Self::Success => OutcomeKind::Success,
            Self::Failure { .. } => OutcomeKind::Failure,
            Self::Denied { .. } => OutcomeKind::Denied,
        }
    }

    /// The name: `success`, `failure` or `denied`.
    pub fn as_str(&self) -> &'static str {
        self.kind().as_str()
    }
}

/// An outcome without its details.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeKind {
    Success,
    Failure,
    Denied,
}

impl OutcomeKind {
    /// Every outcome kind.
    pub const ALL: [Self; 3] = [Self::Success, Self::Failure, Self::Denied];

    /// The name, such as `failure`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Denied => "denied",
        }
    }

    /// Looks an outcome kind up by its name.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

/// The status a device reported for a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum CommandStatus {
    /// The device ran the command.
    Acknowledged,
    /// The device failed to run the command.
    Error,
    /// The device rejected the command's format.
    CommandFormatError,
    /// The device can't run the command now, and will try later.
    NotNow,
    /// The device has no command to report.
    Idle,
    /// Any other status, as the device reported it.
    Other(String),
}

impl CommandStatus {
    /// The status as the device reports it.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Acknowledged => "acknowledged",
            Self::Error => "error",
            Self::CommandFormatError => "command_format_error",
            Self::NotNow => "not_now",
            Self::Idle => "idle",
            Self::Other(other) => other,
        }
    }
}

impl From<String> for CommandStatus {
    fn from(value: String) -> Self {
        match value.as_str() {
            "acknowledged" => Self::Acknowledged,
            "error" => Self::Error,
            "command_format_error" => Self::CommandFormatError,
            "not_now" => Self::NotNow,
            "idle" => Self::Idle,
            _ => Self::Other(value),
        }
    }
}

impl From<CommandStatus> for String {
    fn from(status: CommandStatus) -> Self {
        status.as_str().to_owned()
    }
}

impl Type for CommandStatus {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

/// What a device reported at check-in, as a structured summary. Raw message bodies are never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CheckinMessage {
    /// An Apple device authenticated to enroll or re-enroll.
    AppleAuthenticate,
    /// An Apple device refreshed its push token.
    AppleTokenUpdate,
    /// An Apple device checked out of management.
    AppleCheckOut,
    /// An Apple device reported it is idle.
    AppleIdle,
    /// An Apple device asked for declarative management at an endpoint.
    AppleDeclarativeManagement {
        /// The endpoint the device asked for.
        endpoint: String,
    },
    /// An Apple user authenticated on the device.
    AppleUserAuthenticate,
    /// Any other Apple message.
    AppleOther {
        /// The message type, as Apple names it.
        message_type: String,
    },
    /// A Windows device synced.
    WindowsSync,
    /// An Android device synced.
    AndroidSync,
    /// An Android device sent an event.
    AndroidEvent {
        /// The event's name.
        event: String,
    },
}

impl CheckinMessage {
    /// A short label for the message, such as `apple_authenticate`.
    pub fn label(&self) -> String {
        match self {
            Self::AppleAuthenticate => "apple_authenticate".to_owned(),
            Self::AppleTokenUpdate => "apple_token_update".to_owned(),
            Self::AppleCheckOut => "apple_check_out".to_owned(),
            Self::AppleIdle => "apple_idle".to_owned(),
            Self::AppleDeclarativeManagement { endpoint } => {
                format!("apple_declarative_management {endpoint}")
            }
            Self::AppleUserAuthenticate => "apple_user_authenticate".to_owned(),
            Self::AppleOther { message_type } => format!("apple_other {message_type}"),
            Self::WindowsSync => "windows_sync".to_owned(),
            Self::AndroidSync => "android_sync".to_owned(),
            Self::AndroidEvent { event } => format!("android_event {event}"),
        }
    }
}

/// An error a device reported, with the domain and code it used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceError {
    /// The error domain, such as `MDMErrorDomain`.
    pub domain: Option<String>,
    /// The error code within the domain.
    pub code: Option<String>,
    /// The device's message.
    pub message: String,
}

/// A change the device reported to one declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeclarationChange {
    /// The declaration's identifier.
    pub identifier: String,
    /// The server token the device reported.
    pub server_token: Option<String>,
    /// Whether the device has the declaration active.
    pub active: Option<bool>,
    /// The declaration's validity as the device reports it.
    pub valid: Option<String>,
    /// The device's reasons for any problem with the declaration.
    pub reasons: Vec<DeviceError>,
}

/// A setting the device failed to apply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SettingFailure {
    /// The setting's name.
    pub setting: String,
    /// The device's error code, when it gave one.
    pub code: Option<String>,
    /// The device's message.
    pub message: String,
}

/// A fact the device reported as changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FactChange {
    /// The fact's name, such as `os_version`.
    pub name: String,
    /// The value before the sync.
    pub before: Option<String>,
    /// The value after the sync.
    pub after: Option<String>,
}

macro_rules! audit_data {
    ($(
        $(#[$variant_meta:meta])*
        $name:literal $variant:ident {
            $( $(#[$field_meta:meta])* $field:ident : $ty:ty ),* $(,)?
        }
    )+) => {
        /// What happened, with the details of that kind of event. Serialised as `kind`, the dotted name, and `data`.
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
        #[serde(tag = "kind", content = "data")]
        pub enum AuditData {
            $(
                $(#[$variant_meta])*
                #[serde(rename = $name)]
                $variant {
                    $( $(#[$field_meta])* $field: $ty, )*
                },
            )+
        }

        /// The kind of an audit event, without its details.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum AuditKind {
            $( $variant, )+
        }

        impl AuditKind {
            /// Every kind, in declaration order.
            pub const ALL: &'static [AuditKind] = &[ $( AuditKind::$variant, )+ ];

            /// The dotted name, such as `deployment.approved`.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( AuditKind::$variant => $name, )+
                }
            }
        }

        impl AuditData {
            /// The kind of this event.
            pub fn kind(&self) -> AuditKind {
                match self {
                    $( AuditData::$variant { .. } => AuditKind::$variant, )+
                }
            }
        }
    };
}

audit_data! {
    /// A deployment was created from a configuration.
    "deployment.created" DeploymentCreated {
        /// The deployment.
        deployment: DeploymentId,
        /// The note the author attached.
        message: Option<String>,
    }
    /// A deployment's configuration and files were committed.
    "deployment.committed" DeploymentCommitted {
        /// The deployment.
        deployment: DeploymentId,
    }
    /// A deployment was approved, which activates it.
    "deployment.approved" DeploymentApproved {
        /// The deployment.
        deployment: DeploymentId,
        /// The deployment that was active before this approval.
        previous: Option<DeploymentId>,
        /// Whether the approver acknowledged warnings with `force`.
        forced: bool,
        /// The warnings the approval acknowledged.
        warnings: Vec<Issue>,
    }
    /// An approval was refused because the deployment has warnings and was not forced.
    "deployment.approval_rejected" DeploymentApprovalRejected {
        /// The deployment.
        deployment: DeploymentId,
        /// The warnings that blocked the approval.
        warnings: Vec<Issue>,
    }
    /// A deployment's configuration was read.
    "deployment.config_read" DeploymentConfigRead {
        /// The deployment.
        deployment: DeploymentId,
    }
    /// A new version of a secret was stored.
    "secret.version_created" SecretVersionCreated {
        /// The secret.
        name: SecretName,
        /// The new version.
        version: SecretVersion,
    }
    /// A secret was deleted.
    "secret.deleted" SecretDeleted {
        /// The secret.
        name: SecretName,
    }
    /// A secret's value was read.
    "secret.read" SecretRead {
        /// The secret.
        name: SecretName,
        /// The version read, when one was named.
        version: Option<SecretVersion>,
    }
    /// A tenant was created.
    "tenant.created" TenantCreated {
        /// The tenant's name.
        name: String,
    }
    /// A tenant was deleted.
    "tenant.deleted" TenantDeleted {}
    /// A deleted tenant was restored.
    "tenant.restored" TenantRestored {}
    /// The tenant's device allowance changed.
    "tenant.allowance_changed" TenantAllowanceChanged {
        /// The allowance before the change.
        before: Option<String>,
        /// The allowance after the change.
        after: Option<String>,
    }
    /// A device enrolled.
    "device.enrolled" DeviceEnrolled {
        /// The device.
        device: DeviceId,
        /// The device's platform.
        platform: DevicePlatform,
        /// The user the device is enrolled for, if any.
        user: Option<String>,
    }
    /// A device unenrolled.
    "device.unenrolled" DeviceUnenrolled {
        /// The device.
        device: DeviceId,
        /// The device's platform.
        platform: DevicePlatform,
        /// Why the device unenrolled, if known.
        reason: Option<String>,
    }
    /// A device was deleted from the tenant.
    "device.deleted" DeviceDeleted {
        /// The device.
        device: DeviceId,
    }
    /// A device checked in.
    "device.checkin" DeviceCheckin {
        /// The device.
        device: DeviceId,
        /// The device's platform.
        platform: DevicePlatform,
        /// What the check-in was.
        message: CheckinMessage,
    }
    /// A command was delivered to a device.
    "device.command_delivered" DeviceCommandDelivered {
        /// The device.
        device: DeviceId,
        /// The command.
        command: CommandId,
        /// The request type, such as `DeviceLock`.
        request_type: String,
    }
    /// A device reported the result of a command.
    "device.command_result" DeviceCommandResult {
        /// The device.
        device: DeviceId,
        /// The command.
        command: CommandId,
        /// The request type, such as `DeviceLock`, when the device named it.
        request_type: Option<String>,
        /// The status the device reported.
        status: CommandStatus,
        /// The errors the device reported.
        errors: Vec<DeviceError>,
    }
    /// A device reported changes to its declarations.
    "device.declaration_status" DeviceDeclarationStatus {
        /// The device.
        device: DeviceId,
        /// The changes, one per declaration.
        changes: Vec<DeclarationChange>,
    }
    /// A device synced its settings and facts.
    "device.sync" DeviceSync {
        /// The device.
        device: DeviceId,
        /// The device's platform.
        platform: DevicePlatform,
        /// How many settings applied.
        applied: u32,
        /// The settings that failed.
        failures: Vec<SettingFailure>,
        /// The facts that changed.
        facts: Vec<FactChange>,
    }
    /// A device action was requested.
    "device_action.created" DeviceActionCreated {
        /// The device.
        device: DeviceId,
        /// The command that carries the action.
        action: CommandId,
        /// The action and its parameters.
        action_type: DeviceActionType,
    }
    /// A requested device action was cancelled.
    "device_action.cancelled" DeviceActionCancelled {
        /// The device.
        device: DeviceId,
        /// The command that carried the action.
        action: CommandId,
    }
    /// A device action's lock PIN was read, because the response revealed it.
    "device_action.pin_read" DeviceActionPinRead {
        /// The device.
        device: DeviceId,
        /// The command that carried the action.
        action: CommandId,
    }
    /// An APNs signing request was started.
    "apns.request_started" ApnsRequestStarted {}
    /// An APNs certificate was imported.
    "apns.certificate_imported" ApnsCertificateImported {
        /// The certificate's topic.
        topic: Option<String>,
        /// When the certificate expires.
        expires_at: Option<Timestamp>,
    }
    /// A domain was verified.
    "domain.verified" DomainVerified {
        /// The domain.
        domain: String,
    }
    /// The tenant's domain changed.
    "domain.changed" DomainChanged {
        /// The domain before the change.
        before: Option<String>,
        /// The domain after the change.
        after: Option<String>,
    }
    /// A stored file was downloaded.
    "file.downloaded" FileDownloaded {
        /// The file's content hash.
        sha256: Sha256,
        /// The file's name, when known.
        name: Option<String>,
    }
    /// A person or CI identity signed in.
    "auth.signed_in" AuthSignedIn {
        /// The provider signed in through.
        provider: String,
    }
    /// A sign-in failed.
    "auth.sign_in_failed" AuthSignInFailed {
        /// The provider signed in through.
        provider: String,
        /// Why the sign-in failed.
        reason: String,
    }
    /// A session was used for the first time in this tenant.
    "auth.session_used" AuthSessionUsed {}
    /// A session was revoked.
    "auth.session_revoked" AuthSessionRevoked {}
    /// A caller was denied access.
    "auth.access_denied" AuthAccessDenied {
        /// The permission the request needed, when one applies.
        permission: Option<String>,
        /// The request's path.
        path: String,
    }
    /// A handoff was confirmed in the browser.
    "handoff.confirmed" HandoffConfirmed {
        /// What the handoff was for.
        handoff: HandoffKind,
    }
    /// A handoff was denied in the browser.
    "handoff.denied" HandoffDenied {
        /// What the handoff was for.
        handoff: HandoffKind,
    }
}

impl Serialize for AuditKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AuditKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| DeError::custom(format!("unknown audit kind '{value}'")))
    }
}

impl Type for AuditKind {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

impl AuditKind {
    /// Looks a kind up by its dotted name.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|kind| kind.as_str() == value)
    }

    /// The text before the first dot, such as `deployment` for `deployment.approved`.
    pub fn family(self) -> &'static str {
        self.as_str()
            .split_once('.')
            .map_or(self.as_str(), |(family, _)| family)
    }
}

/// The identifiers an event is about, for indexed lookups.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Subjects {
    /// The device the event is about.
    pub device: Option<DeviceId>,
    /// The deployment the event is about.
    pub deployment: Option<DeploymentId>,
    /// The device command or action the event is about.
    pub command: Option<CommandId>,
    /// The secret the event is about.
    pub secret: Option<SecretName>,
}

impl AuditData {
    /// The identifiers this event is about.
    pub fn subjects(&self) -> Subjects {
        let mut subjects = Subjects::default();
        match self {
            Self::DeploymentCreated { deployment, .. }
            | Self::DeploymentCommitted { deployment }
            | Self::DeploymentApproved { deployment, .. }
            | Self::DeploymentApprovalRejected { deployment, .. }
            | Self::DeploymentConfigRead { deployment } => {
                subjects.deployment = Some(deployment.clone());
            }
            Self::SecretVersionCreated { name, .. }
            | Self::SecretDeleted { name }
            | Self::SecretRead { name, .. } => subjects.secret = Some(name.clone()),
            Self::DeviceEnrolled { device, .. }
            | Self::DeviceUnenrolled { device, .. }
            | Self::DeviceDeleted { device }
            | Self::DeviceCheckin { device, .. }
            | Self::DeviceDeclarationStatus { device, .. }
            | Self::DeviceSync { device, .. }
            | Self::DeviceActionCancelled { device, .. }
            | Self::DeviceActionPinRead { device, .. }
            | Self::DeviceActionCreated { device, .. } => subjects.device = Some(device.clone()),
            Self::DeviceCommandDelivered {
                device, command, ..
            }
            | Self::DeviceCommandResult {
                device, command, ..
            } => {
                subjects.device = Some(device.clone());
                subjects.command = Some(command.clone());
            }
            _ => {}
        }
        if let Self::DeviceActionCreated { action, .. }
        | Self::DeviceActionCancelled { action, .. }
        | Self::DeviceActionPinRead { action, .. } = self
        {
            subjects.command = Some(action.clone());
        }
        subjects
    }

    /// The platform of the device the event is about, when the event names one.
    pub fn platform(&self) -> Option<DevicePlatform> {
        match self {
            Self::DeviceEnrolled { platform, .. }
            | Self::DeviceUnenrolled { platform, .. }
            | Self::DeviceCheckin { platform, .. }
            | Self::DeviceSync { platform, .. } => Some(*platform),
            _ => None,
        }
    }
}

/// The one-line summary of an event: who acted, what they did, and how it ended. Built from the event's parts, so every event has one.
pub fn summary(data: &AuditData, actor: &AuditActor, outcome: &Outcome) -> String {
    let line = format!(
        "{} {}{}",
        actor_label(actor),
        describe(data),
        outcome_suffix(outcome)
    );
    line.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim_end()
        .to_owned()
}

fn actor_label(actor: &AuditActor) -> String {
    match actor {
        AuditActor::Identity {
            provider,
            subject,
            email,
            ..
        } => match email {
            Some(email) => email.to_string(),
            None => format!("{} ({provider})", short_subject(subject)),
        },
        AuditActor::Device { device, .. } => format!("device {device}"),
        AuditActor::System { task } => format!("system {}", task.as_str()),
    }
}

fn short_subject(subject: &str) -> String {
    const KEEP: usize = 16;
    match subject.char_indices().nth(KEEP) {
        Some((end, _)) if subject.chars().count() > KEEP + 8 => format!("{}…", &subject[..end]),
        _ => subject.to_owned(),
    }
}

fn outcome_suffix(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Success => String::new(),
        Outcome::Failure { code, message } if code.is_empty() => format!(" failed: {message}"),
        Outcome::Failure { code, message } => format!(" failed: {code} {message}"),
        Outcome::Denied { reason } => format!(" denied: {reason}"),
    }
}

fn describe(data: &AuditData) -> String {
    use AuditData::*;
    match data {
        DeploymentCreated { deployment, .. } => format!("created deployment {deployment}"),
        DeploymentCommitted { deployment } => format!("committed deployment {deployment}"),
        DeploymentApproved {
            deployment, forced, ..
        } if *forced => format!("approved deployment {deployment} (forced)"),
        DeploymentApproved { deployment, .. } => format!("approved deployment {deployment}"),
        DeploymentApprovalRejected { deployment, .. } => {
            format!("rejected approval of deployment {deployment}")
        }
        DeploymentConfigRead { deployment } => {
            format!("read the configuration of deployment {deployment}")
        }
        SecretVersionCreated { name, version } => {
            format!("created version {version} of secret {name}")
        }
        SecretDeleted { name } => format!("deleted secret {name}"),
        SecretRead {
            name,
            version: Some(version),
        } => format!("read version {version} of secret {name}"),
        SecretRead {
            name,
            version: None,
        } => format!("read secret {name}"),
        TenantCreated { name } => format!("created tenant {name}"),
        TenantDeleted {} => "deleted tenant".to_owned(),
        TenantRestored {} => "restored tenant".to_owned(),
        TenantAllowanceChanged { before, after } => format!(
            "changed the device allowance from {} to {}",
            optional(before),
            optional(after)
        ),
        DeviceEnrolled {
            device, platform, ..
        } => format!("enrolled {} device {device}", platform_name(*platform)),
        DeviceUnenrolled {
            device, platform, ..
        } => format!("unenrolled {} device {device}", platform_name(*platform)),
        DeviceDeleted { device } => format!("deleted device {device}"),
        DeviceCheckin {
            device,
            platform,
            message,
        } => format!(
            "checked in {} device {device}: {}",
            platform_name(*platform),
            message.label()
        ),
        DeviceCommandDelivered {
            device,
            command,
            request_type,
        } => format!("delivered {request_type} command {command} to device {device}"),
        DeviceCommandResult {
            device,
            command,
            request_type,
            status,
            ..
        } => format!(
            "reported {} for {} command {command} on device {device}",
            status.as_str(),
            request_type.as_deref().unwrap_or("unknown")
        ),
        DeviceDeclarationStatus { device, changes } => format!(
            "reported {} declaration change(s) on device {device}",
            changes.len()
        ),
        DeviceSync {
            device,
            platform,
            applied,
            failures,
            facts,
        } => format!(
            "synced {} device {device}: {applied} applied, {} failed, {} facts changed",
            platform_name(*platform),
            failures.len(),
            facts.len()
        ),
        DeviceActionCreated {
            device,
            action,
            action_type,
        } => format!(
            "requested {} on device {device} as command {action}",
            action_name(action_type.kind())
        ),
        DeviceActionCancelled { device, action } => {
            format!("cancelled command {action} on device {device}")
        }
        DeviceActionPinRead { device, action } => {
            format!("read the PIN of command {action} on device {device}")
        }
        ApnsRequestStarted {} => "started an APNs request".to_owned(),
        ApnsCertificateImported {
            topic: Some(topic), ..
        } => format!("imported the APNs certificate for topic {topic}"),
        ApnsCertificateImported { topic: None, .. } => "imported the APNs certificate".to_owned(),
        DomainVerified { domain } => format!("verified domain {domain}"),
        DomainChanged { before, after } => format!(
            "changed the domain from {} to {}",
            optional(before),
            optional(after)
        ),
        FileDownloaded {
            sha256,
            name: Some(name),
        } => format!("downloaded file {name} ({sha256})"),
        FileDownloaded { sha256, name: None } => format!("downloaded file {sha256}"),
        AuthSignedIn { provider } => format!("signed in through {provider}"),
        AuthSignInFailed { provider, .. } => {
            format!("failed to sign in through {provider}")
        }
        AuthSessionUsed {} => "used a session".to_owned(),
        AuthSessionRevoked {} => "revoked a session".to_owned(),
        AuthAccessDenied {
            permission: Some(permission),
            path,
        } => format!("requested {path}, which needs {permission}"),
        AuthAccessDenied {
            permission: None,
            path,
        } => format!("requested {path}"),
        HandoffConfirmed { handoff } => format!("confirmed {}", handoff_name(*handoff)),
        HandoffDenied { handoff } => format!("denied {}", handoff_name(*handoff)),
    }
}

fn optional(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("none")
}

pub(super) fn platform_name(platform: DevicePlatform) -> &'static str {
    match platform {
        DevicePlatform::Android => "android",
        DevicePlatform::Apple => "apple",
    }
}

fn handoff_name(kind: HandoffKind) -> &'static str {
    match kind {
        HandoffKind::Cli => "the CLI sign-in",
        HandoffKind::Android => "the Android enrollment",
    }
}

fn action_name(kind: DeviceActionKind) -> &'static str {
    match kind {
        DeviceActionKind::Sync => "sync",
        DeviceActionKind::Restart => "restart",
        DeviceActionKind::Shutdown => "shutdown",
        DeviceActionKind::Lock => "lock",
        DeviceActionKind::Wipe => "wipe",
        DeviceActionKind::Unenroll => "unenroll",
        DeviceActionKind::ClearPasscode => "clear_passcode",
        DeviceActionKind::EnableLostMode => "enable_lost_mode",
        DeviceActionKind::DisableLostMode => "disable_lost_mode",
        DeviceActionKind::PlayLostModeSound => "play_lost_mode_sound",
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use tear_pbt::gens::{Arbitrary, Gen};

    use super::*;

    #[derive(Debug, tear_pbt::Arbitrary)]
    struct Bag {
        kind: u8,
        actor: u8,
        outcome: u8,
        status: u8,
        text: String,
        other: String,
        maybe: Option<String>,
        count: u32,
        flag: bool,
        secs: i32,
        bits: u128,
    }

    impl Arbitrary for AuditEvent {
        fn arbitrary() -> Gen<Self> {
            Bag::arbitrary().map(event_from)
        }
    }

    fn event_from(bag: Bag) -> AuditEvent {
        let at = Timestamp::from_unix_timestamp(i64::from(bag.secs)).expect("in range");
        let origin = bag.flag.then(|| RequestOrigin {
            ip: IpAddress::new(address(bag.bits, bag.flag)),
            user_agent: bag.maybe.clone(),
            location: Some(Location {
                country: bag.maybe.clone(),
                region: None,
                city: Some(bag.text.clone()),
            }),
        });
        AuditEvent::new(
            AuditEventId::from_label(&bag.text),
            TenantId::from_label(&bag.other),
            at,
            actor_from(&bag),
            origin,
            outcome_from(&bag),
            data_from(&bag),
        )
    }

    fn address(bits: u128, v4: bool) -> IpAddr {
        if v4 {
            IpAddr::V4(Ipv4Addr::from(bits as u32))
        } else {
            IpAddr::V6(Ipv6Addr::from(bits))
        }
    }

    fn platform_from(bag: &Bag) -> DevicePlatform {
        if bag.flag {
            DevicePlatform::Android
        } else {
            DevicePlatform::Apple
        }
    }

    fn actor_from(bag: &Bag) -> AuditActor {
        match bag.actor % 3 {
            0 => AuditActor::Identity {
                provider: bag.other.clone(),
                subject: bag.text.clone(),
                email: bag
                    .maybe
                    .as_deref()
                    .and_then(|value| Email::parse(value).ok()),
                credential: Credential::ALL[usize::from(bag.kind) % Credential::ALL.len()],
                session: bag.flag.then(|| SessionHint::from_session_hash(&bag.other)),
            },
            1 => AuditActor::Device {
                device: DeviceId::from_label(&bag.text),
                platform: platform_from(bag),
            },
            _ => AuditActor::System {
                task: SystemTask::ALL[usize::from(bag.kind) % SystemTask::ALL.len()],
            },
        }
    }

    fn outcome_from(bag: &Bag) -> Outcome {
        match bag.outcome % 3 {
            0 => Outcome::Success,
            1 => Outcome::Failure {
                code: bag.text.clone(),
                message: bag.other.clone(),
            },
            _ => Outcome::Denied {
                reason: bag.other.clone(),
            },
        }
    }

    fn handoff_from(bag: &Bag) -> HandoffKind {
        if bag.flag {
            HandoffKind::Cli
        } else {
            HandoffKind::Android
        }
    }

    fn status_from(bag: &Bag) -> CommandStatus {
        match bag.status % 6 {
            0 => CommandStatus::Acknowledged,
            1 => CommandStatus::Error,
            2 => CommandStatus::CommandFormatError,
            3 => CommandStatus::NotNow,
            4 => CommandStatus::Idle,
            _ => CommandStatus::Other(format!("other {}", bag.other)),
        }
    }

    fn checkin_from(bag: &Bag) -> CheckinMessage {
        let text = bag.text.clone();
        match bag.status % 10 {
            0 => CheckinMessage::AppleAuthenticate,
            1 => CheckinMessage::AppleTokenUpdate,
            2 => CheckinMessage::AppleCheckOut,
            3 => CheckinMessage::AppleIdle,
            4 => CheckinMessage::AppleDeclarativeManagement { endpoint: text },
            5 => CheckinMessage::AppleUserAuthenticate,
            6 => CheckinMessage::AppleOther { message_type: text },
            7 => CheckinMessage::WindowsSync,
            8 => CheckinMessage::AndroidSync,
            _ => CheckinMessage::AndroidEvent { event: text },
        }
    }

    fn data_from(bag: &Bag) -> AuditData {
        let kind = AuditKind::ALL[usize::from(bag.kind) % AuditKind::ALL.len()];
        let device = DeviceId::from_label(&bag.text);
        let command = CommandId::from_label(&bag.other);
        let deployment = DeploymentId::from_label(&bag.other);
        let name = SecretName::parse(format!("s{}", bag.count % 1000)).expect("valid name");
        let version = SecretVersion::new(bag.count.max(1)).expect("positive version");
        let platform = platform_from(bag);
        let text = bag.text.clone();
        let other = bag.other.clone();
        let maybe = bag.maybe.clone();
        let issues = if bag.flag {
            vec![Issue::warning("access-no-role", "", text.clone())]
        } else {
            Vec::new()
        };
        let errors = vec![DeviceError {
            domain: maybe.clone(),
            code: Some(other.clone()),
            message: text.clone(),
        }];
        let changes = vec![DeclarationChange {
            identifier: text.clone(),
            server_token: maybe.clone(),
            active: Some(bag.flag),
            valid: None,
            reasons: errors.clone(),
        }];
        let failures = vec![SettingFailure {
            setting: text.clone(),
            code: maybe.clone(),
            message: other.clone(),
        }];
        let facts = vec![FactChange {
            name: text.clone(),
            before: maybe.clone(),
            after: Some(other.clone()),
        }];
        let action_type = DeviceActionType::Lock {
            message: maybe.clone(),
            phone_number: None,
        };
        let expires_at = Timestamp::from_unix_timestamp(i64::from(bag.secs)).ok();
        match kind {
            AuditKind::DeploymentCreated => AuditData::DeploymentCreated {
                deployment,
                message: maybe,
            },
            AuditKind::DeploymentCommitted => AuditData::DeploymentCommitted { deployment },
            AuditKind::DeploymentApproved => AuditData::DeploymentApproved {
                previous: maybe.as_ref().map(|_| deployment.clone()),
                deployment,
                forced: bag.flag,
                warnings: issues,
            },
            AuditKind::DeploymentApprovalRejected => AuditData::DeploymentApprovalRejected {
                deployment,
                warnings: issues,
            },
            AuditKind::DeploymentConfigRead => AuditData::DeploymentConfigRead { deployment },
            AuditKind::SecretVersionCreated => AuditData::SecretVersionCreated { name, version },
            AuditKind::SecretDeleted => AuditData::SecretDeleted { name },
            AuditKind::SecretRead => AuditData::SecretRead {
                name,
                version: maybe.as_ref().map(|_| version),
            },
            AuditKind::TenantCreated => AuditData::TenantCreated { name: text },
            AuditKind::TenantDeleted => AuditData::TenantDeleted {},
            AuditKind::TenantRestored => AuditData::TenantRestored {},
            AuditKind::TenantAllowanceChanged => AuditData::TenantAllowanceChanged {
                before: maybe,
                after: Some(other),
            },
            AuditKind::DeviceEnrolled => AuditData::DeviceEnrolled {
                device,
                platform,
                user: maybe,
            },
            AuditKind::DeviceUnenrolled => AuditData::DeviceUnenrolled {
                device,
                platform,
                reason: maybe,
            },
            AuditKind::DeviceDeleted => AuditData::DeviceDeleted { device },
            AuditKind::DeviceCheckin => AuditData::DeviceCheckin {
                device,
                platform,
                message: checkin_from(bag),
            },
            AuditKind::DeviceCommandDelivered => AuditData::DeviceCommandDelivered {
                device,
                command,
                request_type: text,
            },
            AuditKind::DeviceCommandResult => AuditData::DeviceCommandResult {
                device,
                command,
                request_type: maybe,
                status: status_from(bag),
                errors,
            },
            AuditKind::DeviceDeclarationStatus => {
                AuditData::DeviceDeclarationStatus { device, changes }
            }
            AuditKind::DeviceSync => AuditData::DeviceSync {
                device,
                platform,
                applied: bag.count,
                failures,
                facts,
            },
            AuditKind::DeviceActionCreated => AuditData::DeviceActionCreated {
                device,
                action: command,
                action_type,
            },
            AuditKind::DeviceActionCancelled => AuditData::DeviceActionCancelled {
                device,
                action: command,
            },
            AuditKind::DeviceActionPinRead => AuditData::DeviceActionPinRead {
                device,
                action: command,
            },
            AuditKind::ApnsRequestStarted => AuditData::ApnsRequestStarted {},
            AuditKind::ApnsCertificateImported => AuditData::ApnsCertificateImported {
                topic: maybe,
                expires_at,
            },
            AuditKind::DomainVerified => AuditData::DomainVerified { domain: text },
            AuditKind::DomainChanged => AuditData::DomainChanged {
                before: maybe,
                after: Some(other),
            },
            AuditKind::FileDownloaded => AuditData::FileDownloaded {
                sha256: Sha256::from_bytes(text.as_bytes()),
                name: maybe,
            },
            AuditKind::AuthSignedIn => AuditData::AuthSignedIn { provider: text },
            AuditKind::AuthSignInFailed => AuditData::AuthSignInFailed {
                provider: text,
                reason: other,
            },
            AuditKind::AuthSessionUsed => AuditData::AuthSessionUsed {},
            AuditKind::AuthSessionRevoked => AuditData::AuthSessionRevoked {},
            AuditKind::AuthAccessDenied => AuditData::AuthAccessDenied {
                permission: maybe,
                path: other,
            },
            AuditKind::HandoffConfirmed => AuditData::HandoffConfirmed {
                handoff: handoff_from(bag),
            },
            AuditKind::HandoffDenied => AuditData::HandoffDenied {
                handoff: handoff_from(bag),
            },
        }
    }

    #[tear_pbt::test]
    fn an_event_round_trips_through_json_with_its_kind_as_the_tag(event: AuditEvent) {
        let json = serde_json::to_value(&event).expect("serialise");
        assert_eq!(json["kind"], event.data.kind().as_str());
        let back: AuditEvent = serde_json::from_value(json).expect("deserialise");
        assert_eq!(back, event);
    }

    #[tear_pbt::test]
    fn a_summary_is_always_one_line(event: AuditEvent) {
        assert!(!event.summary.contains(['\n', '\r']));
    }

    #[tear_pbt::test]
    fn a_refused_sign_in_names_its_reason_once(provider: String, reason: String) {
        let reason = format!("<{}>", reason.replace(['<', '>'], ""));
        let data = AuditData::AuthSignInFailed {
            provider: provider.replace(['<', '>'], ""),
            reason: reason.clone(),
        };
        let actor = AuditActor::System {
            task: SystemTask::Purge,
        };
        let line = summary(
            &data,
            &actor,
            &Outcome::Denied {
                reason: reason.clone(),
            },
        );
        let shown = reason
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>();
        assert_eq!(line.matches(shown.trim_end()).count(), 1, "{line}");
    }

    #[tear_pbt::test]
    fn a_subject_without_an_email_is_shortened_to_a_recognisable_prefix(subject: String) {
        let actor = AuditActor::Identity {
            provider: "setup-secret".to_owned(),
            subject: subject.clone(),
            email: None,
            credential: Credential::Bearer,
            session: None,
        };
        let label = actor_label(&actor);
        let prefix: String = subject.chars().take(16).collect();
        assert!(label.starts_with(&prefix));
        assert!(label.chars().count() <= 16 + 8 + 1 + " (setup-secret)".len());
    }

    #[test]
    fn every_kind_round_trips_through_json() {
        for index in 0..AuditKind::ALL.len() {
            let bag = Bag {
                kind: u8::try_from(index).expect("kind index"),
                actor: 0,
                outcome: 1,
                status: 0,
                text: "text".to_owned(),
                other: "other".to_owned(),
                maybe: Some("maybe".to_owned()),
                count: 3,
                flag: true,
                secs: 1_800_000_000,
                bits: 7,
            };
            let event = event_from(bag);
            assert_eq!(event.data.kind(), AuditKind::ALL[index]);
            let json = serde_json::to_value(&event).expect("serialise");
            let back: AuditEvent = serde_json::from_value(json).expect("deserialise");
            assert_eq!(back, event);
        }
    }

    #[tear_pbt::test]
    fn a_session_hint_is_a_short_prefix_of_the_hash(hash: String) {
        let hint = SessionHint::from_session_hash(&hash);
        assert!(hash.starts_with(hint.as_str()));
        assert!(hint.as_str().chars().count() <= 12);
    }

    #[test]
    fn every_kind_parses_back_from_its_name() {
        for kind in AuditKind::ALL {
            assert_eq!(AuditKind::parse(kind.as_str()), Some(*kind));
        }
        assert_eq!(AuditKind::parse("deployment"), None);
    }
}
