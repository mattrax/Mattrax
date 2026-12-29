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

use crate::actions::Action;
use crate::base::failure::{Auth, Failure, Reply};
use crate::base::people::{Actor, Role};
use crate::faults::Task;
use crate::world::{DeploymentModel, Intent, TenantModel, World, deploy_access};
use mttx_domain::{DeploymentId, DeviceActionKind, DevicePlatform};

/// One action's request, built from the model as it stood before anything was
/// sent. A solo step and a racing round both send it through `send`, and
/// the model records what it intended once the server answers.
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

/// The version a deployment's reply names.
pub(crate) fn id_of(reply: &Reply) -> Result<DeploymentId, Failure> {
    reply
        .body
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| DeploymentId::parse(id).ok())
        .ok_or_else(|| Failure::new("deploy", format!("no deployment ID in {}", reply.body)))
}

pub(crate) fn genesis_of(reply: &Reply) -> Result<DeploymentId, Failure> {
    reply
        .body
        .get("active_deployment")
        .and_then(Value::as_str)
        .and_then(|id| DeploymentId::parse(id).ok())
        .ok_or_else(|| Failure::new("setup", format!("no genesis deployment in {}", reply.body)))
}

fn kind(action: &Action) -> &'static str {
    match action {
        Action::CreateTenant { .. } => "create",
        Action::Deploy { .. } => "deploy",
        Action::Approve { .. } => "approve",
        Action::DeleteTenant { .. } => "delete",
        Action::RestoreTenant { .. } => "restore",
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
                        self.tenants[tenant]
                            .device_index(DevicePlatform::Android, *device)
                            .is_none_or(|index| !self.tenants[tenant].devices[index].unenrolled())
                    })
            }
            Action::CreateTenant { .. }
            | Action::Deploy { .. }
            | Action::Approve { .. }
            | Action::DeleteTenant { .. }
            | Action::RestoreTenant { .. }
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

    /// Builds the request an action sends, from the model as it stands: the
    /// replica, the credential, and what the model should record if the server
    /// applies it. `None` when there is nothing to send.
    pub(crate) fn request_for(&mut self, action: &Action) -> Result<Option<Prepared>, Failure> {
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
        let mut prepared = Prepared {
            action: action.clone(),
            replica,
            method: Method::POST,
            path: String::new(),
            credential,
            body: None,
            actor,
            tenant: self.tenant(tenant),
            intent: None,
        };
        if let Action::CreateTenant { creator, .. } = action {
            let id = self.creation_id(tenant);
            let Some((body, created_by)) = self.creation(actor, replica, *creator, &id)? else {
                return Ok(None);
            };
            prepared.path = "/api/v1/tenants".to_owned();
            prepared.body = Some(body);
            prepared.intent = Some(Intent::Creation {
                id,
                actor,
                created_by,
            });
            return Ok(Some(prepared));
        }
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(None);
        };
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
                    self.dns.publish(id.as_str());
                }
                prepared.path = format!("{base}/deployments");
                prepared.body = Some(json!({
                    "config": self.config_with(&id, &access, *max_devices, true, extras),
                    "message": "simulation",
                }));
                prepared.intent = Some(Intent::Deployment {
                    tenant,
                    deployment: DeploymentModel {
                        version: 0,
                        id: None,
                        access,
                        android: true,
                        max_devices: *max_devices,
                        extras: extras.clone(),
                    },
                });
            }
            Action::Approve { version, force, .. } => {
                let id = self.tenants[tenant].approval_target(*version);
                prepared.path = format!("{base}/deployments/{id}/approve");
                prepared.body = Some(json!({ "force": force }));
            }
            Action::DeleteTenant { .. } => {
                prepared.method = Method::DELETE;
                prepared.path = base;
            }
            Action::RestoreTenant { .. } => prepared.path = format!("{base}/restore"),
            Action::QueueDeviceAction { device, kind, .. } => {
                let Some(index) =
                    self.tenants[tenant].device_index(DevicePlatform::Android, *device)
                else {
                    return Ok(None);
                };
                if !self.tenants[tenant].live() {
                    return Ok(None);
                }
                let model = &self.tenants[tenant].devices[index];
                let server = model.server().expect("an enrolled device has a server row");
                let device_path = format!("{base}/devices/{}", server.id);
                if *kind == DeviceActionKind::Unenroll && model.unenrolled() {
                    prepared.method = Method::DELETE;
                    prepared.path = device_path;
                } else {
                    prepared.path = format!("{device_path}/actions");
                    prepared.body = Some(json!({ "type": kind.as_str() }));
                }
            }
            Action::CancelDeviceAction { device, .. } => {
                let Some(index) =
                    self.tenants[tenant].device_index(DevicePlatform::Android, *device)
                else {
                    return Ok(None);
                };
                if !self.tenants[tenant].live() {
                    return Ok(None);
                }
                let model = &self.tenants[tenant].devices[index];
                let Some(pending) = model.actions.iter().find(|action| action.pending()) else {
                    return Ok(None);
                };
                let server = model.server().expect("an enrolled device has a server row");
                prepared.method = Method::DELETE;
                prepared.path = format!("{base}/devices/{}/actions/{}", server.id, pending.id);
            }
            _ => return Ok(None),
        }
        Ok(Some(prepared))
    }

    /// Sends one prepared request to its replica.
    pub(crate) async fn send(&self, request: &Prepared) -> Result<Reply, Failure> {
        self.call(
            request.replica,
            request.method.clone(),
            &request.path,
            Auth::Bearer(&request.credential),
            request.body.clone(),
        )
        .await
    }

    /// Builds and sends the request for an action whose reply the caller
    /// judges itself.
    pub(crate) async fn send_once(&mut self, action: &Action) -> Result<Reply, Failure> {
        let Some(request) = self.request_for(action)? else {
            return Err(Failure::new("setup", "the action has no request to send"));
        };
        self.send(&request).await
    }

    /// Runs one action on its own: its request, then its strict judge. The
    /// intent stays in flight until the judge has read the reply, so a call
    /// that times out or a crash after a commit leaves it for `resync`.
    pub(crate) async fn solo(&mut self, action: &Action) -> Result<(), Failure> {
        let Some(request) = self.request_for(action)? else {
            return Ok(());
        };
        self.intent = request.intent.clone();
        let reply = self.send(&request).await?;
        let reply = match action {
            Action::Deploy { .. } => {
                let deployments = format!(
                    "/api/v1/tenants/{}/deployments",
                    self.tenants[request.tenant_index()].id
                );
                self.commit_created(
                    request.replica,
                    &deployments,
                    Auth::Bearer(&request.credential),
                    reply,
                )
                .await?
            }
            _ => reply,
        };
        match action {
            Action::Deploy { .. } => self.judge_deploy(&request, &reply)?,
            Action::Approve { version, force, .. } => {
                self.judge_approve(&request, &reply, *version, *force)?
            }
            Action::DeleteTenant { .. } => self.judge_delete(&request, &reply)?,
            Action::RestoreTenant { .. } => self.judge_restore(&request, &reply)?,
            Action::QueueDeviceAction { device, kind, .. } => {
                self.judge_queue(&request, &reply, *device, *kind).await?
            }
            Action::CancelDeviceAction { device, .. } => {
                self.judge_cancel(&request, &reply, *device)?
            }
            _ => return Err(Failure::new("setup", "only solo actions are judged alone")),
        }
        self.intent = None;
        Ok(())
    }

    pub(crate) fn record_deployment(
        &mut self,
        tenant: usize,
        id: DeploymentId,
        deployment: &DeploymentModel,
    ) {
        let model = &mut self.tenants[tenant];
        if model.deployment_by_id(&id).is_none() {
            let version = model
                .deployments
                .iter()
                .map(|deployment| deployment.version)
                .max()
                .unwrap_or(0)
                + 1;
            model.deployments.push(DeploymentModel {
                version,
                id: Some(id),
                ..deployment.clone()
            });
        }
    }

    /// Runs `actions` as one concurrent step. Returns, for each, whether it
    /// applied, so a lost response can be retried by its sender.
    pub(crate) async fn race(&mut self, actions: &[Action]) -> Result<Vec<bool>, Failure> {
        let doers: Vec<crate::audit::Doer> =
            actions.iter().map(|action| self.doer_of(action)).collect();
        let doer = match doers.first() {
            Some(first) if doers.iter().all(|other| other == first) => first.clone(),
            _ => crate::audit::Doer::Unknown,
        };
        let approvers: Vec<crate::audit::Doer> = actions
            .iter()
            .filter(|action| matches!(action, Action::Approve { .. }))
            .map(|action| self.doer_of(action))
            .collect();
        let approver = match approvers.first() {
            None => doer.clone(),
            Some(first) if approvers.iter().all(|other| other == first) => first.clone(),
            Some(_) => crate::audit::Doer::Unknown,
        };
        let marks = self.audit_marks();
        let applied = self.race_step(actions).await?;
        self.expect_marked(&marks, &doer, &approver);
        self.judge_step().await?;
        Ok(applied)
    }

    async fn race_step(&mut self, actions: &[Action]) -> Result<Vec<bool>, Failure> {
        let mut prepared = Vec::new();
        for action in actions {
            prepared.push(self.request_for(action)?.filter(|request| {
                matches!(request.action, Action::CreateTenant { .. })
                    || !request
                        .tenant
                        .is_some_and(|tenant| self.tenants[tenant].purged)
            }));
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
        let racing: Vec<(usize, &Prepared)> = prepared
            .iter()
            .enumerate()
            .filter_map(|(index, part)| part.as_ref().map(|part| (index, part)))
            .collect();
        let replies = self
            .sched
            .run(
                racing
                    .iter()
                    .map(|(index, part)| {
                        (
                            format!(
                                "{index}: {} on replica-{}",
                                kind(&part.action),
                                part.replica
                            ),
                            Box::pin(self.send(part)) as Task<'_, Result<Reply, Failure>>,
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
            match &part.intent {
                Some(Intent::Creation {
                    id,
                    actor,
                    created_by,
                }) if ok(reply) => {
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
                            self.tenants[index] = TenantModel::genesis(
                                id.clone(),
                                genesis_of(reply)?,
                                *actor,
                                created_by,
                            );
                            self.expect_created(id, created_by);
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
                            self.tenants.push(TenantModel::genesis(
                                id.clone(),
                                genesis_of(reply)?,
                                *actor,
                                created_by,
                            ));
                            self.expect_created(id, created_by);
                        }
                    }
                }
                Some(Intent::Deployment { tenant, deployment }) if ok(reply) => {
                    let deployments =
                        format!("/api/v1/tenants/{}/deployments", self.tenants[*tenant].id);
                    let committed = self
                        .commit_created(
                            part.replica,
                            &deployments,
                            Auth::Bearer(&part.credential),
                            reply.clone(),
                        )
                        .await?;
                    if ok(&committed) {
                        let id = id_of(&committed)?;
                        self.record_deployment(*tenant, id, deployment);
                    }
                }
                _ => {
                    if matches!(part.action, Action::CreateTenant { .. }) {
                        match reply.code() {
                            Some("tenant-id-taken") => {
                                self.coverage.insert("tenant-id-taken");
                            }
                            Some("invalid-grant") => {
                                self.coverage.insert("grant-refused");
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        self.resync().await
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
        if crate::base::failure::refreshing(reply) {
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
        let code = reply.code();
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
}
