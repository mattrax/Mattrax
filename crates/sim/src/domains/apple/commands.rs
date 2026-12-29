use super::device::{available, before_unenroll};
use crate::run::trace::Answer;
use crate::run::trace::AppleAction;

use http::Method;
use mttx_depot::{CommandState, DevicePlatform};
use mttx_domain::{DeviceActionKind, DeviceState};
use serde_json::{Value, json};

use super::*;
use super::{device::*, profiles::*};
use crate::access::{Actor, Role};
use crate::domains::saml::SamlWorld;
use crate::domains::services::ServicesWorld;
use crate::reply::{Auth, Failure, expect};
use crate::state::Env;
use crate::tenant::model::ActionModel;

impl AppleWorld {
    pub(crate) async fn act_apple(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        saml: &SamlWorld,
        action: &AppleAction,
    ) -> Result<(), Failure> {
        match *action {
            AppleAction::EnableApple { replica, tenant } => {
                self.apple_enable(env, services, saml, replica, tenant)
                    .await
            }
            AppleAction::InstallApns { tenant } => self.apple_install_apns(env, tenant).await,
            AppleAction::Enroll {
                actor,
                replica,
                tenant,
                shared,
                device,
                scep,
                stage,
            } => {
                self.apple_enroll(
                    env, services, actor, replica, tenant, shared, device, scep, stage,
                )
                .await
            }
            AppleAction::TokenUpdate {
                replica,
                tenant,
                device,
            } => self.apple_token_update(env, replica, tenant, device).await,
            AppleAction::CheckIn {
                replica,
                tenant,
                device,
                answer,
            } => {
                let Some(tenant) = self.apple_tenant(env, tenant) else {
                    return Ok(());
                };
                let Some(index) = self.apple_device(env, tenant, device) else {
                    return Ok(());
                };
                if env.tenants.at(tenant).devices[index]
                    .server
                    .as_ref()
                    .is_none()
                {
                    return Ok(());
                }
                self.apple_session(env, replica, tenant, index, answer)
                    .await?;
                Ok(())
            }
            AppleAction::QueueAction {
                actor,
                replica,
                tenant,
                device,
                action,
            } => {
                self.apple_queue(env, services, actor, replica, tenant, device, action)
                    .await
            }
            AppleAction::CancelAction {
                actor,
                replica,
                tenant,
                device,
            } => {
                self.apple_cancel(env, services, actor, replica, tenant, device)
                    .await
            }
            AppleAction::CheckOut {
                replica,
                tenant,
                device,
            } => self.apple_check_out(env, replica, tenant, device).await,
        }
    }

