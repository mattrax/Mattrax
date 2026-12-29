//! Devices (05): each tenant lists the devices the model holds, on both
//! platforms, in the states the model expects and recorded against the
//! the person who confirmed it or nobody; every device's actions finished as it carried them out.

use std::collections::{BTreeMap, BTreeSet};

use crate::base::failure::{Auth, Failure, expect};
use crate::base::people::Role;
use crate::world::World;
use http::Method;
use mttx_depot::CommandState;
use mttx_domain::{DeviceActionKind, DevicePlatform, DeviceState, still_managed};
use serde_json::Value;

impl World {
    /// The devices each tenant lists match the model on both platforms: the same
    /// IDs in the same states, recorded against the person who confirmed or nobody, checked
    /// in when the model says so, with an unenroll in progress for every
    /// unenrolling device, at most one pending action of each kind per device,
    /// and every completed action carried out exactly once. Each Apple device's
    /// declaration items list every identifier once, and each one fetches back
    /// under the listed token.
    pub(super) async fn check_devices(&mut self, replica: usize) -> Result<(), Failure> {
        if self.apple.apns.total() > 0 {
            self.env.cover("apple-pushed");
        }
        let mut wake_failed = Vec::new();
        for tenant in 0..self.env.tenant_count() {
            let model = &self.env.tenant(tenant);
            if !model.live() {
                continue;
            }
            let Some(admin) = model.active_access().and_then(|access| {
                access
                    .iter()
                    .find(|(_, role)| **role == Role::Administrator)
                    .map(|(actor, _)| *actor)
            }) else {
                continue;
            };
            let Some(credential) = self.env.first_credential(admin) else {
                continue;
            };
            let mut listed = BTreeMap::new();
            for platform in ["android", "apple"] {
                let reply = self
                    .env
                    .call(
                        &self.services.fake,
                        replica,
                        Method::GET,
                        &format!(
                            "/api/v1/tenants/{}/devices?platform={platform}&limit=100",
                            model.id
                        ),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&reply, "devices-agree", |status| status == 200)?;
                for item in reply
                    .body
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let (Some(id), Some(state)) = (
                        item.get("id").and_then(Value::as_str),
                        item.get("state").and_then(Value::as_str),
                    ) {
                        listed.insert(id.to_owned(), state.to_owned());
                    }
                }
            }
            let expected: BTreeMap<String, String> = model
                .devices
                .iter()
                .filter_map(|device| {
                    device
                        .server()
                        .map(|server| (server.id.clone(), server.state.as_str().to_owned()))
                })
                .collect();
            if listed != expected {
                return Err(Failure::new(
                    "devices-agree",
                    format!(
                        "replica {replica} lists devices {listed:?} in {}, the model has {expected:?}",
                        model.id
                    ),
                ));
            }
            for (index, device) in model.devices.iter().enumerate() {
                let Some(server) = device.server() else {
                    if !device.actions.is_empty() {
                        return Err(Failure::new(
                            "devices-agree",
                            format!(
                                "a device with no server row holds {} actions",
                                device.actions.len()
                            ),
                        ));
                    }
                    continue;
                };
                if device.kind() == DevicePlatform::Apple && device.reachable(self.env.now_unix()) {
                    self.apple
                        .declarations_agree(&self.env, replica, device)
                        .await?;
                }
                let detail = self
                    .env
                    .call(
                        &self.services.fake,
                        replica,
                        Method::GET,
                        &format!("/api/v1/tenants/{}/devices/{}", model.id, server.id),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&detail, "devices-agree", |status| status == 200)?;
                let user = detail
                    .body
                    .get("user")
                    .filter(|user| !user.is_null())
                    .and_then(|user| user.get("email"))
                    .and_then(Value::as_str);
                let expected_user = server.user.map(|actor| actor.email().to_string());
                if user != expected_user.as_deref() {
                    return Err(Failure::new(
                        "device-user",
                        format!(
                            "device {} is recorded against {user:?}, the model expects {expected_user:?}",
                            server.id
                        ),
                    ));
                }
                let checked_in = detail
                    .body
                    .get("last_check_in_at")
                    .is_some_and(|at| !at.is_null());
                if checked_in != server.checked_in {
                    return Err(Failure::new(
                        "check-in",
                        format!(
                            "device {} shows last_check_in_at {:?}, the model says checked in: {}",
                            server.id,
                            detail.body.get("last_check_in_at"),
                            server.checked_in
                        ),
                    ));
                }
                let actions = self
                    .env
                    .call(
                        &self.services.fake,
                        replica,
                        Method::GET,
                        &format!(
                            "/api/v1/tenants/{}/devices/{}/actions?limit=100",
                            model.id, server.id
                        ),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&actions, "devices-agree", |status| status == 200)?;
                let items: Vec<&Value> = actions
                    .body
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .collect();
                if server.state == DeviceState::Unenrolling {
                    let in_progress = items.iter().any(|action| {
                        action
                            .get("type")
                            .and_then(Value::as_str)
                            .and_then(DeviceActionKind::parse)
                            .is_some_and(|kind| DeviceActionKind::LIFECYCLE.contains(&kind))
                            && !action
                                .get("state")
                                .and_then(Value::as_str)
                                .and_then(CommandState::parse)
                                .is_some_and(CommandState::is_terminal)
                    });
                    if !in_progress {
                        return Err(Failure::new(
                            "unenroll-in-progress",
                            format!(
                                "device {} is unenrolling in {} with no unenroll or wipe action in progress",
                                server.id, model.id
                            ),
                        ));
                    }
                }
                let mut pending = BTreeSet::new();
                for action in &items {
                    let Some(kind) = action.get("type").and_then(Value::as_str) else {
                        continue;
                    };
                    let terminal = action
                        .get("state")
                        .and_then(Value::as_str)
                        .and_then(CommandState::parse)
                        .is_some_and(CommandState::is_terminal);
                    if !terminal && !pending.insert(kind) {
                        return Err(Failure::new(
                            "one-pending-action",
                            format!(
                                "device {} holds two pending {kind} actions in {}",
                                server.id, model.id
                            ),
                        ));
                    }
                }
                for action in items {
                    let (Some(action_id), Some(kind)) = (
                        action.get("id").and_then(Value::as_str),
                        action.get("type").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    let set = |field: &str| action.get(field).is_some_and(|at| !at.is_null());
                    if device.kind() == DevicePlatform::Apple
                        && kind == DeviceActionKind::Sync.as_str()
                    {
                        if set("failed_at")
                            && device
                                .actions
                                .iter()
                                .any(|model| model.id == action_id && model.pending())
                        {
                            wake_failed.push((tenant, index, action_id.to_owned()));
                        }
                        continue;
                    }
                    if set("completed_at") && !set("failed_at") {
                        let executed = device.executions().get(action_id).copied().unwrap_or(0);
                        if executed != 1 {
                            return Err(Failure::new(
                                "one-action-one-execution",
                                format!(
                                    "{kind} action {action_id} completed after the device carried it out {executed} times"
                                ),
                            ));
                        }
                    }
                }
                let removable = detail.body.get("removable").and_then(Value::as_bool);
                let expected = !still_managed(device.kind(), server.state);
                if removable != Some(expected) {
                    return Err(Failure::new(
                        "device-removable",
                        format!(
                            "device {} is reported removable {removable:?}, the model says removable: {expected} in {:?}",
                            server.id, server.state
                        ),
                    ));
                }
                if removable == Some(false) {
                    let refused = self
                        .env
                        .call(
                            &self.services.fake,
                            replica,
                            Method::DELETE,
                            &format!("/api/v1/tenants/{}/devices/{}", model.id, server.id),
                            Auth::Bearer(credential),
                            None,
                        )
                        .await?;
                    expect(&refused, "device-still-managed", |status| status == 409)?;
                    if refused.body.get("code").and_then(Value::as_str)
                        != Some("device-still-managed")
                    {
                        return Err(Failure::new(
                            "device-still-managed",
                            format!("device {} was refused with {}", server.id, refused.body),
                        ));
                    }
                }
            }
        }
        for (tenant, index, action_id) in wake_failed {
            if let Some(action) = self.env.tenant_mut(tenant).devices[index]
                .actions
                .iter_mut()
                .find(|action| action.id == action_id)
            {
                action.state = CommandState::Failed;
            }
            self.env.cover("apple-sync-wake-failed");
        }
        Ok(())
    }
}
