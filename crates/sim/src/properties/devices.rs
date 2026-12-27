//! Devices (05): at most one per key, within `max_devices`, owned by their
//! approver or shared.

use crate::actions::Role;
use crate::world::{Auth, Failure, World, expect};
use http::Method;
use serde_json::Value;
use std::collections::BTreeSet;

impl World {
    /// The devices each tenant lists match the model: the same IDs, recorded
    /// against the approver or nobody.
    pub(super) async fn check_devices(&self, replica: usize) -> Result<(), Failure> {
        for model in self.tenants.iter().filter(|tenant| tenant.live()) {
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
                        "/api/v1/tenants/{}/devices?platform=android&limit=100",
                        model.id
                    ),
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            expect(&reply, "devices-agree", |status| status == 200)?;
            let listed: BTreeSet<String> = reply
                .body
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|item| item.get("state").and_then(Value::as_str) == Some("enrolled"))
                .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect();
            let expected: BTreeSet<String> = model
                .devices
                .iter()
                .filter(|device| !device.leaving())
                .map(|device| device.id.clone())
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
            let unenrolling: Vec<String> = reply
                .body
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|item| item.get("state").and_then(Value::as_str) == Some("unenrolling"))
                .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect();
            for device in &unenrolling {
                let actions = self
                    .call(
                        replica,
                        Method::GET,
                        &format!(
                            "/api/v1/tenants/{}/devices/{device}/actions?limit=100",
                            model.id
                        ),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&actions, "unenroll-in-progress", |status| status == 200)?;
                let in_progress = actions
                    .body
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(|action| {
                        action
                            .get("type")
                            .and_then(Value::as_str)
                            .and_then(mttx_domain::DeviceActionKind::parse)
                            .is_some_and(|kind| {
                                mttx_domain::DeviceActionKind::LIFECYCLE.contains(&kind)
                            })
                            && !action
                                .get("state")
                                .and_then(Value::as_str)
                                .and_then(mttx_depot::CommandState::parse)
                                .is_some_and(mttx_depot::CommandState::is_terminal)
                    });
                if !in_progress {
                    return Err(Failure::new(
                        "unenroll-in-progress",
                        format!(
                            "device {device} is unenrolling in {} with no unenroll or wipe action in progress",
                            model.id
                        ),
                    ));
                }
            }
            for device in &model.devices {
                let detail = self
                    .call(
                        replica,
                        Method::GET,
                        &format!("/api/v1/tenants/{}/devices/{}", model.id, device.id),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&detail, "devices-agree", |status| status == 200)?;
                let user = detail.body.get("user").filter(|user| !user.is_null());
                let matches = match (device.user, user) {
                    (None, None) => true,
                    (Some(actor), Some(user)) => user.to_string().contains(&actor.email()),
                    _ => false,
                };
                let checked_in = detail
                    .body
                    .get("last_check_in_at")
                    .is_some_and(|at| !at.is_null());
                if checked_in != device.checked_in {
                    return Err(Failure::new(
                        "check-in",
                        format!(
                            "device {} shows last_check_in_at {:?}, the model says checked in: {}",
                            device.id,
                            detail.body.get("last_check_in_at"),
                            device.checked_in
                        ),
                    ));
                }
                if !matches {
                    return Err(Failure::new(
                        "device-user",
                        format!(
                            "device {} is recorded against {user:?}, the model expects {:?}",
                            device.id, device.user
                        ),
                    ));
                }
                let removable = detail.body.get("removable").and_then(Value::as_bool);
                if removable != Some(device.unenrolled) {
                    return Err(Failure::new(
                        "device-removable",
                        format!(
                            "device {} is reported removable {removable:?}, the model says unenrolled: {}",
                            device.id, device.unenrolled
                        ),
                    ));
                }
                if removable == Some(false) {
                    let refused = self
                        .call(
                            replica,
                            Method::DELETE,
                            &format!("/api/v1/tenants/{}/devices/{}", model.id, device.id),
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
                            format!("device {} was refused with {}", device.id, refused.body),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}
