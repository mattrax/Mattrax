//! The world's model of each tenant: its deployments, devices and queued actions, as the server must hold them. Pure data and the transitions that record what the server did.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use android_dm_protocol::EnrollmentCompleteResponse;
use apple_certs::{Certificate, PrivateKey};
use mttx_depot::CommandState;
use mttx_domain::{DeploymentId, DeviceActionKind, DevicePlatform, DeviceState, TenantId};
use mttx_testkit::DeviceKey;

use crate::access::grants::Extras;
use crate::access::people::{Actor, Role};

/// The world's own record of what each tenant should look like.
#[derive(Clone, Debug)]
pub(crate) struct TenantModel {
    pub id: TenantId,
    /// The actor its genesis made administrator. Every generated
    /// configuration keeps them one.
    pub creator: Actor,
    /// Whose creation grant created it, as the server must record.
    pub created_by: CreatedBy,
    pub deployments: Vec<DeploymentModel>,
    /// Drafts the world abandoned, which may still be committed until they expire.
    pub drafts: Vec<DraftModel>,
    pub active: Option<u32>,
    pub devices: Vec<DeviceModel>,
    /// When the tenant was soft-deleted, in Unix seconds.
    pub deleted_at: Option<i64>,
    /// Whether a purge removed it for good.
    pub purged: bool,
    /// Whether it holds `example.test` as its domain.
    pub domain: bool,
}

impl TenantModel {
    /// A tenant whose genesis grants `creator` administrator, created with a
    /// grant from `created_by`.
    pub fn genesis(
        id: TenantId,
        deployment: DeploymentId,
        creator: Actor,
        created_by: CreatedBy,
    ) -> Self {
        Self {
            id,
            creator,
            created_by,
            deployments: vec![DeploymentModel {
                version: 1,
                id: Some(deployment),
                access: BTreeMap::from([(creator, Role::Administrator)]),
                android: false,
                max_devices: None,
                extras: Extras::default(),
            }],
            drafts: Vec::new(),
            active: Some(1),
            devices: Vec::new(),
            deleted_at: None,
            purged: false,
            domain: false,
        }
    }

    /// Whether the tenant is live: neither deleted nor purged.
    pub fn live(&self) -> bool {
        self.deleted_at.is_none() && !self.purged
    }

    /// How many of the tenant's devices run on `platform`.
    pub fn platform_count(&self, platform: DevicePlatform) -> usize {
        self.devices
            .iter()
            .filter(|device| device.kind() == platform)
            .count()
    }

    /// The index in `devices` of the `device`th device on `platform`, counting
    /// modulo how many there are, or `None` when there are none.
    pub fn device_index(&self, platform: DevicePlatform, device: usize) -> Option<usize> {
        let indices: Vec<usize> = self
            .devices
            .iter()
            .enumerate()
            .filter(|(_, model)| model.kind() == platform)
            .map(|(index, _)| index)
            .collect();
        (!indices.is_empty()).then(|| indices[device % indices.len()])
    }
}

impl TenantModel {
    /// The deployment that's active, if any.
    pub fn active_deployment(&self) -> Option<&DeploymentModel> {
        self.deployment(self.active?)
    }

    /// The access the active configuration grants, if there is one.
    pub fn active_access(&self) -> Option<&BTreeMap<Actor, Role>> {
        self.deployment(self.active?)
            .map(|deployment| &deployment.access)
    }

    pub fn version_of(&self, id: &str) -> Option<u32> {
        self.deployments
            .iter()
            .find(|deployment| {
                deployment
                    .id
                    .as_ref()
                    .is_some_and(|known| known.as_str() == id)
            })
            .map(|deployment| deployment.version)
    }

    pub fn deployment(&self, version: u32) -> Option<&DeploymentModel> {
        self.deployments
            .iter()
            .find(|deployment| deployment.version == version)
    }

    pub fn deployment_by_id(&self, id: &DeploymentId) -> Option<&DeploymentModel> {
        self.deployments
            .iter()
            .find(|deployment| deployment.id.as_ref() == Some(id))
    }

