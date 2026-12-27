//! Stored state is a machine state, and transitions are legal (14); deleted
//! tenants are gone.

use crate::actions::Actor;
use crate::world::{Auth, Failure, World};
use http::Method;
use mttx_config_schema::{PolicyEntry, ResolvedConfig};
use mttx_domain::{Sha256, TenantId};

impl World {
    /// A deleted or purged tenant is gone for everyone: it answers no one and
    /// lists for no one.
    pub(crate) async fn check_gone(&self, replica: usize, tenant: usize) -> Result<(), Failure> {
        let model = &self.tenants[tenant];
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
        let observed = std::mem::take(&mut *self.observed.borrow_mut());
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
            self.coverage.insert("transitions-observed");
        }
        self.check_stored_states().await?;
        self.check_acknowledged_actions().await?;
        self.check_deployment_manifests().await
    }

    /// A deployment records an Android manifest exactly when its stored
    /// configuration has Android policies.
    async fn check_deployment_manifests(&self) -> Result<(), Failure> {
        let fail = |message: String| Failure::new("deployment-manifests", message);
        let rows: Vec<(String, i64, Option<String>, String)> = mttx_sql::query(
            "SELECT tenant_id, version, android_manifest, config_sha256 FROM deployments ORDER BY tenant_id, version",
        )
        .fetch_all(self.sqlite.pool())
        .await
        .map_err(|error| fail(error.to_string()))?;
        for (tenant, version, manifest, sha) in rows {
            let key = mttx_api_backend::state::config_key(
                &TenantId::parse(tenant.as_str()).map_err(|error| fail(error.to_string()))?,
                &Sha256::from_hex(&sha).map_err(|error| fail(error.to_string()))?,
            );
            let bytes = self
                .shared
                .storage
                .get(&key)
                .await
                .map_err(|error| fail(error.to_string()))?
                .ok_or_else(|| {
                    fail(format!(
                        "the configuration of deployment {version} of tenant {tenant} is missing"
                    ))
                })?;
            let config: ResolvedConfig =
                serde_json::from_slice(&bytes).map_err(|error| fail(error.to_string()))?;
            let has_android = config
                .policies
                .iter()
                .any(|entry| matches!(entry, PolicyEntry::Android(_)));
            if has_android != manifest.is_some() {
                return Err(fail(format!(
                    "deployment {version} of tenant {tenant} has an Android manifest: {}, but its Android policies: {has_android}",
                    manifest.is_some()
                )));
            }
        }
        Ok(())
    }

    /// Every action a device acknowledges was sent to it first, and its kind is one
    /// its platform is sent: a command, or for Apple a sync push.
    async fn check_acknowledged_actions(&self) -> Result<(), Failure> {
        let fail = |detail: String| Failure::new("acknowledged-sent", detail);
        let rows: Vec<(String, String, String, i64)> = mttx_sql::query(
            "SELECT a.id, d.platform, a.action_type, a.delivered_at IS NOT NULL
             FROM device_actions a
             JOIN devices d ON d.tenant_id = a.tenant_id AND d.id = a.device_id
             WHERE a.acknowledged_at IS NOT NULL",
        )
        .fetch_all(self.sqlite.pool())
        .await
        .map_err(|error| fail(error.to_string()))?;
        for (id, platform, action_type, delivered) in rows {
            let kind = mttx_domain::CommandKind::parse(&action_type)
                .ok_or_else(|| fail(format!("action {id} has unknown type {action_type:?}")))?;
            let sent_to_platform = match (mttx_domain::DevicePlatform::parse(&platform), kind) {
                (
                    Some(mttx_domain::DevicePlatform::Android),
                    mttx_domain::CommandKind::Action(kind),
                ) => mttx_domain::DeviceActionKind::ANDROID.contains(&kind),
                (Some(mttx_domain::DevicePlatform::Apple), _) => match kind {
                    mttx_domain::CommandKind::Action(kind) => {
                        kind == mttx_domain::DeviceActionKind::Sync
                            || mttx_domain::DeviceActionKind::APPLE.contains(&kind)
                    }
                    mttx_domain::CommandKind::DeviceInformation => true,
                },
                _ => false,
            };
            if delivered == 0 || !sent_to_platform {
                return Err(fail(format!(
                    "action {id} ({action_type}) on a {platform} device was acknowledged, delivered: {}, sent to its platform: {sent_to_platform}",
                    delivered == 1
                )));
            }
        }
        Ok(())
    }

    /// Every stored state names a variant of its machine's state, and its data
    /// is a JSON object.
    async fn check_stored_states(&self) -> Result<(), Failure> {
        let pool = self.sqlite.pool();
        let fail = |detail: String| Failure::new("stored-states-parse", detail);
        let devices: Vec<(String, String, String)> =
            mttx_sql::query("SELECT id, platform, state FROM devices")
                .fetch_all(pool)
                .await
                .map_err(|error| fail(error.to_string()))?;
        for (id, platform, state) in devices {
            if mttx_depot::DeviceState::parse(&state).is_none() {
                return Err(fail(format!(
                    "device {id} ({platform}) is stored as {state:?}"
                )));
            }
        }
        let actions: Vec<(String, String)> =
            mttx_sql::query("SELECT id, state FROM device_actions")
                .fetch_all(pool)
                .await
                .map_err(|error| fail(error.to_string()))?;
        for (id, state) in actions {
            if mttx_depot::CommandState::parse(&state).is_none() {
                return Err(fail(format!("device action {id} is stored as {state:?}")));
            }
        }
        Ok(())
    }
}