    /// `actor` queues an action for the device. The model decides what the
    /// server must answer: who may, what the device supports in its state, and
    /// whether one of the same kind is pending.
    #[expect(
        clippy::too_many_arguments,
        reason = "each collaborator is passed explicitly, so the step names what it reads and writes"
    )]
    pub(super) async fn apple_queue(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
        kind: DeviceActionKind,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let Some(index) = self.apple_device(env, tenant, device) else {
            return Ok(());
        };
        let model = env.tenants.at(tenant).devices[index].clone();
        let Some(device_id) = model.server.as_ref().map(|server| server.id.clone()) else {
            return Ok(());
        };
        let Some(credential) = env.credentials(actor).into_iter().next().cloned() else {
            return Ok(());
        };
        let allowed = env.role_of(actor, tenant) == Some(Role::Administrator);
        let id = env.tenants.at(tenant).id.clone();
        let reply = env
            .requests()
            .call(
                &services.fake_handle(),
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/devices/{device_id}/actions"),
                Auth::Bearer(&credential),
                Some(json!({ "type": kind.as_str() })),
            )
            .await?;
        if !allowed {
            crate::reply::expect_denied(&reply, "effective-access")?;
            return Ok(());
        }
        let code = reply.code();
        let expected = if model.pending(kind) {
            Some("action-pending")
        } else if !available(&model, kind) {
            Some("action-unsupported")
        } else {
            None
        };
        if let Some(expected) = expected {
            if reply.status != 409 || code != Some(expected) {
                return Err(Failure::new(
                    "apple-actions",
                    format!(
                        "queueing {} on a {:?} device (supervised {:?}) expected 409 {expected}, got {} {}",
                        kind.as_str(),
                        model.state(),
                        model.platform.apple().supervised,
                        reply.status,
                        reply.body
                    ),
                ));
            }
            env.observe.cover("apple-action-refused");
            return Ok(());
        }
        if !(200..300).contains(&reply.status) {
            return Err(Failure::new(
                "apple-actions",
                format!(
                    "queueing {} on a {:?} device (supervised {:?}) returned {} {}",
                    kind.as_str(),
                    model.state(),
                    model.platform.apple().supervised,
                    reply.status,
                    reply.body
                ),
            ));
        }
        let action_id = reply
            .body
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                Failure::new("apple-actions", format!("no action ID in {}", reply.body))
            })?;
        let stored = &mut env.tenants.at_mut(tenant).devices[index];
        stored.actions.push(ActionModel {
            id: action_id,
            kind,
            state: CommandState::Queued,
        });
        if kind == DeviceActionKind::Unenroll {
            stored.set_state(DeviceState::Unenrolling);
        }
        env.observe.cover("apple-action-queued");
        Ok(())
    }

    /// `actor` cancels the device's oldest pending action. Only one the
    /// server hasn't delivered may be cancelled; the server's own record says
    /// which, so an undelivered action is expected to cancel.
    pub(super) async fn apple_cancel(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let Some(index) = self.apple_device(env, tenant, device) else {
            return Ok(());
        };
        let model = env.tenants.at(tenant).devices[index].clone();
        let (Some(device_id), Some(action)) = (
            model.server.as_ref().map(|server| server.id.clone()),
            model
                .actions
                .iter()
                .find(|action| action.pending())
                .cloned(),
        ) else {
            return Ok(());
        };
        let Some(credential) = env.credentials(actor).into_iter().next().cloned() else {
            return Ok(());
        };
        let allowed = env.role_of(actor, tenant) == Some(Role::Administrator);
        let id = env.tenants.at(tenant).id.clone();
        let path = format!(
            "/api/v1/tenants/{id}/devices/{device_id}/actions/{}",
            action.id
        );
        let before = if allowed {
            let read = env
                .requests()
                .call(
                    &services.fake_handle(),
                    replica,
                    Method::GET,
                    &path,
                    Auth::Bearer(&credential),
                    None,
                )
                .await?;
            expect(&read, "apple-actions", |status| status == 200)?;
            Some(read.body)
        } else {
            None
        };
        let reply = env
            .requests()
            .call(
                &services.fake_handle(),
                replica,
                Method::DELETE,
                &path,
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        let Some(before) = before else {
            crate::reply::expect_denied(&reply, "effective-access")?;
            return Ok(());
        };
        let finished = ["completed_at", "failed_at", "cancelled_at"]
            .iter()
            .any(|field| before.get(*field).is_some_and(|at| !at.is_null()));
        let delivered = before.get("delivered_at").is_some_and(|at| !at.is_null());
        if finished {
            if (200..300).contains(&reply.status) {
                return Err(Failure::new(
                    "apple-actions",
                    format!(
                        "a finished {} action was cancelled: {}",
                        action.kind.as_str(),
                        reply.body
                    ),
                ));
            }
            env.observe.cover("apple-cancel-refused");
            return Ok(());
        }
        if !(200..300).contains(&reply.status) {
            return Err(Failure::new(
                "apple-actions",
                format!(
                    "cancelling an unfinished {} action returned {} {}",
                    action.kind.as_str(),
                    reply.status,
                    reply.body
                ),
            ));
        }
        let stored = &mut env.tenants.at_mut(tenant).devices[index];
        if let Some(model) = stored
            .actions
            .iter_mut()
            .find(|model| model.id == action.id)
        {
            model.state = CommandState::Cancelled;
        }
        if terminating(action.kind) && stored.state() == Some(DeviceState::Unenrolling) {
            let resume = before_unenroll(&stored);
            stored.set_state(resume);
        }
        env.observe.cover("apple-action-cancelled");
        if delivered {
            env.observe.cover("apple-delivered-cancelled");
        }
        Ok(())
    }

    /// The device removes its profile and checks out. The server retires its
    /// certificate, so nothing it signs works again.
    pub(super) async fn apple_check_out(
        &mut self,
        env: &mut Env,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let Some(index) = self.apple_device(env, tenant, device) else {
            return Ok(());
        };
        let device = env.tenants.at(tenant).devices[index].clone();
        if device.server.as_ref().is_none() {
            return Ok(());
        }
        let reply = self
            .apple_checkin(
                env,
                replica,
                &device,
                "CheckOut",
                vec![("Topic", text(APPLE_TOPIC))],
            )
            .await?;
        if device.platform.apple().checked_out {
            if (200..300).contains(&reply.status) {
                return Err(Failure::new(
                    "retired-device",
                    format!(
                        "a checked-out device checked out again: {}",
                        reply.describe()
                    ),
                ));
            }
            env.observe.cover("apple-checked-out-refused");
            return Ok(());
        }
        expect_raw(&reply, "apple-check-in")?;
        let stored = &mut env.tenants.at_mut(tenant).devices[index];
        complete_syncs(stored);
        stored.set_state(DeviceState::Unenrolled);
        stored.platform.apple_mut().checked_out = true;
        env.observe.cover("apple-checked-out");
        Ok(())
    }

    /// Every 15 virtual minutes, including while healing: each Apple device the
    /// server holds in a live tenant checks in once and acknowledges whatever
    /// it receives, as a real device does when it's woken or on its own timer.
    pub(crate) async fn apple_tick(&mut self, env: &mut Env) -> Result<(), Failure> {
        let mut due = Vec::new();
        for (tenant, model) in (0..env.tenants.count()).map(|index| (index, env.tenants.at(index)))
        {
            if !model.live() {
                continue;
            }
            for (index, device) in model.devices.iter().enumerate() {
                if device.platform.kind() == DevicePlatform::Apple
                    && matches!(
                        device.state(),
                        Some(
                            DeviceState::Enrolling
                                | DeviceState::Enrolled
                                | DeviceState::Unenrolling
                        )
                    )
                {
                    due.push((tenant, index));
                }
            }
        }
        for (turn, (tenant, index)) in due.into_iter().enumerate() {
            let replica = (env.schedule.steps() + turn) % env.replicas.count();
            self.apple_session(env, replica, tenant, index, Answer::Acknowledged)
                .await?;
        }
        Ok(())
    }
}
