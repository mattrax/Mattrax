//! Stored state is a machine state, and transitions are legal (14); deleted
//! tenants are gone.

use crate::base::failure::{Auth, Failure};
use crate::base::people::Actor;
use crate::world::World;
use http::Method;
use mttx_config_schema::{PolicyPlatform, ResolvedConfig};
use mttx_depot::ObjectKind;
use mttx_depot::{Depot, Device, DeviceActionRecord, DeviceListFilter, Page, Platform};
use mttx_domain::{CommandKind, DeploymentId, DeviceActionKind, TenantId};

impl World {
    /// A deleted or purged tenant is gone for everyone: it answers no one and
    /// lists for no one.
    pub(crate) async fn check_gone(&self, replica: usize, tenant: usize) -> Result<(), Failure> {
        let model = &self.env.tenants[tenant];
        for actor in Actor::ALL {
            let Some(credential) = self.first_credential(actor) else {
                continue;
            };
            let reply = self
                .call(
                    replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{}", model.id),
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            if reply.status != 404 && reply.status != 403 {
                return Err(Failure::new(
                    "deleted-is-gone",
                    format!(
                        "deleted tenant {} answered {actor:?} with {} {}",
                        model.id, reply.status, reply.body
                    ),
                ));
            }
        }
        Ok(())
    }

    pub(crate) async fn check_core(&mut self) -> Result<(), Failure> {
        let observed = std::mem::take(&mut *self.env.observed.borrow_mut());
        if let Some(illegal) = observed.iter().find(|transition| !transition.legal) {
            return Err(Failure::new(
                "legal-transitions",
                format!(
                    "{} moved {:?}, which its transitions table doesn't allow",
                    illegal.machine, illegal.row
                ),
            ));
        }
        if !observed.is_empty() {
            self.env.coverage.insert("transitions-observed");
        }
        let devices = self.stored_devices().await?;
        check_acknowledged_actions(&devices)?;
        self.check_deployment_manifests().await
    }

    /// Every device of every tenant with its actions, read through the depot's typed
    /// API. A stored row that doesn't read back as its record fails here.
    async fn stored_devices(&self) -> Result<Vec<(Device, Vec<DeviceActionRecord>)>, Failure> {
        let depot = &self.env.shared.depot;
        let fail =
            |error: mttx_depot::Error| Failure::new("stored-states-parse", error.to_string());
        let mut rows = Vec::new();
        for tenant in depot.tenant_list(true).await.map_err(fail)? {
            let mut cursor = None;
            loop {
                let page = depot
                    .device_list_all(
                        &tenant.id,
                        DeviceListFilter {
                            platform: None,
                            mode: None,
                            state: None,
                            search: None,
                            limit: 100,
                            cursor,
                        },
                    )
                    .await
                    .map_err(fail)?;
                for device in page.items {
                    let actions = depot
                        .device_command_list(&tenant.id, &device.id)
                        .await
                        .map_err(fail)?;
                    rows.push((device, actions));
                }
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
        }
        Ok(rows)
    }

    /// A deployment records an Android manifest and an Apple bundle exactly when its
    /// stored configuration has policies of that platform.
    async fn check_deployment_manifests(&self) -> Result<(), Failure> {
        let fail = |message: String| Failure::new("deployment-manifests", message);
        let depot = &self.env.shared.depot;
        for tenant in depot
            .tenant_list(true)
            .await
            .map_err(|error| fail(error.to_string()))?
        {
            let ids = deployment_ids(depot, &tenant.id)
                .await
                .map_err(|error| fail(error.to_string()))?;
            for id in ids {
                let artefacts = depot
                    .deployment_artefacts(&tenant.id, &id)
                    .await
                    .map_err(|error| fail(error.to_string()))?
                    .ok_or_else(|| {
                        fail(format!(
                            "deployment {id} of tenant {} is missing",
                            tenant.id.as_str()
                        ))
                    })?;
                let key = mttx_api_backend::deploy::keys::object_key(
                    &tenant.id,
                    ObjectKind::Config,
                    &artefacts.config,
                );
                let bytes = self
                    .env
                    .shared
                    .storage
                    .get(&key)
                    .await
                    .map_err(|error| fail(error.to_string()))?
                    .ok_or_else(|| {
                        fail(format!(
                            "the configuration of deployment {id} of tenant {} is missing",
                            tenant.id.as_str()
                        ))
                    })?;
                let config: ResolvedConfig =
                    serde_json::from_slice(&bytes).map_err(|error| fail(error.to_string()))?;
                let has_android = config.has_policies(PolicyPlatform::Android);
                let has_apple = config.has_policies(PolicyPlatform::Apple);
                let manifest = artefacts.android_manifest.is_some();
                let bundle = artefacts.apple_bundle.is_some();
                if has_android != manifest || has_apple != bundle {
                    return Err(fail(format!(
                        "deployment {id} of tenant {} has an Android manifest: {manifest} and an Apple bundle: {bundle}, but its Android policies: {has_android} and Apple policies: {has_apple}",
                        tenant.id.as_str()
                    )));
                }
            }
        }
        Ok(())
    }
}

pub(crate) async fn deployment_ids(
    depot: &Depot,
    tenant: &TenantId,
) -> Result<Vec<DeploymentId>, mttx_depot::Error> {
    let mut ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = depot
            .deployment_list(
                &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsRead>(tenant),
                Page { limit: 100, cursor },
            )
            .await?;
        ids.extend(page.items.iter().map(|deployment| deployment.id.clone()));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => {
                ids.sort();
                return Ok(ids);
            }
        }
    }
}

/// Every action a device acknowledges was sent to it first, and its kind is one
/// its platform is sent: a command, or for Apple a sync push.
fn check_acknowledged_actions(
    devices: &[(Device, Vec<DeviceActionRecord>)],
) -> Result<(), Failure> {
    for (device, actions) in devices {
        for action in actions
            .iter()
            .filter(|action| action.acknowledged_at.is_some())
        {
            let sent_to_platform = match (&device.platform, action.action_type) {
                (Platform::Android(_), CommandKind::Action(kind)) => {
                    DeviceActionKind::ANDROID.contains(&kind)
                }
                (Platform::Apple(_), CommandKind::Action(kind)) => {
                    kind == DeviceActionKind::Sync || DeviceActionKind::APPLE.contains(&kind)
                }
                (Platform::Apple(_), CommandKind::DeviceInformation) => true,
                (Platform::Android(_), CommandKind::DeviceInformation) => false,
            };
            let delivered = action.delivered_at.is_some();
            if !delivered || !sent_to_platform {
                let platform = match device.platform {
                    Platform::Android(_) => "android",
                    Platform::Apple(_) => "apple",
                };
                return Err(Failure::new(
                    "acknowledged-sent",
                    format!(
                        "action {} ({:?}) on {platform} device {} was acknowledged, delivered: {delivered}, sent to its platform: {sent_to_platform}",
                        action.id, action.action_type, device.id
                    ),
                ));
            }
        }
    }
    Ok(())
}
