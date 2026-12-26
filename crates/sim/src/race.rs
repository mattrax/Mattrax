//! A concurrent step: requests from several actions reach the replicas at
//! once. Their futures run together on the trial's runtime, and whenever more
//! than one can make progress the world's scheduler picks which, by the
//! action's kind, so a race interleaves at the depot's and egress's real
//! `.await` points and replays from its recorded picks. Afterwards the model
//! is read back from the depot, which holds whatever order won, and each reply
//! is judged against the access it could have had in any order.

use std::collections::BTreeMap;

use http::Method;
use mttx_testkit::Credential;
use serde_json::{Value, json};

use crate::actions::{Action, Actor, DeviceActionKind, Role};
use crate::creators::CreatedBy;
use crate::faults::Task;
use crate::world::{
    ActionState, Auth, DeploymentModel, Failure, Reply, TenantModel, World, deploy_access,
};

/// One action's request, built before the race from the model as it stood.
struct Prepared {
    action: Action,
    label: String,
    replica: usize,
    method: Method,
    path: String,
    credential: Credential,
    body: Option<Value>,
    actor: Actor,
    tenant: Option<usize>,
    /// The tenant ID a create asked for, and who the server records as its
    /// creator when it trusts the grant.
    created: Option<(String, Option<CreatedBy>)>,
    /// The enrollment token a rotation replaces.
    token_before: Option<String>,
}

fn kind(action: &Action) -> &'static str {
    match action {
        Action::CreateTenant { .. } => "create",
        Action::Deploy { .. } => "deploy",
        Action::Approve { .. } => "approve",
        Action::DeleteTenant { .. } => "delete",
        Action::RestoreTenant { .. } => "restore",
        Action::RotateEnrollmentToken { .. } => "rotate",
        Action::QueueDeviceAction { .. } => "queue",
        Action::CancelDeviceAction { .. } => "cancel",
        _ => "other",
    }
}

fn ok(reply: &Reply) -> bool {
    (200..300).contains(&reply.status)
}

impl World {
    /// Whether `action` is one request whose effect the world reads back from
    /// the depot, so it can race others in one step.
    pub(crate) fn can_race(&self, action: &Action) -> bool {
        match action {
            Action::QueueDeviceAction {
                tenant,
                device,
                kind,
                ..
            } => {
                *kind != DeviceActionKind::Unenroll
                    || self.tenant(*tenant).is_none_or(|tenant| {
                        let devices = &self.tenants[tenant].devices;
                        devices.is_empty() || !devices[device % devices.len()].unenrolled
                    })
            }
            Action::CreateTenant { .. }
            | Action::Deploy { .. }
            | Action::Approve { .. }
            | Action::DeleteTenant { .. }
            | Action::RestoreTenant { .. }
            | Action::RotateEnrollmentToken { .. }
            | Action::CancelDeviceAction { .. } => true,
            _ => false,
        }
    }

    /// Whether `actor` administers `tenant` now, counting a deleted tenant
    /// for a restore.
    fn administers(&self, action: &Action, actor: Actor, tenant: usize) -> bool {
        let model = &self.tenants[tenant];
        if model.purged {
            return false;
        }
        let access = match action {
            Action::RestoreTenant { .. } => model.active_access(),
            _ if model.live() => model.active_access(),
            _ => None,
        };
        access.and_then(|access| access.get(&actor)) == Some(&Role::Administrator)
    }

