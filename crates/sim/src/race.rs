//! A concurrent step: requests from several actions reach the replicas at
//! once. Their futures run together on the trial's runtime, and whenever more
//! than one can make progress the world's scheduler picks which, by the
//! action's kind, so a race interleaves at the depot's and egress's real
//! `.await` points and replays from its recorded picks. Afterwards the model
//! is read back from the depot, which holds whatever order won, and each reply
//! is judged against the access it could have had in any order.

use crate::audit::AuditLedger;
use std::collections::BTreeMap;

use http::Method;
use mttx_testkit::Credential;
use serde_json::Value;

use crate::env::Env;
use crate::failure::{Auth, Failure, Reply};
use crate::faults::Task;
use crate::judge::{genesis_of, id_of};
use crate::people::{Actor, Role};
use crate::saml::SamlWorld;
use crate::services::ServicesWorld;
use crate::tenant::DeploymentModel;
use crate::tenant::TenantModel;
use crate::trace::Action;
use crate::trace::Intent;
use crate::world::deploy_access;
use mttx_domain::{DeviceActionKind, DevicePlatform};
use serde_json::json;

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

/// Builds the request an action sends, from the model as it stands: the
/// replica, the credential, and what the model should record if the server
/// applies it. `None` when there is nothing to send.
pub(crate) fn request_for(
    env: &mut Env,
    saml: &SamlWorld,
    services: &mut ServicesWorld,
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
    let Some(credential) = env.first_credential(actor).cloned() else {
        return Ok(None);
    };
    let replica = env.replica_slot(replica);
    let mut prepared = Prepared {
        action: action.clone(),
        replica,
        method: Method::POST,
        path: String::new(),
        credential,
        body: None,
        actor,
        tenant: env.tenant_slot(tenant),
        intent: None,
    };
    if let Action::CreateTenant { creator, .. } = action {
        let id = env.creation_id(tenant);
        let Some((body, created_by)) =
            services.creation(env, saml, actor, replica, *creator, &id)?
        else {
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
    let Some(tenant) = env.tenant_slot(tenant) else {
        return Ok(None);
    };
    let id = env.tenant(tenant).id.clone();
    let base = format!("/api/v1/tenants/{id}");
    match action {
        Action::Deploy {
            grants,
            max_devices,
            extras,
            ..
        } => {
            let access = deploy_access(env.tenant(tenant).creator, grants);
            if extras.domain {
                env.publish_dns(id.as_str());
            }
            prepared.path = format!("{base}/deployments");
            prepared.body = Some(json!({
                "config": saml.config_with(env, &id, &access, *max_devices, true, extras),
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
            let id = env.tenant(tenant).approval_target(*version);
            prepared.path = format!("{base}/deployments/{id}/approve");
            prepared.body = Some(json!({ "force": force }));
        }
        Action::DeleteTenant { .. } => {
            prepared.method = Method::DELETE;
            prepared.path = base;
        }
        Action::RestoreTenant { .. } => prepared.path = format!("{base}/restore"),
        Action::QueueDeviceAction { device, kind, .. } => {
            let Some(index) = env
                .tenant(tenant)
                .device_index(DevicePlatform::Android, *device)
            else {
                return Ok(None);
            };
            if !env.tenant(tenant).live() {
                return Ok(None);
            }
            let model = &env.tenant(tenant).devices[index];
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
            let Some(index) = env
                .tenant(tenant)
                .device_index(DevicePlatform::Android, *device)
            else {
                return Ok(None);
            };
            if !env.tenant(tenant).live() {
                return Ok(None);
            }
            let model = &env.tenant(tenant).devices[index];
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

/// Builds and sends the request for an action whose reply the caller
/// judges itself.
pub(crate) async fn send_once(
    env: &mut Env,
    saml: &SamlWorld,
    services: &mut ServicesWorld,
    action: &Action,
) -> Result<Reply, Failure> {
    let Some(request) = request_for(env, saml, services, action)? else {
        return Err(Failure::new("setup", "the action has no request to send"));
    };
    services.send(env, &request).await
}

/// Whether `action` is one request whose effect the world reads back from
/// the depot, so it can race others in one step.
pub(crate) fn can_race(env: &Env, action: &Action) -> bool {
    match action {
        Action::QueueDeviceAction {
            tenant,
            device,
            kind,
            ..
        } => {
            *kind != DeviceActionKind::Unenroll
                || env.tenant_slot(*tenant).is_none_or(|tenant| {
                    env.tenant(tenant)
                        .device_index(DevicePlatform::Android, *device)
                        .is_none_or(|index| !env.tenant(tenant).devices[index].unenrolled())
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
pub(crate) fn administers(env: &Env, action: &Action, actor: Actor, tenant: usize) -> bool {
    let model = &env.tenant(tenant);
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

impl Env {
    /// Runs one action on its own: its request, then its strict judge. The
    /// intent stays in flight until the judge has read the reply, so a call
    /// that times out or a crash after a commit leaves it for `resync`.
    pub(crate) async fn solo(
        &mut self,
        services: &mut ServicesWorld,
        saml: &mut SamlWorld,
        action: &Action,
    ) -> Result<(), Failure> {
        let Some(request) = request_for(self, saml, services, action)? else {
            return Ok(());
        };
        self.in_flight = request.intent.clone();
        let reply = services.send(self, &request).await?;
        let reply = match action {
            Action::Deploy { .. } => {
                let deployments = format!(
                    "/api/v1/tenants/{}/deployments",
                    self.tenant(request.tenant_index()).id
                );
                self.commit_created(
                    &services.fake_handle(),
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
            Action::Deploy { .. } => crate::world::judge_deploy(self, &request, &reply)?,
            Action::Approve { version, force, .. } => {
                crate::world::judge_approve(self, &request, &reply, *version, *force)?
            }
            Action::DeleteTenant { .. } => crate::lifecycle::judge_delete(self, &request, &reply)?,
            Action::RestoreTenant { .. } => {
                crate::lifecycle::judge_restore(self, &request, &reply)?
            }
            Action::QueueDeviceAction { device, kind, .. } => {
                crate::lifecycle::judge_queue(self, services, &request, &reply, *device, *kind)
                    .await?
            }
            Action::CancelDeviceAction { device, .. } => {
                crate::lifecycle::judge_cancel(self, &request, &reply, *device)?
            }
            _ => return Err(Failure::new("setup", "only solo actions are judged alone")),
        }
        self.in_flight = None;
        Ok(())
    }
}

/// Runs `actions` as one concurrent step. Returns, for each, whether it
/// applied, so a lost response can be retried by its sender.
pub(crate) async fn race(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    audit: &mut AuditLedger,
    actions: &[Action],
) -> Result<Vec<bool>, Failure> {
    let doers: Vec<crate::audit::Doer> = actions
        .iter()
        .map(|action| audit.doer_of(env, action))
        .collect();
    let doer = match doers.first() {
        Some(first) if doers.iter().all(|other| other == first) => first.clone(),
        _ => crate::audit::Doer::Unknown,
    };
    let approvers: Vec<crate::audit::Doer> = actions
        .iter()
        .filter(|action| matches!(action, Action::Approve { .. }))
        .map(|action| audit.doer_of(env, action))
        .collect();
    let approver = match approvers.first() {
        None => doer.clone(),
        Some(first) if approvers.iter().all(|other| other == first) => first.clone(),
        Some(_) => crate::audit::Doer::Unknown,
    };
    let marks = audit.audit_marks(env);
    let applied = race_step(env, services, saml, audit, actions).await?;
    audit.expect_marked(env, &marks, &doer, &approver);
    audit.judge_step(env).await?;
    Ok(applied)
}

pub(crate) async fn race_step(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    audit: &mut AuditLedger,
    actions: &[Action],
) -> Result<Vec<bool>, Failure> {
    let mut prepared = Vec::new();
    for action in actions {
        prepared.push(request_for(env, saml, services, action)?.filter(|request| {
            matches!(request.action, Action::CreateTenant { .. })
                || !request
                    .tenant
                    .is_some_and(|tenant| env.tenant(tenant).purged)
        }));
    }
    let before: Vec<Option<bool>> = prepared
        .iter()
        .map(|part| {
            part.as_ref().and_then(|part| {
                part.tenant
                    .map(|tenant| administers(env, &part.action, part.actor, tenant))
            })
        })
        .collect();
    let racing: Vec<(usize, &Prepared)> = prepared
        .iter()
        .enumerate()
        .filter_map(|(index, part)| part.as_ref().map(|part| (index, part)))
        .collect();
    let replies = env
        .run_tasks(
            racing
                .iter()
                .map(|(index, part)| {
                    (
                        format!(
                            "{index}: {} on replica-{}",
                            kind(&part.action),
                            part.replica
                        ),
                        Box::pin(services.send(env, part)) as Task<'_, Result<Reply, Failure>>,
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
                let reply: Result<Reply, Failure> = replies
                    .next()
                    .ok_or_else(|| Failure::new("scheduler", "a racing request never finished"))?;
                Some(reply?)
            }
            None => None,
        });
    }
    env.cover("concurrent-round");
    reconcile(env, services, audit, &prepared, &answered).await?;
    for ((part, reply), before) in prepared.iter().zip(&answered).zip(&before) {
        let (Some(part), Some(reply)) = (part, reply) else {
            continue;
        };
        judge_raced(env, part, reply, *before)?;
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
        env.cover("concurrent-approve");
    }
    env.background().settle().await;
    env.advance_step();
    Ok(prepared.iter().map(Option::is_some).collect())
}

/// Reads back what the race left in the depot: new tenants and
/// deployments by the replies that made them, then every tenant's state.
pub(crate) async fn reconcile(
    env: &mut Env,
    services: &mut ServicesWorld,
    audit: &mut AuditLedger,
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
                match env.tenant_index_where(|tenant| &tenant.id == id) {
                    Some(index) if env.tenant(index).purged => {
                        *env.tenant_mut(index) = TenantModel::genesis(
                            id.clone(),
                            genesis_of(reply)?,
                            *actor,
                            created_by,
                        );
                        audit.expect_created(env, id, created_by);
                        env.cover("purged-id-reused");
                    }
                    Some(index) if env.tenant(index).created_by != created_by => {
                        return Err(Failure::new(
                            "tenant-id-taken",
                            format!(
                                "a racing creation of {id} by another creator returned {}",
                                reply.status
                            ),
                        ));
                    }
                    Some(_) => {
                        env.cover("tenant-retry");
                    }
                    None => {
                        env.push_tenant(TenantModel::genesis(
                            id.clone(),
                            genesis_of(reply)?,
                            *actor,
                            created_by,
                        ));
                        audit.expect_created(env, id, created_by);
                    }
                }
            }
            Some(Intent::Deployment { tenant, deployment }) if ok(reply) => {
                let deployments = format!("/api/v1/tenants/{}/deployments", env.tenant(*tenant).id);
                let committed = env
                    .commit_created(
                        &services.fake_handle(),
                        part.replica,
                        &deployments,
                        Auth::Bearer(&part.credential),
                        reply.clone(),
                    )
                    .await?;
                if ok(&committed) {
                    let id = id_of(&committed)?;
                    env.tenant_mut(*tenant).record_deployment(id, deployment);
                }
            }
            _ => {
                if matches!(part.action, Action::CreateTenant { .. }) {
                    match reply.code() {
                        Some("tenant-id-taken") => {
                            env.cover("tenant-id-taken");
                        }
                        Some("invalid-grant") => {
                            env.cover("grant-refused");
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    env.resync(audit).await
}

/// A raced reply is wrong when no order of the race could have produced
/// it: a write that succeeded for someone who administers the tenant
/// neither before nor after, or an approval that locks out its approver.
pub(crate) fn judge_raced(
    env: &mut Env,
    part: &Prepared,
    reply: &Reply,
    before: Option<bool>,
) -> Result<(), Failure> {
    if crate::failure::refreshing(reply) {
        env.cover("session-refreshing");
        return Ok(());
    }
    let Some(tenant) = part.tenant else {
        return Ok(());
    };
    if matches!(part.action, Action::CreateTenant { .. }) {
        return Ok(());
    }
    let after = administers(env, &part.action, part.actor, tenant);
    if ok(reply) && before != Some(true) && !after {
        return Err(Failure::new(
            "effective-access",
            format!(
                "{:?} succeeded for {:?}, who administers {} neither before nor after the race: {}",
                kind(&part.action),
                part.actor,
                env.tenant(tenant).id,
                reply.body
            ),
        ));
    }
    let Action::Approve { version, .. } = part.action else {
        return Ok(());
    };
    let code = reply.code();
    let keeps = env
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
                env.tenant(tenant).id
            ),
        ));
    }
    match (reply.status, code) {
        (409, Some("approver-locked-out")) => {
            env.cover("lockout-refused");
        }
        (409, Some("domain-taken")) => {
            env.cover("domain-taken");
        }
        _ => {}
    }
    Ok(())
}
