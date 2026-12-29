//! A concurrent step: requests from several actions reach the replicas at
//! once. Their futures run together on the trial's runtime, and whenever more
//! than one can make progress the world's scheduler picks which, by the
//! action's kind, so a race interleaves at the depot's and egress's real
//! `.await` points and replays from its recorded picks. Afterwards the model
//! is read back from the depot, which holds whatever order won, and each reply
//! is judged against the access it could have had in any order.

use crate::domains::audit::AuditLedger;
use crate::run::trace::Prepared;
use std::collections::BTreeMap;

use crate::access::{Actor, Role};
use crate::domains::dispatch::request_for;
use crate::domains::saml::SamlWorld;
use crate::domains::services::ServicesWorld;
use crate::reply::{Auth, Failure, Reply};
use crate::run::trace::Action;
use crate::run::trace::Intent;
use crate::seams::faults::Task;
use crate::state::Env;
use crate::tenant::judge::{genesis_of, id_of};
use crate::tenant::model::TenantModel;
use crate::tenant::model::{ActionModel, CreatedBy, Genesis};
use android_dm_protocol::DeviceId;
use mttx_domain::{CommandKind, TenantId};
use mttx_domain::{DeviceActionKind, DevicePlatform};
use std::sync::Arc;

/// One action's request, built from the model as it stood before anything was
/// sent. A solo step and a racing round both send it through `send`, and
/// the model records what it intended once the server answers.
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
                || ((*tenant) < env.tenants.count())
                    .then_some(*tenant)
                    .is_none_or(|tenant| {
                        env.tenants
                            .at(tenant)
                            .device_index(DevicePlatform::Android, *device)
                            .is_none_or(|index| !env.tenants.at(tenant).devices[index].unenrolled())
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
    let model = &env.tenants.at(tenant);
    if model.purged {
        return false;
    }
    let access = match action {
        Action::RestoreTenant { .. } => model.active().map(|deployment| &deployment.access),
        _ if model.live() => model.active().map(|deployment| &deployment.access),
        _ => None,
    };
    access.and_then(|access| access.get(&actor)) == Some(&Role::Administrator)
}

/// Runs one action on its own: its request, then its strict judge. The
/// intent stays in flight until the judge has read the reply, so a call
/// that times out or a crash after a commit leaves it for `resync`.
pub(crate) async fn solo(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    in_flight: &mut Option<Intent>,
    action: &Action,
) -> Result<(), Failure> {
    let Some(request) = request_for(env, saml, services, action)? else {
        return Ok(());
    };
    *in_flight = request.intent.clone();
    let reply = services.send(env, &request).await?;
    let reply = match action {
        Action::Deploy { .. } => {
            let deployments = format!(
                "/api/v1/tenants/{}/deployments",
                env.tenants.at(request.tenant_index()).id
            );
            env.requests()
                .commit_created(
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
        Action::Deploy { .. } => crate::domains::drafts::judge_deploy(env, &request, &reply)?,
        Action::Approve { version, force, .. } => {
            crate::domains::drafts::judge_approve(env, &request, &reply, *version, *force)?
        }
        Action::DeleteTenant { .. } => {
            crate::domains::lifecycle::judge_delete(env, &request, &reply)?
        }
        Action::RestoreTenant { .. } => {
            crate::domains::lifecycle::judge_restore(env, &request, &reply)?
        }
        Action::QueueDeviceAction { device, kind, .. } => {
            crate::domains::lifecycle::judge_queue(env, services, &request, &reply, *device, *kind)
                .await?
        }
        Action::CancelDeviceAction { device, .. } => {
            crate::domains::lifecycle::judge_cancel(env, &request, &reply, *device)?
        }
        _ => return Err(Failure::new("setup", "only solo actions are judged alone")),
    }
    *in_flight = None;
    Ok(())
}

/// Runs `actions` as one concurrent step. Returns, for each, whether it
/// applied, so a lost response can be retried by its sender.
pub(crate) async fn race(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    audit: &mut AuditLedger,
    in_flight: &mut Option<Intent>,
    actions: &[Action],
) -> Result<Vec<bool>, Failure> {
    let doers: Vec<crate::domains::audit::Doer> = actions
        .iter()
        .map(|action| audit.doer_of(env, action))
        .collect();
    let doer = match doers.first() {
        Some(first) if doers.iter().all(|other| other == first) => first.clone(),
        _ => crate::domains::audit::Doer::Unknown,
    };
    let approvers: Vec<crate::domains::audit::Doer> = actions
        .iter()
        .filter(|action| matches!(action, Action::Approve { .. }))
        .map(|action| audit.doer_of(env, action))
        .collect();
    let approver = match approvers.first() {
        None => doer.clone(),
        Some(first) if approvers.iter().all(|other| other == first) => first.clone(),
        Some(_) => crate::domains::audit::Doer::Unknown,
    };
    let marks = audit.audit_marks(env);
    let applied = race_step(env, services, saml, audit, in_flight, actions).await?;
    audit.expect_marked(env, &marks, &doer, &approver);
    audit.judge_step(env).await?;
    Ok(applied)
}

pub(crate) async fn race_step(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    audit: &mut AuditLedger,
    in_flight: &mut Option<Intent>,
    actions: &[Action],
) -> Result<Vec<bool>, Failure> {
    let mut prepared = Vec::new();
    for action in actions {
        prepared.push(request_for(env, saml, services, action)?.filter(|request| {
            matches!(request.action, Action::CreateTenant { .. })
                || !request
                    .tenant
                    .is_some_and(|tenant| env.tenants.at(tenant).purged)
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
        .schedule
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
    env.observe.cover("concurrent-round");
    reconcile(env, services, audit, in_flight, &prepared, &answered).await?;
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
        env.observe.cover("concurrent-approve");
    }
    env.shared.background.settle().await;
    env.schedule.advance_step();
    Ok(prepared.iter().map(Option::is_some).collect())
}

/// Reads back what the race left in the depot: new tenants and
/// deployments by the replies that made them, then every tenant's state.
pub(crate) async fn reconcile(
    env: &mut Env,
    services: &mut ServicesWorld,
    audit: &mut AuditLedger,
    in_flight: &mut Option<Intent>,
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
                match env.tenants.iter().position(|tenant| &tenant.id == id) {
                    Some(index) if env.tenants.at(index).purged => {
                        *env.tenants.at_mut(index) = TenantModel::from(Genesis {
                            id: id.clone(),
                            deployment: genesis_of(reply)?,
                            creator: *actor,
                            created_by: created_by,
                        });
                        audit.expect_created(env, id, created_by);
                        env.observe.cover("purged-id-reused");
                    }
                    Some(index) if env.tenants.at(index).created_by != created_by => {
                        return Err(Failure::new(
                            "tenant-id-taken",
                            format!(
                                "a racing creation of {id} by another creator returned {}",
                                reply.status
                            ),
                        ));
                    }
                    Some(_) => {
                        env.observe.cover("tenant-retry");
                    }
                    None => {
                        env.tenants.push(TenantModel::from(Genesis {
                            id: id.clone(),
                            deployment: genesis_of(reply)?,
                            creator: *actor,
                            created_by: created_by,
                        }));
                        audit.expect_created(env, id, created_by);
                    }
                }
            }
            Some(Intent::Deployment { tenant, deployment }) if ok(reply) => {
                let deployments =
                    format!("/api/v1/tenants/{}/deployments", env.tenants.at(*tenant).id);
                let committed = env
                    .requests()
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
                    env.tenants
                        .at_mut(*tenant)
                        .record_deployment(id, deployment);
                }
            }
            _ => {
                if matches!(part.action, Action::CreateTenant { .. }) {
                    match reply.code() {
                        Some("tenant-id-taken") => {
                            env.observe.cover("tenant-id-taken");
                        }
                        Some("invalid-grant") => {
                            env.observe.cover("grant-refused");
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    let created = resync(env, in_flight.take()).await?;
    audit.expect_resynced(env, created);
    Ok(())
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
    if crate::reply::refreshing(reply) {
        env.observe.cover("session-refreshing");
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
                env.tenants.at(tenant).id,
                reply.body
            ),
        ));
    }
    let Action::Approve { version, .. } = part.action else {
        return Ok(());
    };
    let code = reply.code();
    let keeps = env
        .tenants
        .at(tenant)
        .deployment(version)
        .and_then(|deployment| deployment.access.get(&part.actor))
        == Some(&Role::Administrator);
    if ok(reply) && !keeps {
        return Err(Failure::new(
            "approver-locked-out",
            format!(
                "{:?} approved v{version} of {} out of its own access in a race",
                part.actor,
                env.tenants.at(tenant).id
            ),
        ));
    }
    match (reply.status, code) {
        (409, Some("approver-locked-out")) => {
            env.observe.cover("lockout-refused");
        }
        (409, Some("domain-taken")) => {
            env.observe.cover("domain-taken");
        }
        _ => {}
    }
    Ok(())
}

/// After a delivery crashed or timed out, reads back what the depot holds
/// for what the action touched.
pub(crate) async fn resync(
    env: &mut Env,
    intent: Option<Intent>,
) -> Result<Vec<(TenantId, CreatedBy)>, Failure> {
    let mut created_tenants = Vec::new();
    let depot = Arc::clone(&env.shared.depot);
    let fail = |error: mttx_depot::Error| Failure::new("resync", error.to_string());
    let tenants = depot.tenant_list(true).await.map_err(fail)?;
    let now = env.shared.now_unix();
    for row in tenants {
        let id = row.id.clone();
        if env.sign_in.is_home(id.as_str()) {
            continue;
        }
        let index = match env
            .tenants
            .iter()
            .position(|tenant| tenant.id == id && !tenant.purged)
        {
            Some(index) => index,
            None => {
                let Some(Intent::Creation {
                    id: created,
                    actor,
                    created_by,
                }) = &intent
                else {
                    continue;
                };
                if *created != id {
                    continue;
                }
                let Some(created_by) = *created_by else {
                    return Err(Failure::new(
                        "tenant-creators",
                        format!(
                            "tenant {id} exists after a creation with a grant the server mustn't trust"
                        ),
                    ));
                };
                let genesis = crate::state::deployment_ids(&depot, &id)
                    .await
                    .map_err(fail)?
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        Failure::new("resync", format!("tenant {id} has no deployment"))
                    })?;
                let model = TenantModel::from(Genesis {
                    id: id.clone(),
                    deployment: genesis,
                    creator: *actor,
                    created_by: created_by,
                });
                match env.tenants.iter().position(|tenant| tenant.id == id) {
                    Some(index) => *env.tenants.at_mut(index) = model,
                    None => env.tenants.push(model),
                }
                created_tenants.push((id.clone(), created_by));
                env.observe.cover("crash-created-tenant");
                env.tenants.count() - 1
            }
        };
        let mut ids = crate::state::deployment_ids(&depot, &row.id)
            .await
            .map_err(fail)?;
        ids.retain(|id| {
            env.tenants
                .at(index)
                .deployment_by_id(id.as_str())
                .is_none()
        });
        for id in ids {
            match &intent {
                Some(Intent::Deployment { tenant, deployment }) if *tenant == index => {
                    env.tenants.at_mut(index).record_deployment(id, deployment);
                }
                _ => {
                    return Err(Failure::new(
                        "resync",
                        format!(
                            "the depot holds {id} of {} that the model didn't send",
                            row.id
                        ),
                    ));
                }
            }
        }
        let active = row
            .active_deployment
            .as_ref()
            .and_then(|id| env.tenants.at(index).deployment_by_id(id.as_str()))
            .map(|deployment| deployment.version);
        let tenant = env.tenants.at_mut(index);
        tenant.active = active;
        tenant.domain = row.domain.is_some();
        match (row.deleted_at.is_some(), tenant.deleted_at.is_some()) {
            (true, false) => tenant.deleted_at = Some(now),
            (false, true) => tenant.deleted_at = None,
            _ => {}
        }
        for device in tenant.devices.iter_mut() {
            let Some(server_id) = device.server.as_ref().map(|server| server.id.clone()) else {
                continue;
            };
            let device_id = DeviceId::parse(&server_id)
                .map_err(|error| Failure::new("resync", error.to_string()))?;
            let reader = mttx_authz::testing::mint::<mttx_authz::DevicesRead, _, _>(
                mttx_authz::Identity::new(
                    mttx_authz::CallerIdentity {
                        actor: mttx_domain::Actor {
                            provider: "sim".to_owned(),
                            subject: "sim".to_owned(),
                            email: None,
                        },
                        claims: BTreeMap::new(),
                    },
                    mttx_domain::audit::Credential::Cookie,
                    None,
                    None,
                    None,
                ),
                mttx_authz::Tenant { id: row.id.clone() },
            );
            let Some(bound) = depot.device_bind(&reader, &device_id).await.map_err(fail)? else {
                continue;
            };
            let actions = depot.device_action_list(&bound).await.map_err(fail)?;
            for action in actions {
                let CommandKind::Action(kind) = action.action_type else {
                    continue;
                };
                let id = action.id.to_string();
                match device.actions.iter_mut().find(|known| known.id == id) {
                    Some(known) => known.state = action.state,
                    None => device.actions.push(ActionModel {
                        id,
                        kind,
                        state: action.state,
                    }),
                }
            }
        }
    }
    Ok(created_tenants)
}