    async fn prepare(
        &mut self,
        index: usize,
        action: &Action,
    ) -> Result<Option<Prepared>, Failure> {
        let (actor, replica, tenant) = match action {
            Action::CreateTenant {
                actor,
                replica,
                tenant,
                ..
            }
            | Action::Deploy {
                actor,
                replica,
                tenant,
                ..
            }
            | Action::Approve {
                actor,
                replica,
                tenant,
                ..
            }
            | Action::DeleteTenant {
                actor,
                replica,
                tenant,
            }
            | Action::RestoreTenant {
                actor,
                replica,
                tenant,
            }
            | Action::RotateEnrollmentToken {
                actor,
                replica,
                tenant,
            }
            | Action::QueueDeviceAction {
                actor,
                replica,
                tenant,
                ..
            }
            | Action::CancelDeviceAction {
                actor,
                replica,
                tenant,
                ..
            } => (*actor, *replica, *tenant),
            _ => return Ok(None),
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(None);
        };
        let replica = self.replica(replica);
        let label = format!("{index}: {} on replica-{replica}", kind(action));
        let mut prepared = Prepared {
            action: action.clone(),
            label,
            replica,
            method: Method::POST,
            path: String::new(),
            credential,
            body: None,
            actor,
            tenant: self.tenant(tenant),
            created: None,
            token_before: None,
        };
        if let Action::CreateTenant { creator, .. } = action {
            let id = self.creation_id(tenant);
            let Some((body, created_by)) = self.creation(actor, replica, *creator, &id)? else {
                return Ok(None);
            };
            prepared.path = "/api/v1/tenants".to_owned();
            prepared.body = Some(body);
            prepared.created = Some((id, created_by));
            return Ok(Some(prepared));
        }
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(None);
        };
        if self.tenants[tenant].purged {
            return Ok(None);
        }
        let id = self.tenants[tenant].id.clone();
        let base = format!("/api/v1/tenants/{id}");
        match action {
            Action::Deploy {
                grants,
                max_devices,
                extras,
                ..
            } => {
                let access = deploy_access(self.tenants[tenant].creator, grants);
                if extras.domain {
                    self.dns.publish(&id);
                }
                prepared.path = format!("{base}/deployments");
                prepared.body = Some(json!({
                    "config": self.config_with(&id, &access, *max_devices, true, extras),
                    "message": "simulation",
                }));
            }
            Action::Approve { version, force, .. } => {
                prepared.path = format!("{base}/deployments/{version}/approve");
                prepared.body = Some(json!({ "force": force }));
            }
            Action::DeleteTenant { .. } => {
                prepared.method = Method::DELETE;
                prepared.path = base;
            }
            Action::RestoreTenant { .. } => prepared.path = format!("{base}/restore"),
            Action::RotateEnrollmentToken { .. } => {
                prepared.path = format!("{base}/enrollment/rotate");
                prepared.token_before = self.enrollment_token(tenant).await?;
            }
            Action::QueueDeviceAction { device, kind, .. } => {
                let devices = &self.tenants[tenant].devices;
                if !self.tenants[tenant].live() || devices.is_empty() {
                    return Ok(None);
                }
                let model = &devices[device % devices.len()];
                prepared.path = format!("{base}/devices/{}/actions", model.id);
                prepared.body = Some(json!({ "type": match kind {
                    DeviceActionKind::Sync => "sync",
                    DeviceActionKind::Restart => "restart",
                    DeviceActionKind::Lock => "lock",
                    DeviceActionKind::Unenroll => "unenroll",
                } }));
            }
            Action::CancelDeviceAction { device, .. } => {
                let devices = &self.tenants[tenant].devices;
                if !self.tenants[tenant].live() || devices.is_empty() {
                    return Ok(None);
                }
                let model = &devices[device % devices.len()];
                let Some(pending) = model.actions.iter().find(|action| {
                    matches!(action.state, ActionState::Queued | ActionState::Delivered)
                }) else {
                    return Ok(None);
                };
                prepared.method = Method::DELETE;
                prepared.path = format!("{base}/devices/{}/actions/{}", model.id, pending.id);
            }
            _ => return Ok(None),
        }
        Ok(Some(prepared))
    }

    /// Runs `actions` as one concurrent step. Returns, for each, whether it
    /// applied, so a lost response can be retried by its sender.
    pub(crate) async fn race(&mut self, actions: &[Action]) -> Result<Vec<bool>, Failure> {
        let mut prepared = Vec::new();
        for (index, action) in actions.iter().enumerate() {
            prepared.push(self.prepare(index, action).await?);
        }
        let before: Vec<Option<bool>> = prepared
            .iter()
            .map(|part| {
                part.as_ref().and_then(|part| {
                    part.tenant
                        .map(|tenant| self.administers(&part.action, part.actor, tenant))
                })
            })
            .collect();
        let racing: Vec<&Prepared> = prepared.iter().flatten().collect();
        let replies = self
            .sched
            .run(
                racing
                    .iter()
                    .map(|part| {
                        (
                            part.label.clone(),
                            Box::pin(self.call(
                                part.replica,
                                part.method.clone(),
                                &part.path,
                                Auth::Bearer(&part.credential),
                                part.body.clone(),
                            )) as Task<'_, Result<Reply, Failure>>,
                        )
                    })
                    .collect(),
            )
            .await?;
        let mut replies = replies.into_iter();
        let mut answered: Vec<Option<Reply>> = Vec::with_capacity(prepared.len());
        for part in &prepared {
            answered.push(match part {
                Some(_) => {
                    let reply: Result<Reply, Failure> = replies.next().ok_or_else(|| {
                        Failure::new("scheduler", "a racing request never finished")
                    })?;
                    Some(reply?)
                }
                None => None,
            });
        }
        self.coverage.insert("concurrent-round");
        self.reconcile(&prepared, &answered).await?;
        for ((part, reply), before) in prepared.iter().zip(&answered).zip(&before) {
            let (Some(part), Some(reply)) = (part, reply) else {
                continue;
            };
            self.judge_raced(part, reply, *before)?;
        }
        let approvals: BTreeMap<usize, usize> = prepared
            .iter()
            .flatten()
            .filter(|part| matches!(part.action, Action::Approve { .. }))
            .filter_map(|part| part.tenant)
            .fold(BTreeMap::new(), |mut counts, tenant| {
                *counts.entry(tenant).or_insert(0) += 1;
                counts
            });
        if approvals.values().any(|count| *count > 1) {
            self.coverage.insert("concurrent-approve");
        }
        self.one_pending_per_kind()?;
        self.shared.background.settle().await;
        self.steps += 1;
        Ok(prepared.iter().map(Option::is_some).collect())
    }

    /// Reads back what the race left in the depot: new tenants and
    /// deployments by the replies that made them, then every tenant's state.
    async fn reconcile(
        &mut self,
        prepared: &[Option<Prepared>],
        replies: &[Option<Reply>],
    ) -> Result<(), Failure> {
        for (part, reply) in prepared.iter().zip(replies) {
            let (Some(part), Some(reply)) = (part, reply) else {
                continue;
            };
            match &part.action {
                Action::CreateTenant { actor, .. } if ok(reply) => {
                    let Some((id, created_by)) = &part.created else {
                        continue;
                    };
                    let Some(created_by) = *created_by else {
                        return Err(Failure::new(
                            "tenant-creators",
                            format!(
                                "a racing creation of {id} with a grant the server mustn't trust returned {}",
                                reply.status
                            ),
                        ));
                    };
                    match self.tenants.iter().position(|tenant| &tenant.id == id) {
                        Some(index) if self.tenants[index].purged => {
                            self.tenants[index] =
                                TenantModel::genesis(id.clone(), *actor, created_by);
                            self.coverage.insert("purged-id-reused");
                        }
                        Some(index) if self.tenants[index].created_by != created_by => {
                            return Err(Failure::new(
                                "tenant-id-taken",
                                format!(
                                    "a racing creation of {id} by another creator returned {}",
                                    reply.status
                                ),
                            ));
                        }
                        Some(_) => {
                            self.coverage.insert("tenant-retry");
                        }
                        None => {
                            self.tenants
                                .push(TenantModel::genesis(id.clone(), *actor, created_by))
                        }
                    }
                }
                Action::CreateTenant { .. } => {
                    match reply.body.get("code").and_then(Value::as_str) {
                        Some("tenant-id-taken") => {
                            self.coverage.insert("tenant-id-taken");
                        }
                        Some("invalid-grant") => {
                            self.coverage.insert("grant-refused");
                        }
                        _ => {}
                    }
                }
                Action::Deploy {
                    grants,
                    max_devices,
                    extras,
                    ..
                } if ok(reply) => {
                    let Some(tenant) = part.tenant else { continue };
                    let version = reply
                        .body
                        .get("version")
                        .and_then(Value::as_u64)
                        .and_then(|version| u32::try_from(version).ok())
                        .ok_or_else(|| {
                            Failure::new("deploy", format!("no version in {}", reply.body))
                        })?;
                    if self.tenants[tenant].deployment(version).is_none() {
                        let access = deploy_access(self.tenants[tenant].creator, grants);
                        self.tenants[tenant].deployments.push(DeploymentModel {
                            version,
                            access,
                            android: true,
                            max_devices: *max_devices,
                            extras: extras.clone(),
                        });
                        self.tenants[tenant]
                            .deployments
                            .sort_by_key(|deployment| deployment.version);
                    }
                }
                Action::RotateEnrollmentToken { .. } if ok(reply) => {
                    let Some(tenant) = part.tenant else { continue };
                    if let Some(old) = &part.token_before
                        && !self.tenants[tenant].old_tokens.contains(old)
                        && self.enrollment_token(tenant).await?.as_ref() != Some(old)
                    {
                        self.tenants[tenant].old_tokens.push(old.clone());
                    }
                    self.coverage.insert("token-rotated");
                }
                _ => {}
            }
        }
        self.resync(&Action::Restart { replica: 0 }).await
    }

    /// A raced reply is wrong when no order of the race could have produced
    /// it: a write that succeeded for someone who administers the tenant
    /// neither before nor after, or an approval that locks out its approver.
    fn judge_raced(
        &mut self,
        part: &Prepared,
        reply: &Reply,
        before: Option<bool>,
    ) -> Result<(), Failure> {
        if crate::world::refreshing(reply) {
            self.coverage.insert("session-refreshing");
            return Ok(());
        }
        let Some(tenant) = part.tenant else {
            return Ok(());
        };
        if matches!(part.action, Action::CreateTenant { .. }) {
            return Ok(());
        }
        let after = self.administers(&part.action, part.actor, tenant);
        if ok(reply) && before != Some(true) && !after {
            return Err(Failure::new(
                "effective-access",
                format!(
                    "{:?} succeeded for {:?}, who administers {} neither before nor after the race: {}",
                    kind(&part.action),
                    part.actor,
                    self.tenants[tenant].id,
                    reply.body
                ),
            ));
        }
        let Action::Approve { version, .. } = part.action else {
            return Ok(());
        };
        let code = reply.body.get("code").and_then(Value::as_str);
        let keeps = self.tenants[tenant]
            .deployment(version)
            .and_then(|deployment| deployment.access.get(&part.actor))
            == Some(&Role::Administrator);
        if ok(reply) && !keeps {
            return Err(Failure::new(
                "approver-locked-out",
                format!(
                    "{:?} approved v{version} of {} out of its own access in a race",
                    part.actor, self.tenants[tenant].id
                ),
            ));
        }
        match (reply.status, code) {
            (409, Some("approver-locked-out")) => {
                self.coverage.insert("lockout-refused");
            }
            (409, Some("domain-taken")) => {
                self.coverage.insert("domain-taken");
            }
            _ => {}
        }
        Ok(())
    }

    /// At most one pending action of each kind per device, whatever raced.
    fn one_pending_per_kind(&self) -> Result<(), Failure> {
        for tenant in &self.tenants {
            for device in &tenant.devices {
                let mut pending = BTreeMap::new();
                for action in device.actions.iter().filter(|action| {
                    matches!(action.state, ActionState::Queued | ActionState::Delivered)
                }) {
                    let count = pending.entry(format!("{:?}", action.kind)).or_insert(0);
                    *count += 1;
                    if *count > 1 {
                        return Err(Failure::new(
                            "one-pending-action",
                            format!(
                                "device {} holds two pending {:?} actions after a race",
                                device.id, action.kind
                            ),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}