    pub fn deployment_id(&self, version: u32) -> Option<DeploymentId> {
        self.deployment(version)?.id.clone()
    }

    pub fn approval_target(&self, version: u32) -> DeploymentId {
        self.deployment_id(version)
            .unwrap_or_else(|| DeploymentId::from_label(&format!("dpl_unknown{version}")))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DeploymentModel {
    pub version: u32,
    pub id: Option<DeploymentId>,
    pub access: BTreeMap<Actor, Role>,
    /// Whether the configuration turns on Android enrollment. Genesis doesn't.
    pub android: bool,
    pub max_devices: Option<u32>,
    pub extras: Extras,
}

/// A device as the server holds it, and as the simulated client lives it.
#[derive(Clone, Debug)]
pub(crate) struct DeviceModel {
    /// The server's row. A device holding only the certificate its maker built
    /// in has none.
    pub server: Option<ServerDevice>,
    /// The client's own facts, which differ by platform.
    pub platform: Platform,
    /// Actions queued for it, by the server's ID, and where each is.
    pub actions: Vec<ActionModel>,
}

/// The server's row for a device.
#[derive(Clone, Debug)]
pub(crate) struct ServerDevice {
    pub id: String,
    pub state: DeviceState,
    /// The person it's recorded against, or `None` for a shared device.
    pub user: Option<Actor>,
    /// Whether the server holds a last check-in time for it.
    pub checked_in: bool,
}

/// What the simulated client holds, by platform.
#[derive(Clone, Debug)]
pub(crate) enum Platform {
    Android(AndroidDevice),
    Apple(AppleDevice),
}

/// An Android device's client-side state.
#[derive(Clone, Debug)]
pub(crate) struct AndroidDevice {
    pub key: DeviceKey,
    pub enrolled: EnrollmentCompleteResponse,
    /// The last envelope sequence number the device used.
    pub sequence: u64,
    /// Acknowledgements the device sends with its next sync.
    pub acks: Vec<android_dm_protocol::CommandAck>,
    /// How many times the device executed each command, by ID.
    pub executed: BTreeMap<String, u32>,
    /// The agent crashed after its completion committed and abandoned the
    /// enrollment, deleting its key: the server keeps a device nobody drives.
    pub abandoned: bool,
}

/// An action queued on a device.
#[derive(Clone, Debug)]
pub(crate) struct ActionModel {
    pub id: String,
    pub kind: DeviceActionKind,
    pub state: CommandState,
}

impl ActionModel {
    /// Neither completed, failed nor cancelled.
    pub(crate) fn pending(&self) -> bool {
        !self.state.is_terminal()
    }
}

impl DeviceModel {
    /// The platform this device runs on.
    pub(crate) fn kind(&self) -> DevicePlatform {
        match self.platform {
            Platform::Android(_) => DevicePlatform::Android,
            Platform::Apple(_) => DevicePlatform::Apple,
        }
    }

    /// The server's lifecycle state, or `None` without a row.
    pub(crate) fn state(&self) -> Option<DeviceState> {
        self.server.as_ref().map(|server| server.state)
    }

    /// The server's row, if it has one.
    pub(crate) fn server(&self) -> Option<&ServerDevice> {
        self.server.as_ref()
    }

    /// The server's row, if it has one, for changing.
    pub(crate) fn server_mut(&mut self) -> Option<&mut ServerDevice> {
        self.server.as_mut()
    }

    /// Whether the server holds the device as unenrolled: it left management.
    pub(crate) fn unenrolled(&self) -> bool {
        self.state() == Some(DeviceState::Unenrolled)
    }

    /// Whether the device counts toward its tenant's device limit. Android
    /// devices count while enrolled or unenrolling, as the depot counts them.
    pub(crate) fn counted(&self) -> bool {
        match (self.kind(), self.state()) {
            (_, None) => false,
            (DevicePlatform::Android, Some(state)) => {
                matches!(state, DeviceState::Enrolled | DeviceState::Unenrolling)
            }
            (DevicePlatform::Apple, Some(state)) => state.is_active(),
        }
    }

    /// The device's Android client state. Panics on an Apple device.
    pub(crate) fn android(&self) -> &AndroidDevice {
        match &self.platform {
            Platform::Android(android) => android,
            Platform::Apple(_) => panic!("an Apple device was read as Android"),
        }
    }

    /// The device's Android client state, for changing. Panics on an Apple device.
    pub(crate) fn android_mut(&mut self) -> &mut AndroidDevice {
        match &mut self.platform {
            Platform::Android(android) => android,
            Platform::Apple(_) => panic!("an Apple device was changed as Android"),
        }
    }

    /// The device's Apple client state. Panics on an Android device.
    pub(crate) fn apple(&self) -> &AppleDevice {
        match &self.platform {
            Platform::Apple(apple) => apple,
            Platform::Android(_) => panic!("an Android device was read as Apple"),
        }
    }

    /// The device's Apple client state, for changing. Panics on an Android device.
    pub(crate) fn apple_mut(&mut self) -> &mut AppleDevice {
        match &mut self.platform {
            Platform::Apple(apple) => apple,
            Platform::Android(_) => panic!("an Android device was changed as Apple"),
        }
    }

    /// How many times the device carried out each command, by command ID.
    pub(crate) fn executions(&self) -> &BTreeMap<String, u32> {
        match &self.platform {
            Platform::Android(android) => &android.executed,
            Platform::Apple(apple) => &apple.executions,
        }
    }
}

/// A draft the world abandoned, which is waiting to be committed or to expire.
#[derive(Clone, Debug)]
pub(crate) struct DraftModel {
    pub id: DeploymentId,
    /// When the server created it, in Unix seconds.
    pub created: i64,
    /// What the model records if the draft is committed.
    pub deployment: DeploymentModel,
}

/// Who a tenant's creation recorded as its creator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreatedBy {
    /// The operator's setup secret.
    Secret,
    /// The actor's Mattrax account.
    Account(Actor),
}

/// One simulated Apple device's client facts: what the device holds and
/// carries out. The server's row is on the device model.
#[derive(Clone)]
pub(crate) struct AppleDevice {
    pub(crate) udid: String,
    pub(crate) serial: String,
    pub(crate) push_token: Vec<u8>,
    /// What the device answers to `IsSupervised`.
    pub(crate) hardware_supervised: bool,
    /// The identity its maker built in, which signs Profile Service attributes.
    pub(crate) identity: Certificate,
    pub(crate) scep_key: PrivateKey,
    /// The certificate SCEP issued, which signs every MDM request.
    pub(crate) certificate: Certificate,
    /// Whether the server holds the device's push token: a TokenUpdate since
    /// it last authenticated.
    pub(crate) registered_push: bool,
    /// The supervision the server learned from DeviceInformation.
    pub(crate) supervised: Option<bool>,
    /// How many times the device carried out each command, by command UUID.
    pub(crate) executions: BTreeMap<String, u32>,
    /// It sent CheckOut, so the server revoked its certificate.
    pub(crate) checked_out: bool,
}

impl fmt::Debug for AppleDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppleDevice")
            .field("udid", &self.udid)
            .finish_non_exhaustive()
    }
}

impl TenantModel {
    pub(crate) fn record_deployment(&mut self, id: DeploymentId, deployment: &DeploymentModel) {
        if self.deployment_by_id(&id).is_none() {
            let version = self
                .deployments
                .iter()
                .map(|deployment| deployment.version)
                .max()
                .unwrap_or(0)
                + 1;
            self.deployments.push(DeploymentModel {
                version,
                id: Some(id),
                ..deployment.clone()
            });
        }
    }

    pub(crate) fn role(&self, actor: Actor) -> Option<Role> {
        if !self.live() {
            return None;
        }
        self.active_access()
            .and_then(|access| access.get(&actor))
            .copied()
    }

    pub(crate) fn administrators(&self) -> BTreeSet<Actor> {
        Actor::ALL
            .into_iter()
            .filter(|actor| matches!(self.role(*actor), Some(Role::Administrator)))
            .collect()
    }
}
