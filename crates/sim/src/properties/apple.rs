//! Apple devices and commands (05): single-use enrollment, command delivery
//! and check-out.

use crate::actions::{Actor, Role};
use crate::apple::{AppleActionKind, AppleDevice, REPUSH_SECONDS, Raw, failure};
use crate::world::{Auth, Failure, World, expect};
use http::Method;
use serde_json::Value;
use std::collections::BTreeMap;

/// A check-in from a device the server holds no record for is answered only
/// for Authenticate: any other message is refused as an unknown device.
pub(crate) fn judge_unrecorded_checkin(
    device: &AppleDevice,
    message_type: &str,
    reply: &Raw,
) -> Result<(), Failure> {
    if device.id.is_some() || message_type == "Authenticate" {
        return Ok(());
    }
    if reply.status != 400 || reply.code().as_deref() != Some("unknown-device") {
        return Err(failure(
            "unknown-device",
            format!(
                "a device with no record sent {message_type}, answered {}",
                reply.describe()
            ),
        ));
    }
    Ok(())
}

impl World {
    /// Properties after every step, for every tenant with Apple devices the
    /// server holds:
    /// - devices agree: the server lists exactly the model's Apple devices,
    ///   each in the state the model expects and recorded against the right
    ///   person, which also means one device per UDID;
    /// - one action, one execution: a completed action was carried out by the
    ///   device exactly once;
    /// - declarations agree: each device's declaration items list every
    ///   identifier once, and each one fetches back under the listed token.
    pub(crate) async fn check_apple(&mut self) -> Result<(), Failure> {
        if self.apple.apns.total() > 0 {
            self.coverage.insert("apple-pushed");
        }
        let replica = self.steps % self.replicas.len();
        let mut wake_failed = Vec::new();
        for (&tenant, devices) in &self.apple.devices {
            if !self.tenants[tenant].live() || devices.iter().all(|device| device.id.is_none()) {
                continue;
            }
            let model = &self.tenants[tenant];
            let Some(admin) = model.active_access().and_then(|access| {
                access
                    .iter()
                    .find(|(_, role)| **role == Role::Administrator)
                    .map(|(actor, _)| *actor)
            }) else {
                continue;
            };
            let Some(credential) = self.first_credential(admin) else {
                continue;
            };
            let reply = self
                .call(
                    replica,
                    Method::GET,
                    &format!(
                        "/api/v1/tenants/{}/devices?platform=apple&limit=100",
                        model.id
                    ),
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            expect(&reply, "devices-agree", |status| status == 200)?;
            let listed: BTreeMap<String, String> = reply
                .body
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    Some((
                        item.get("id")?.as_str()?.to_owned(),
                        item.get("state")?.as_str()?.to_owned(),
                    ))
                })
                .collect();
            let expected: BTreeMap<String, String> = devices
                .iter()
                .filter_map(|device| Some((device.id.clone()?, device.state.wire()?.to_owned())))
                .collect();
            if listed != expected {
                return Err(failure(
                    "devices-agree",
                    format!(
                        "replica {replica} lists Apple devices {listed:?} in {}, the model has {expected:?}",
                        model.id
                    ),
                ));
            }
            for (index, device) in devices.iter().enumerate() {
                let Some(device_id) = &device.id else {
                    continue;
                };
                if !device.removed && !device.expired(self.now_unix()) {
                    self.declarations_agree(replica, device).await?;
                }
                let detail = self
                    .call(
                        replica,
                        Method::GET,
                        &format!("/api/v1/tenants/{}/devices/{device_id}", model.id),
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
                let expected_user = device.user.map(Actor::email);
                if user != expected_user.as_deref() {
                    return Err(failure(
                        "device-user",
                        format!(
                            "Apple device {device_id} is recorded against {user:?}, the model expects {expected_user:?}"
                        ),
                    ));
                }
                for action in detail
                    .body
                    .get("actions")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let (Some(action_id), Some(kind)) = (
                        action.get("id").and_then(Value::as_str),
                        action.get("type").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    let set = |field: &str| action.get(field).is_some_and(|at| !at.is_null());
                    if kind == AppleActionKind::Sync.name() {
                        if set("failed_at")
                            && device
                                .actions
                                .iter()
                                .any(|model| model.id == action_id && model.pending)
                        {
                            wake_failed.push((tenant, index, action_id.to_owned()));
                        }
                        continue;
                    }
                    if set("completed_at") && !set("failed_at") {
                        let executed = device.executions.get(action_id).copied().unwrap_or(0);
                        if executed != 1 {
                            return Err(failure(
                                "one-action-one-execution",
                                format!(
                                    "{kind} action {action_id} completed after the device carried it out {executed} times"
                                ),
                            ));
                        }
                    }
                }
            }
        }
        for (tenant, index, action_id) in wake_failed {
            if let Some(model) = self
                .apple_device_mut(tenant, index)
                .actions
                .iter_mut()
                .find(|model| model.id == action_id)
            {
                model.pending = false;
            }
            self.coverage.insert("apple-sync-wake-failed");
        }
        Ok(())
    }

    /// Liveness after healing: every action queued for an Apple device that's
    /// still managed finished, and every device with a due command (a pending
    /// action, or an unenroll in flight) and a push token was pushed within the
    /// sweep's re-push interval, by the model's account and by the server's own
    /// list of overdue pushes.
    pub(crate) async fn converged_apple(&mut self) -> Result<(), Failure> {
        let now = self.now_unix();
        let at = self.shared.clock.now();
        let overdue = self
            .shared
            .depot
            .apple_push_due(at.add_seconds(-REPUSH_SECONDS), 100)
            .await
            .map_err(|error| failure("setup", error.to_string()))?;
        if let Some((tenant, device)) = overdue.first() {
            return Err(failure(
                "no-convergence",
                format!(
                    "Apple device {} in {tenant} is due a push and was last woken at {:?} (now {now})",
                    device.id,
                    device.apple().and_then(|apple| apple.last_woken_at)
                ),
            ));
        }
        for (&tenant, devices) in &self.apple.devices {
            if !self.tenants[tenant].live() {
                continue;
            }
            for device in devices {
                if device.expired(now) {
                    continue;
                }
                if device.id.is_some()
                    && !device.removed
                    && let Some(action) = device.actions.iter().find(|action| action.pending)
                {
                    return Err(failure(
                        "no-convergence",
                        format!(
                            "Apple device {:?}'s {} action {} never finished",
                            device.id,
                            action.kind.name(),
                            action.id
                        ),
                    ));
                }
                if !device.due() || device.removed {
                    continue;
                }
                let last = self.apple.apns.pushes(&device.push_token).last().copied();
                if last.is_none_or(|at| now - at > REPUSH_SECONDS) {
                    return Err(failure(
                        "no-convergence",
                        format!(
                            "Apple device {:?} has a due command but was last pushed at {last:?} (now {now})",
                            device.id
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
}
