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

use crate::base::failure::{Auth, Failure, Reply};
use crate::base::people::{Actor, Role};
use crate::faults::Task;
use crate::state::judge::{genesis_of, id_of};
use crate::state::tenant::{DeploymentModel, TenantModel};
use crate::trace::Action;
use crate::world::{Intent, World, deploy_access};
use mttx_domain::{DeviceActionKind, DevicePlatform};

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
                    || self.env.tenant_slot(*tenant).is_none_or(|tenant| {
                        self.env
                            .tenant(tenant)
                            .device_index(DevicePlatform::Android, *device)
                            .is_none_or(|index| {
                                !self.env.tenant(tenant).devices[index].unenrolled()
                            })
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
        let model = &self.env.tenant(tenant);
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
        let Some(credential) = self.env.first_credential(actor).cloned() else {
            return Ok(None);
        };
        let replica = self.env.replica_slot(replica);
        let mut prepared = Prepared {
            action: action.clone(),
            replica,
            method: Method::POST,
            path: String::new(),
            credential,
            body: None,
            actor,
            tenant: self.env.tenant_slot(tenant),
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
        let Some(tenant) = self.env.tenant_slot(tenant) else {
            return Ok(None);
        };
        let id = self.env.tenant(tenant).id.clone();
        let base = format!("/api/v1/tenants/{id}");
        match action {
            Action::Deploy {
                grants,
                max_devices,
                extras,
                ..
            } => {
                let access = deploy_access(self.env.tenant(tenant).creator, grants);
                if extras.domain {
                    self.env.dns().publish(id.as_str());
                }
                prepared.path = format!("{base}/deployments");
                prepared.body = Some(json!({
                    "config": self.saml.config_with(&self.env, &id, &access, *max_devices, true, extras),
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
                let id = self.env.tenant(tenant).approval_target(*version);
                prepared.path = format!("{base}/deployments/{id}/approve");
                prepared.body = Some(json!({ "force": force }));
            }
            Action::DeleteTenant { .. } => {
                prepared.method = Method::DELETE;
                prepared.path = base;
            }
            Action::RestoreTenant { .. } => prepared.path = format!("{base}/restore"),
            Action::QueueDeviceAction { device, kind, .. } => {
                let Some(index) = self
                    .env
                    .tenant(tenant)
                    .device_index(DevicePlatform::Android, *device)
                else {
                    return Ok(None);
                };
                if !self.env.tenant(tenant).live() {
                    return Ok(None);
                }
                let model = &self.env.tenant(tenant).devices[index];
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
                let Some(index) = self
                    .env
                    .tenant(tenant)
                    .device_index(DevicePlatform::Android, *device)
                else {
                    return Ok(None);
                };
                if !self.env.tenant(tenant).live() {
                    return Ok(None);
                }
                let model = &self.env.tenant(tenant).devices[index];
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
        self.env
            .call(
                &self.services.fake,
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
        self.env.set_intent(request.intent.clone());
        let reply = self.send(&request).await?;
        let reply = match action {
            Action::Deploy { .. } => {
                let deployments = format!(
                    "/api/v1/tenants/{}/deployments",
                    self.env.tenant(request.tenant_index()).id
                );
                self.env
                    .commit_created(
                        &self.services.fake,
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
        self.env.set_intent(None);
        Ok(())
    }

    /// Runs `actions` as one concurrent step. Returns, for each, whether it
    /// applied, so a lost response can be retried by its sender.
    pub(crate) async fn race(&mut self, actions: &[Action]) -> Result<Vec<bool>, Failure> {
        let doers: Vec<crate::audit::Doer> = actions
            .iter()
            .map(|action| self.audit.doer_of(&mut self.env, action))
            .collect();
        let doer = match doers.first() {
            Some(first) if doers.iter().all(|other| other == first) => first.clone(),
            _ => crate::audit::Doer::Unknown,
        };
        let approvers: Vec<crate::audit::Doer> = actions
            .iter()
            .filter(|action| matches!(action, Action::Approve { .. }))
            .map(|action| self.audit.doer_of(&mut self.env, action))
            .collect();
        let approver = match approvers.first() {
            None => doer.clone(),
            Some(first) if approvers.iter().all(|other| other == first) => first.clone(),
            Some(_) => crate::audit::Doer::Unknown,
        };
        let marks = self.audit.audit_marks(&mut self.env);
        let applied = self.race_step(actions).await?;
        self.audit
            .expect_marked(&mut self.env, &marks, &doer, &approver);
        self.audit.judge_step(&mut self.env).await?;
        Ok(applied)
    }

    async fn race_step(&mut self, actions: &[Action]) -> Result<Vec<bool>, Failure> {
        let mut prepared = Vec::new();
        for action in actions {
            prepared.push(self.request_for(action)?.filter(|request| {
                matches!(request.action, Action::CreateTenant { .. })
                    || !request
                        .tenant
                        .is_some_and(|tenant| self.env.tenant(tenant).purged)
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
            .env
            .sched()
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
        self.env.cover("concurrent-round");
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
            self.env.cover("concurrent-approve");
        }
        self.env.background().settle().await;
        self.env.advance_step();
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
                    match self.env.tenants().position(|tenant| &tenant.id == id) {
                        Some(index) if self.env.tenant(index).purged => {
                            *self.env.tenant_mut(index) = TenantModel::genesis(
                                id.clone(),
                                genesis_of(reply)?,
                                *actor,
                                created_by,
                            );
                            self.audit.expect_created(&mut self.env, id, created_by);
                            self.env.cover("purged-id-reused");
                        }
                        Some(index) if self.env.tenant(index).created_by != created_by => {
                            return Err(Failure::new(
                                "tenant-id-taken",
                                format!(
                                    "a racing creation of {id} by another creator returned {}",
                                    reply.status
                                ),
                            ));
                        }
                        Some(_) => {
                            self.env.cover("tenant-retry");
                        }
                        None => {
                            self.env.push_tenant(TenantModel::genesis(
                                id.clone(),
                                genesis_of(reply)?,
                                *actor,
                                created_by,
                            ));
                            self.audit.expect_created(&mut self.env, id, created_by);
                        }
                    }
                }
                Some(Intent::Deployment { tenant, deployment }) if ok(reply) => {
                    let deployments = format!(
                        "/api/v1/tenants/{}/deployments",
                        self.env.tenant(*tenant).id
                    );
                    let committed = self
                        .env
                        .commit_created(
                            &self.services.fake,
                            part.replica,
                            &deployments,
                            Auth::Bearer(&part.credential),
                            reply.clone(),
                        )
                        .await?;
                    if ok(&committed) {
                        let id = id_of(&committed)?;
                        self.env
                            .tenant_mut(*tenant)
                            .record_deployment(id, deployment);
                    }
                }
                _ => {
                    if matches!(part.action, Action::CreateTenant { .. }) {
                        match reply.code() {
                            Some("tenant-id-taken") => {
                                self.env.cover("tenant-id-taken");
                            }
                            Some("invalid-grant") => {
                                self.env.cover("grant-refused");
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
            self.env.cover("session-refreshing");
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
                    self.env.tenant(tenant).id,
                    reply.body
                ),
            ));
        }
        let Action::Approve { version, .. } = part.action else {
            return Ok(());
        };
        let code = reply.code();
        let keeps = self
            .env
            .tenant(tenant)
            .deployment(version)
            .and_then(|deployment| deployment.access.get(&part.actor))
            == Some(&Role::Administrator);
        if ok(reply) && !keeps {
            return Err(Failure::new(
                "approver-locked-out",
                format!(
                    "{:?} approved v{version} of {} out of its own access in a race",
                    part.actor,
                    self.env.tenant(tenant).id
                ),
            ));
        }
        match (reply.status, code) {
            (409, Some("approver-locked-out")) => {
                self.env.cover("lockout-refused");
            }
            (409, Some("domain-taken")) => {
                self.env.cover("domain-taken");
            }
            _ => {}
        }
        Ok(())
    }
}
