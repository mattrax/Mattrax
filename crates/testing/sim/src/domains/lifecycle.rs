//! Tenant lifecycle, device actions, enrollment by domain, periodic jobs,
//! replica restarts with new environment and cross-site attacks.

use crate::domains::audit::AuditLedger;
use crate::domains::saml::sso_start_body;
use crate::domains::services::ServicesWorld;
use crate::reply::confirmed;
use crate::state::Env;
use crate::tenant::model::{AndroidDevice, DeviceModel, Platform, ServerDevice};
use android_dm_protocol::{DeviceDescriptor, EncryptedResponse, EnrollmentCompleteResponse};
use mttx_api_backend::http::sign_in::handoffs::HANDOFF_COOKIE;
use mttx_domain::TenantId;
use mttx_testkit::{DeviceKey, EnrollmentStart};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{
    CommandAck, CommandOutcome, MDM_PREFIX, SyncRequest, WELL_KNOWN_ENROLLMENT, envelope,
};
use bytes::Bytes;
use http::Method;
use mttx_api_backend::identity::sso::BINDING_COOKIE;
use mttx_depot::CommandState;
use mttx_domain::{DeviceActionKind, DevicePlatform, DeviceState, EntropyRng};
use serde_json::{Value, json};

use crate::access::PUBLIC_URL;
use crate::access::ServicesMode;
use crate::access::{Actor, Role};
use crate::reply::{Auth, Failure, Reply, expect, expect_code, expect_denied};
use crate::run::config::{EVIL_ORIGIN, SESSION_COOKIE};
use crate::run::trace::Prepared;
use crate::run::trace::{Action, CsrfTarget, EnrollTwist, Job};
use crate::seams::source::Prng;
use crate::state::Replica;
use crate::tenant::model::ActionModel;

/// The resolver's host.
pub(crate) const DNS_HOST: &str = "dns.test";
/// The domain tenants claim.
use crate::run::config::DOMAIN;
/// How long a deleted tenant can be restored, in seconds.
/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &[
    "tenant-deleted",
    "tenant-restored",
    "restore-live-refused",
    "enroll-by-domain",
    "action-queued",
    "action-cancelled",
    "command-delivered",
    "device-unenrolled",
    "job-purge",
    "job-sweep",
    "job-worker",
    "csrf-approve-refused",
    "csrf-delete-refused",
    "csrf-signout-refused",
    "csrf-login-refused",
];

/// Picks a lifecycle, device action, job, restart or cross-site action.
pub(crate) fn generate(prng: &mut Prng, env: &Env) -> Option<Action> {
    let actor = prng.pick(&Actor::ALL);
    let replica = prng.below(env.replicas.count());
    let tenants = env.tenants.count();
    if tenants == 0 {
        return None;
    }
    let tenant = prng.below(tenants);
    let admin = |prng: &mut Prng| {
        if prng.chance(75) {
            env.tenants.at(tenant).creator
        } else {
            actor
        }
    };
    let with_devices: Vec<usize> = (0..tenants)
        .filter(|&index| {
            env.tenants
                .at(index)
                .platform_count(DevicePlatform::Android)
                > 0
        })
        .collect();
    Some(match prng.below(100) {
        0..=7 => Action::DeleteTenant {
            actor: admin(prng),
            replica,
            tenant,
        },
        8..=15 => Action::RestoreTenant {
            actor: admin(prng),
            replica,
            tenant,
        },
        22..=31 => Action::EnrollByDomain {
            actor,
            replica,
            tenant,
        },
        32..=51 if !with_devices.is_empty() => {
            let tenant = prng.pick(&with_devices);
            Action::QueueDeviceAction {
                actor: if prng.chance(80) {
                    env.tenants.at(tenant).creator
                } else {
                    actor
                },
                replica,
                tenant,
                device: prng.below(4),
                kind: prng.pick(&[
                    DeviceActionKind::Sync,
                    DeviceActionKind::Sync,
                    DeviceActionKind::Restart,
                    DeviceActionKind::Lock,
                    DeviceActionKind::Unenroll,
                ]),
            }
        }
        52..=59 if !with_devices.is_empty() => {
            let tenant = prng.pick(&with_devices);
            Action::CancelDeviceAction {
                actor: env.tenants.at(tenant).creator,
                replica,
                tenant,
                device: prng.below(4),
            }
        }
        60..=71 => Action::RunJob {
            replica,
            job: prng.pick(&[Job::Purge, Job::Sweep, Job::Worker]),
        },
        72..=75 if env.shared.config.services != ServicesMode::Off => Action::RestartWithEnv {
            replica,
            services: prng.chance(50),
        },
        76..=87 => Action::Csrf {
            actor,
            replica,
            tenant,
            target: prng.pick(&[
                CsrfTarget::Approve,
                CsrfTarget::DeleteTenant,
                CsrfTarget::SignOut,
                CsrfTarget::LoginAsAttacker,
            ]),
        },
        _ => Action::Advance {
            seconds: prng.pick(&[3600, 86_400, 2 * 86_400]),
        },
    })
}

fn ok(reply: &Reply) -> bool {
    (200..300).contains(&reply.status)
}

/// Acknowledges a command as completed.
pub(crate) fn completed(id: &android_dm_protocol::CommandId) -> CommandAck {
    CommandAck {
        id: id.clone(),
        outcome: CommandOutcome::Completed,
        detail: None,
    }
}

/// Whether the tenant's active configuration makes `actor` an
/// administrator, deleted or not.
pub(crate) fn admin_including_deleted(env: &Env, actor: Actor, tenant: usize) -> bool {
    !env.tenants.at(tenant).purged
        && env
            .tenants
            .at(tenant)
            .active()
            .map(|deployment| &deployment.access)
            .and_then(|access| access.get(&actor))
            == Some(&Role::Administrator)
}

pub(crate) fn tenant_path(env: &Env, tenant: usize) -> String {
    format!("/api/v1/tenants/{}", env.tenants.at(tenant).id)
}

/// Judges a tenant deletion: an administrator's deletes the tenant, anyone
/// else's is denied.
pub(crate) fn judge_delete(
    env: &mut Env,
    request: &Prepared,
    reply: &Reply,
) -> Result<(), Failure> {
    let tenant = request.tenant_index();
    if env.role_of(request.actor, tenant) != Some(Role::Administrator) {
        expect_denied(reply, "effective-access")?;
        if env.tenants.at(tenant).deleted_at.is_some() {
            env.observe.cover("delete-deleted-refused");
        }
        return Ok(());
    }
    expect(reply, "tenant-delete", |status| {
        (200..300).contains(&status)
    })?;
    env.tenants.at_mut(tenant).deleted_at = Some(env.shared.now_unix());
    env.observe.cover("tenant-deleted");
    Ok(())
}

/// Judges a tenant restore against the window it can be restored in.
pub(crate) fn judge_restore(
    env: &mut Env,
    request: &Prepared,
    reply: &Reply,
) -> Result<(), Failure> {
    let tenant = request.tenant_index();
    if !admin_including_deleted(env, request.actor, tenant) {
        expect_denied(reply, "effective-access")?;
        return Ok(());
    }
    let Some(deleted_at) = env.tenants.at(tenant).deleted_at else {
        expect_code(reply, 409, "not-deleted", "tenant-restore")?;
        env.observe.cover("restore-live-refused");
        return Ok(());
    };
    let age = env.shared.now_unix() - deleted_at;
    if ok(reply) {
        if age > crate::run::config::RESTORE_WINDOW + 1 {
            return Err(Failure::new(
                "restore-window",
                format!("a tenant deleted {age}s ago was restored"),
            ));
        }
        env.tenants.at_mut(tenant).deleted_at = None;
        env.observe.cover("tenant-restored");
    } else if reply.status == 410 && reply.code() == Some("tenant-expired") {
        if age < crate::run::config::RESTORE_WINDOW - 1 {
            return Err(Failure::new(
                "restore-window",
                format!(
                    "a tenant deleted {age}s ago couldn't be restored: {}",
                    reply.body
                ),
            ));
        }
        env.observe.cover("restore-expired");
    } else {
        return Err(Failure::new(
            "tenant-restore",
            format!(
                "restoring a tenant deleted {age}s ago returned {} {}",
                reply.status, reply.body
            ),
        ));
    }
    Ok(())
}

pub(crate) async fn discover(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    query: &str,
) -> Result<Reply, Failure> {
    mdm_send(
        env,
        services,
        replica,
        Method::GET,
        &format!("{WELL_KNOWN_ENROLLMENT}?{query}"),
        Bytes::new(),
        None,
    )
    .await
}

/// The tenant that holds the domain: live, with an active configuration
/// that claims it.
pub(crate) fn domain_holder(env: &Env) -> Option<usize> {
    env.tenants
        .iter()
        .position(|tenant| tenant.live() && tenant.domain)
}

pub(crate) async fn enroll_by_domain(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    tenant: usize,
) -> Result<(), Failure> {
    let Some(holder) = domain_holder(env) else {
        let found = discover(env, services, replica, &format!("domain={DOMAIN}")).await?;
        expect_code(&found, 404, "enrollment-not-found", "domains")?;
        env.observe.cover("domain-unclaimed-refused");
        return Ok(());
    };
    let found = discover(env, services, replica, &format!("domain={DOMAIN}")).await?;
    let found_id = found
        .body
        .get("tenant_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let android = env
        .tenants
        .at(holder)
        .active()
        .is_some_and(|deployment| deployment.android);
    let answered = if android {
        found.status == 200 && found_id.as_deref() == Some(env.tenants.at(holder).id.as_str())
    } else {
        found.status == 409 && found.code() == Some("android-enrollment-disabled")
    };
    if !answered {
        return Err(Failure::new(
            "domains",
            format!(
                "discovery for {DOMAIN} answered {} {}, but {} holds it",
                found.status,
                found.body,
                env.tenants.at(holder).id
            ),
        ));
    }
    let _ = tenant;
    enroll_android(
        env,
        services,
        actor,
        replica,
        holder,
        false,
        EnrollTwist::None,
        true,
    )
    .await?;
    env.observe.cover("enroll-by-domain");
    Ok(())
}

pub(crate) fn device_index(env: &Env, tenant: usize, device: usize) -> Option<usize> {
    env.tenants
        .at(tenant)
        .device_index(DevicePlatform::Android, device)
}

/// Judges a device action's reply. A removal request, which the request
/// builder makes for an unenroll of a device already unenrolled, removes the
/// device; any other reply is judged against the one-pending rule.
pub(crate) async fn judge_queue(
    env: &mut Env,
    services: &mut ServicesWorld,
    request: &Prepared,
    reply: &Reply,
    device: usize,
    kind: DeviceActionKind,
) -> Result<(), Failure> {
    let tenant = request.tenant_index();
    let allowed = env.role_of(request.actor, tenant) == Some(Role::Administrator);
    let index =
        device_index(env, tenant, device).expect("a queued action names an existing device");
    let model = env.tenants.at(tenant).devices[index].clone();
    let device_id = model
        .server
        .as_ref()
        .expect("an enrolled device has a server row")
        .id
        .clone();
    if request.method == Method::DELETE {
        if !allowed {
            expect_denied(reply, "effective-access")?;
            return Ok(());
        }
        expect(reply, "device-remove", |status| {
            (200..300).contains(&status)
        })?;
        env.tenants.at_mut(tenant).devices.remove(index);
        env.observe.cover("device-removed");
        return Ok(());
    }
    if !allowed {
        expect_denied(reply, "effective-access")?;
        return Ok(());
    }
    let pending = model
        .actions
        .iter()
        .any(|action| action.kind == kind && action.pending());
    if ok(reply) {
        if pending {
            return Err(Failure::new(
                "one-pending-action",
                format!("a second pending {kind:?} action was queued on {device_id}"),
            ));
        }
        let id = reply
            .body
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::new("device-action", format!("no id in {}", reply.body)))?
            .to_owned();
        env.tenants.at_mut(tenant).devices[index]
            .actions
            .push(ActionModel {
                id,
                kind,
                state: CommandState::Queued,
            });
        env.observe.cover("action-queued");
    } else if reply.status == 409 && reply.code() == Some("action-pending") {
        if !pending {
            return Err(Failure::new(
                "one-pending-action",
                format!(
                    "queueing {kind:?} on {device_id} was refused as pending, the model has none: {}",
                    reply.body
                ),
            ));
        }
        env.observe.cover("action-pending");
    } else if reply.status == 409 && reply.code() == Some("action-unsupported") {
        env.observe.cover("action-unsupported");
    } else {
        return Err(Failure::new(
            "device-action",
            format!("queueing {kind:?} returned {} {}", reply.status, reply.body),
        ));
    }
    if kind == DeviceActionKind::Unenroll && ok(reply) {
        let device_path = format!("{}/devices/{device_id}", tenant_path(env, tenant));
        let removed = env
            .requests()
            .call(
                &services.fake_handle(),
                request.replica,
                Method::DELETE,
                &device_path,
                Auth::Bearer(&request.credential),
                None,
            )
            .await?;
        expect_code(&removed, 409, "device-still-managed", "device-remove")?;
        env.observe.cover("remove-managed-refused");
    }
    Ok(())
}

/// Judges a cancellation: a queued action is cancelled, a delivered one is refused.
pub(crate) fn judge_cancel(
    env: &mut Env,
    request: &Prepared,
    reply: &Reply,
    device: usize,
) -> Result<(), Failure> {
    let tenant = request.tenant_index();
    let index =
        device_index(env, tenant, device).expect("a cancelled action names an existing device");
    let model = &env.tenants.at(tenant).devices[index];
    let position = model
        .actions
        .iter()
        .position(ActionModel::pending)
        .expect("a cancelled action has a pending action");
    let state = model.actions[position].state;
    if env.role_of(request.actor, tenant) != Some(Role::Administrator) {
        expect_denied(reply, "effective-access")?;
        return Ok(());
    }
    match state {
        CommandState::Queued => {
            expect(reply, "action-cancel", |status| status == 200)?;
            env.tenants.at_mut(tenant).devices[index].actions[position].state =
                CommandState::Cancelled;
            env.observe.cover("action-cancelled");
        }
        _ => {
            if reply.status != 409 {
                return Err(Failure::new(
                    "action-cancel",
                    format!(
                        "cancelling a delivered action returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
            env.observe.cover("cancel-delivered-refused");
        }
    }
    Ok(())
}

/// Sends a sealed management request from an enrolled device and returns
/// the opened reply.
pub(crate) async fn device_request(
    env: &mut Env,
    services: &mut ServicesWorld,
    replica: usize,
    tenant: usize,
    index: usize,
    path: &str,
    payload: &Value,
) -> Result<Reply, Failure> {
    let model = env.tenants.at(tenant).devices[index].clone();
    let android = model.platform.android();
    let sequence = android.sequence + 1;
    let plaintext =
        serde_json::to_vec(payload).map_err(|error| Failure::new("setup", error.to_string()))?;
    let mut rng = EntropyRng::new(&*env.shared.entropy);
    let mut prepared = envelope::prepare_device_request(
        &mut rng,
        &android.enrolled.server_public_key_spki_b64,
        &android.enrolled.tenant_id,
        &android.enrolled.device_id,
        &android.enrolled.server_key_id,
        "POST",
        path,
        env.shared.clock.now(),
        sequence,
        &plaintext,
    )
    .map_err(|error| Failure::new("envelope", format!("{error:?}")))?;
    let signature = android.key.sign(&prepared.signature_message);
    envelope::finish_device_request(&mut prepared, &signature);
    let body = Bytes::from(
        serde_json::to_vec(&prepared.request)
            .map_err(|error| Failure::new("setup", error.to_string()))?,
    );
    let opener = Some((&prepared.response_key, &prepared.context_hash));
    let reply = mdm_bytes(env, services, replica, path, body, opener).await?;
    env.tenants.at_mut(tenant).devices[index]
        .platform
        .android_mut()
        .sequence = sequence;
    Ok(reply)
}

/// The device ran an unenroll command: it sends its acknowledgements, reports
/// that it left and stops checking in.
pub(crate) async fn device_leaves(
    env: &mut Env,
    services: &mut ServicesWorld,
    replica: usize,
    tenant: usize,
    index: usize,
) -> Result<(), Failure> {
    let acks: Vec<CommandAck> = std::mem::take(
        &mut env.tenants.at_mut(tenant).devices[index]
            .platform
            .android_mut()
            .acks,
    );
    let sync = SyncRequest {
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: DeviceFacts {
            os_version: Some("15".to_owned()),
            sdk_int: Some(35),
            management_mode: Some(ManagementMode::DeviceOwner),
            capabilities: Default::default(),
        },
        command_acks: acks.clone(),
    };
    let payload =
        serde_json::to_value(&sync).map_err(|error| Failure::new("setup", error.to_string()))?;
    let synced = device_request(
        env,
        services,
        replica,
        tenant,
        index,
        &format!("{MDM_PREFIX}/sync"),
        &payload,
    )
    .await?;
    if synced.status == 200 {
        let device = &mut env.tenants.at_mut(tenant).devices[index];
        for ack in &acks {
            if let Some(action) = device
                .actions
                .iter_mut()
                .find(|action| action.id == ack.id.as_str())
            {
                action.state = CommandState::Completed;
            }
        }
    }
    let reported = device_request(
        env,
        services,
        replica,
        tenant,
        index,
        &format!("{MDM_PREFIX}/unenroll/report"),
        &json!({ "reason": "unenroll command" }),
    )
    .await?;
    if reported.status != 200
        || reported.body.get("state").and_then(Value::as_str) != Some("unenrolled")
    {
        return Err(Failure::new(
            "unenroll",
            format!(
                "the device's unenroll report returned {} {}",
                reported.status, reported.body
            ),
        ));
    }
    let device = &mut env.tenants.at_mut(tenant).devices[index];
    device
        .server
        .as_mut()
        .expect("an enrolled device has a server row")
        .state = DeviceState::Unenrolled;
    for action in &mut device.actions {
        if action.state == CommandState::Delivered {
            action.state = CommandState::Completed;
        }
    }
    env.observe.cover("device-unenrolled");
    Ok(())
}

/// Checks one command a device received against what was queued: a
/// cancelled action is never delivered, and an acknowledged one never again.
pub(crate) fn judge_command(
    env: &Env,
    tenant: usize,
    index: usize,
    id: &str,
) -> Result<(), Failure> {
    let device = &env.tenants.at(tenant).devices[index];
    let device_id = &device
        .server
        .as_ref()
        .expect("an enrolled device has a server row")
        .id;
    match device.actions.iter().find(|action| action.id == id) {
        Some(action) if action.state == CommandState::Cancelled => Err(Failure::new(
            "cancelled-never-delivered",
            format!("device {device_id} received cancelled action {id}"),
        )),
        Some(action) if action.state == CommandState::Completed => Err(Failure::new(
            "acknowledged-never-redelivered",
            format!("device {device_id} received acknowledged action {id} again"),
        )),
        _ => Ok(()),
    }
}

pub(crate) async fn run_job(
    env: &mut Env,
    audit: &mut AuditLedger,
    replica: usize,
    job: Job,
) -> Result<(), Failure> {
    let index = env.replicas.slot(replica);
    let state = Arc::clone(&env.replicas.at(index).state);
    let background = env.replicas.at(index).authority.background();
    match job {
        Job::Purge => {
            mttx_api_backend::jobs::purge::run_once(&state, &background).await;
            audit.purge_ran(env).await?;
        }
        Job::Sweep => {
            mttx_api_backend::jobs::sweep::run_once(&state, &background).await;
            env.observe.cover("job-sweep");
        }
        Job::Worker => {
            mttx_api_backend::jobs::worker::run_once(&state, &background).await;
            env.observe.cover("job-worker");
        }
    }
    Ok(())
}

pub(crate) async fn restart_with_env(
    env: &mut Env,
    replica: usize,
    services: bool,
) -> Result<(), Failure> {
    if env.shared.config.services == ServicesMode::Off {
        return Ok(());
    }
    let index = env.replicas.slot(replica);
    let (state, authority) = env.shared.replica_state(index, services).await?;
    let services = state.services_enabled();
    env.replicas
        .replace(index, Replica::new(state, authority, services));
    Arc::clone(&env.shared.routers).set(index, Arc::clone(&env.replicas.at(index).router));
    env.observe.cover("restart-env");
    Ok(())
}

pub(crate) async fn csrf(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    tenant: usize,
    target: CsrfTarget,
) -> Result<(), Failure> {
    let Some(credential) = env.credentials(actor).into_iter().next().cloned() else {
        return Ok(());
    };
    let refused = |reply: &Reply, what: &str| {
        if ok(reply) || reply.status == 303 {
            Err(Failure::new(
                "csrf",
                format!(
                    "a cross-site {what} from {EVIL_ORIGIN} returned {} {}",
                    reply.status, reply.body
                ),
            ))
        } else {
            Ok(())
        }
    };
    match target {
        CsrfTarget::Approve => {
            let Some(tenant) = ((tenant) < env.tenants.count()).then_some(tenant) else {
                return Ok(());
            };
            let Some(id) = env
                .tenants
                .at(tenant)
                .deployments
                .last()
                .and_then(|d| d.id.clone())
            else {
                return Ok(());
            };
            let reply = env
                .requests()
                .call(
                    &services.fake_handle(),
                    replica,
                    Method::POST,
                    &format!("{}/deployments/{id}/approve", tenant_path(env, tenant)),
                    Auth::Cookie(&credential, EVIL_ORIGIN),
                    Some(json!({ "force": true })),
                )
                .await?;
            refused(&reply, "approval")?;
            env.observe.cover("csrf-approve-refused");
        }
        CsrfTarget::DeleteTenant => {
            let Some(tenant) = ((tenant) < env.tenants.count()).then_some(tenant) else {
                return Ok(());
            };
            if env.tenants.at(tenant).purged {
                return Ok(());
            }
            let reply = env
                .requests()
                .call(
                    &services.fake_handle(),
                    replica,
                    Method::DELETE,
                    &tenant_path(env, tenant),
                    Auth::Cookie(&credential, EVIL_ORIGIN),
                    None,
                )
                .await?;
            refused(&reply, "tenant delete")?;
            env.observe.cover("csrf-delete-refused");
        }
        CsrfTarget::SignOut => {
            let reply = env
                .requests()
                .call(
                    &services.fake_handle(),
                    replica,
                    Method::DELETE,
                    "/api/v1/auth/session",
                    Auth::Cookie(&credential, EVIL_ORIGIN),
                    None,
                )
                .await?;
            refused(&reply, "sign-out")?;
            let still = env
                .requests()
                .call(
                    &services.fake_handle(),
                    replica,
                    Method::GET,
                    "/api/v1/tenants",
                    Auth::Bearer(&credential),
                    None,
                )
                .await?;
            if still.status == 401 {
                return Err(Failure::new(
                    "csrf",
                    "a cross-site sign-out ended the victim's session",
                ));
            }
            env.observe.cover("csrf-signout-refused");
        }
        CsrfTarget::LoginAsAttacker => {
            return login_csrf(env, services, actor, replica).await;
        }
    }
    Ok(())
}

pub(crate) async fn sso_start(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
) -> Result<Reply, Failure> {
    env.requests()
        .browser(
            &services.fake_handle(),
            replica,
            Method::POST,
            "/internal/auth/sso/start",
            &[("origin", PUBLIC_URL.to_owned())],
            Some(sso_start_body(env, None, None)),
        )
        .await
}

/// The attacker starts a sign-in, finishes it at the IdP as themself and
/// lands the victim's browser on the callback. The victim's browser holds
/// its own binding, not the attacker's, so no session may come of it.
pub(crate) async fn login_csrf(
    env: &mut Env,
    services: &mut ServicesWorld,
    victim: Actor,
    replica: usize,
) -> Result<(), Failure> {
    let attacker = if victim == Actor::Mallory {
        Actor::Bob
    } else {
        Actor::Mallory
    };
    let theirs = sso_start(env, services, replica).await?;
    let ours = sso_start(env, services, replica).await?;
    if theirs.status != 303 || ours.status != 303 {
        if env.shared.idp_down_for(&env.replicas, replica) {
            return Ok(());
        }
        return Err(Failure::new(
            "sign-in",
            format!(
                "starting a sign-in returned {} {}",
                theirs.status, theirs.body
            ),
        ));
    }
    let Some(location) = theirs
        .header("location")
        .and_then(|location| url::Url::parse(location).ok())
    else {
        return Err(Failure::new("sign-in", "the sign-in start has no redirect"));
    };
    let query = |key: &str| {
        location
            .query_pairs()
            .find_map(|(name, value)| (name == key).then(|| value.into_owned()))
    };
    let (Some(nonce), Some(state), Some(binding)) =
        (query("nonce"), query("state"), ours.cookie(BINDING_COOKIE))
    else {
        return Err(Failure::new(
            "sign-in",
            "the sign-in start lacks a nonce, state or binding",
        ));
    };
    let Some(code) = env.shared.idp.authorize(attacker.email().as_str(), &nonce) else {
        return Ok(());
    };
    let callback = env
        .requests()
        .browser(
            &services.fake_handle(),
            replica,
            Method::GET,
            &format!("/auth/sso/callback?code={code}&state={state}"),
            &[("cookie", format!("{BINDING_COOKIE}={binding}"))],
            None,
        )
        .await?;
    if callback.cookie(SESSION_COOKIE).is_some() {
        return Err(Failure::new(
            "login-csrf",
            format!(
                "the victim's browser was signed in as {attacker:?} through a callback it didn't start: {}",
                callback.status
            ),
        ));
    }
    env.observe.cover("csrf-login-refused");
    Ok(())
}

/// Sends a request to the management routes the server mounts outside the
/// admin API, as the `mattrax` binary does.
pub(crate) async fn mdm_send(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    method: Method,
    path: &str,
    body: Bytes,
    opener: Option<(&[u8; 32], &[u8; 32])>,
) -> Result<Reply, Failure> {
    let replica = env.replicas.slot(replica);
    let label = format!("{method} {path} on replica {replica} (management)");
    let uri: http::Uri = format!("https://mdm.test{path}")
        .parse()
        .map_err(|error| Failure::new("setup", format!("{error}")))?;
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    let response = mttx_api_backend::http::management::handle_request(
        &env.replicas.at(replica).state,
        &method,
        &uri,
        &headers,
        None,
        body,
        env.replicas.at(replica).authority.clone(),
    )
    .await;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .map_err(|error| Failure::new("setup", format!("{label}: {error}")))?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if let Some((key, context)) = opener
        && let Ok(sealed) = serde_json::from_slice::<EncryptedResponse>(&bytes)
    {
        let opened = envelope::open_response(key, context, &sealed)
            .map_err(|error| Failure::new("envelope", format!("{label}: {error:?}")))?;
        text = String::from_utf8_lossy(&opened).into_owned();
    }
    env.requests()
        .judge(&services.fake_handle(), &label, status, headers, &text)
}

/// An Android device enrolls by the tenant's token: it starts, `actor`
/// confirms in a browser, and it completes. Each answer is judged against
/// the active configuration: whether enrollment is on, whether the person confirming
/// may enroll (and enroll shared devices), and `max_devices`.
#[expect(
    clippy::too_many_arguments,
    reason = "each collaborator is passed explicitly, so the step names what it reads and writes"
)]
pub(crate) async fn enroll_android(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    tenant: usize,
    shared: bool,
    twist: EnrollTwist,
    by_email: bool,
) -> Result<(), Failure> {
    let Some(tenant) = ((tenant) < env.tenants.count()).then_some(tenant) else {
        return Ok(());
    };
    let model = &env.tenants.at(tenant);
    if model.purged {
        return Ok(());
    }
    let id = model.id.clone();
    if env
        .shared
        .depot
        .tenant_record(&id)
        .await
        .map_err(|error| Failure::new("setup", error.to_string()))?
        .map(|record| record.tenant)
        .is_none()
    {
        return Ok(());
    }
    let active = model
        .active
        .and_then(|version| model.deployment(version))
        .cloned();
    let enrolled = model
        .devices
        .iter()
        .filter(|device| device.counted())
        .count();
    let live = model.live();
    let email = actor.email();
    let start = EnrollmentStart {
        key: DeviceKey::generate_from(&*env.shared.entropy),
        mode: ManagementMode::DeviceOwner,
        tenant: (!by_email).then_some(id.clone()),
        email: by_email.then_some(email),
        device: DeviceDescriptor {
            model: "Pixel".to_owned(),
            os: "Android 15 (SDK 35)".to_owned(),
        },
    };
    let request = serde_json::to_value(start.request())
        .map_err(|error| Failure::new("setup", error.to_string()))?;
    let started = mdm(
        env,
        services,
        replica,
        &format!("{MDM_PREFIX}/enroll/sessions"),
        &request,
    )
    .await?;
    if !live {
        if started.status != 404 {
            return Err(Failure::new(
                "enrollment",
                format!(
                    "starting an enrollment in a deleted tenant returned {} {}",
                    started.status, started.body
                ),
            ));
        }
        env.observe.cover("enroll-deleted-refused");
        return Ok(());
    }
    if by_email
        && started.body.get("tenant_id").and_then(Value::as_str) != Some(id.as_str())
        && started.status == 200
    {
        return Err(Failure::new(
            "domains",
            format!(
                "enrollment by {} reached {:?}, but {id} holds the domain",
                actor.email(),
                started.body.get("tenant_id")
            ),
        ));
    }
    if !active.as_ref().is_some_and(|deployment| deployment.android) {
        expect_code(&started, 409, "android-enrollment-disabled", "enrollment")?;
        env.observe.cover("enrollment-disabled");
        return Ok(());
    }
    expect(&started, "enrollment", |status| status == 200)?;
    let (Some(session), Some(user_code)) = (
        started
            .body
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        started
            .body
            .get("user_code")
            .and_then(Value::as_str)
            .map(str::to_owned),
    ) else {
        return Err(Failure::new(
            "enrollment",
            format!("the enrollment start returned {}", started.body),
        ));
    };
    if twist == EnrollTwist::CompleteEarly {
        let early = complete(env, services, replica, &id, &session, &start.key).await?;
        expect_code(&early, 409, "handoff-pending", "single-use")?;
        env.observe.cover("complete-before-handoff");
    }
    let role = active
        .as_ref()
        .and_then(|deployment| deployment.access.get(&actor))
        .copied();
    let allowed = match role {
        Some(Role::Administrator) => true,
        Some(Role::SelfEnrollment) => !shared,
        None => false,
    };
    let device_user = if shared { "shared" } else { "self" };
    let Some(decided) = browser_confirm(
        env,
        services,
        replica,
        actor,
        Some(id.as_str()),
        &session,
        &user_code,
        Some(device_user),
        false,
    )
    .await?
    else {
        env.observe.cover("enroll-sign-in-refused");
        return Ok(());
    };
    if !allowed {
        if confirmed(&decided) {
            return Err(Failure::new(
                "effective-access",
                format!(
                    "{actor:?} ({role:?}) confirmed a {device_user} enrollment: {}",
                    decided.body
                ),
            ));
        }
        let completed = complete(env, services, replica, &id, &session, &start.key).await?;
        if (200..300).contains(&completed.status) {
            return Err(Failure::new(
                "single-use",
                format!(
                    "a device completed an enrollment {actor:?} couldn't confirm: {}",
                    completed.body
                ),
            ));
        }
        env.observe.cover("enroll-not-granted");
        return Ok(());
    }
    if !confirmed(&decided) {
        return Err(Failure::new(
            "enrollment",
            format!(
                "{actor:?} ({role:?}) couldn't confirm a {device_user} enrollment: {} {}",
                decided.status, decided.body
            ),
        ));
    }
    let full = active
        .as_ref()
        .and_then(|deployment| deployment.max_devices)
        .is_some_and(|max| enrolled >= max as usize);
    let other = (replica + 1) % env.replicas.count();
    let blocked = services.refused_by_allowance(env, tenant, replica).await?;
    let mixed = !full
        && matches!(
            twist,
            EnrollTwist::ConcurrentComplete | EnrollTwist::CompleteTwice
        )
        && blocked != services.refused_by_allowance(env, tenant, other).await?;
    let limited = !full && !mixed && blocked;
    let replies = match twist {
        EnrollTwist::ConcurrentComplete => {
            let replies = env
                .schedule
                .run_tasks(vec![
                    (
                        format!("complete on replica {replica}"),
                        Box::pin(complete(env, services, replica, &id, &session, &start.key))
                            as crate::seams::faults::Task<'_, _>,
                    ),
                    (
                        format!("complete on replica {other}"),
                        Box::pin(complete(env, services, other, &id, &session, &start.key)),
                    ),
                ])
                .await?;
            env.observe.cover("concurrent-completion");
            replies.into_iter().collect::<Result<Vec<_>, _>>()?
        }
        EnrollTwist::CompleteTwice => {
            let one = complete(env, services, replica, &id, &session, &start.key).await?;
            let two = complete(env, services, other, &id, &session, &start.key).await?;
            env.observe.cover("completion-retried");
            vec![one, two]
        }
        EnrollTwist::AgentCrashAfterPersist => {
            let lost = complete(env, services, replica, &id, &session, &start.key).await?;
            env.observe.cover("agent-crash-after-persist");
            let fresh = DeviceKey::generate_from(&*env.shared.entropy);
            let again = complete(env, services, other, &id, &session, &fresh).await?;
            if (200..300).contains(&again.status) {
                return Err(Failure::new(
                    "single-use",
                    format!(
                        "an handoff completed again with a new key after the agent abandoned it: {}",
                        again.body
                    ),
                ));
            }
            vec![lost]
        }
        EnrollTwist::None | EnrollTwist::CompleteEarly => {
            vec![complete(env, services, replica, &id, &session, &start.key).await?]
        }
    };
    let abandoned = twist == EnrollTwist::AgentCrashAfterPersist;
    if full {
        for reply in &replies {
            expect_code(reply, 409, "device-limit-reached", "max-devices")?;
        }
        env.observe.cover("max-devices-reached");
        return Ok(());
    }
    if limited {
        for reply in &replies {
            expect_code(reply, 409, "device-limit-reached", "free-devices")?;
        }
        env.observe.cover("enrollment-limit-reached");
        return Ok(());
    }
    let replies: Vec<_> = if mixed {
        for reply in &replies {
            let refused = reply.status == 409 && reply.code() == Some("device-limit-reached");
            if reply.status != 200 && !refused {
                return Err(Failure::new(
                    "free-devices",
                    format!(
                        "completing on replicas that disagree about the allowance returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
        }
        env.observe.cover("allowance-differs-by-replica");
        replies
            .into_iter()
            .filter(|reply| reply.status == 200)
            .collect()
    } else {
        replies
    };
    if replies.is_empty() {
        return Ok(());
    }
    let mut ids = BTreeSet::new();
    for reply in &replies {
        expect(reply, "enrollment", |status| status == 200)?;
        let device = reply
            .body
            .get("device_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                Failure::new("enrollment", format!("completion returned {}", reply.body))
            })?;
        ids.insert(device.to_owned());
    }
    if ids.len() != 1 {
        return Err(Failure::new(
            "single-use",
            format!("one handoff yielded devices {ids:?}"),
        ));
    }
    let device = ids.into_iter().next().unwrap_or_default();
    let enrolled: EnrollmentCompleteResponse = serde_json::from_value(replies[0].body.clone())
        .map_err(|error| {
            Failure::new(
                "enrollment",
                format!("completion returned {}: {error}", replies[0].body),
            )
        })?;
    env.tenants.at_mut(tenant).devices.push(DeviceModel {
        server: Some(ServerDevice {
            id: device,
            state: DeviceState::Enrolled,
            user: (!shared).then_some(actor),
            checked_in: false,
        }),
        platform: Platform::Android(AndroidDevice {
            key: start.key,
            enrolled,
            sequence: 0,
            acks: Vec::new(),
            executed: BTreeMap::new(),
            abandoned,
        }),
        actions: Vec::new(),
    });
    env.observe.cover(if shared {
        "enrolled-shared"
    } else {
        "enrolled-self"
    });
    Ok(())
}

/// Sends `body` to a replica's management routes. With `opener`, a sealed
/// response is opened with the request's response key first.
pub(crate) async fn mdm_bytes(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    path: &str,
    body: Bytes,
    opener: Option<(&[u8; 32], &[u8; 32])>,
) -> Result<Reply, Failure> {
    mdm_send(env, services, replica, Method::POST, path, body, opener).await
}

/// An enrolled Android device syncs with an authenticated envelope. With
/// `replay`, the same envelope is sent again to another replica, which
/// must refuse it.
pub(crate) async fn check_in(
    env: &mut Env,
    services: &mut ServicesWorld,
    replica: usize,
    tenant: usize,
    device: usize,
    replay: bool,
) -> Result<(), Failure> {
    let Some(tenant) = ((tenant) < env.tenants.count()).then_some(tenant) else {
        return Ok(());
    };
    let Some(index) = env
        .tenants
        .at(tenant)
        .device_index(DevicePlatform::Android, device)
    else {
        return Ok(());
    };
    let model = env.tenants.at(tenant).devices[index].clone();
    if model.unenrolled() || model.platform.android().abandoned {
        return Ok(());
    }
    let android = model.platform.android();
    let live = env.tenants.at(tenant).live();
    let sequence = android.sequence + 1;
    let path = format!("{MDM_PREFIX}/sync");
    let request = SyncRequest {
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: DeviceFacts {
            os_version: Some("15".to_owned()),
            sdk_int: Some(35),
            management_mode: Some(ManagementMode::DeviceOwner),
            capabilities: Default::default(),
        },
        command_acks: android.acks.clone(),
    };
    let plaintext =
        serde_json::to_vec(&request).map_err(|error| Failure::new("setup", error.to_string()))?;
    let mut rng = EntropyRng::new(&*env.shared.entropy);
    let mut prepared = envelope::prepare_device_request(
        &mut rng,
        &android.enrolled.server_public_key_spki_b64,
        &android.enrolled.tenant_id,
        &android.enrolled.device_id,
        &android.enrolled.server_key_id,
        "POST",
        &path,
        env.shared.clock.now(),
        sequence,
        &plaintext,
    )
    .map_err(|error| Failure::new("envelope", format!("{error:?}")))?;
    let signature = android.key.sign(&prepared.signature_message);
    envelope::finish_device_request(&mut prepared, &signature);
    let body = Bytes::from(
        serde_json::to_vec(&prepared.request)
            .map_err(|error| Failure::new("setup", error.to_string()))?,
    );
    let opener = Some((&prepared.response_key, &prepared.context_hash));
    let reply = mdm_bytes(env, services, replica, &path, body.clone(), opener).await?;
    if !live {
        if reply.status == 200 {
            return Err(Failure::new(
                "deleted-is-gone",
                format!(
                    "a device of deleted tenant {} synced",
                    env.tenants.at(tenant).id
                ),
            ));
        }
        env.tenants.at_mut(tenant).devices[index]
            .platform
            .android_mut()
            .sequence = sequence;
        env.observe.cover("deleted-device-refused");
        return Ok(());
    }
    if reply.status != 200 {
        return Err(Failure::new(
            "check-in",
            format!(
                "an enrolled device's sync returned {} {}",
                reply.status, reply.body
            ),
        ));
    }
    if replay {
        let again = mdm_bytes(env, services, replica + 1, &path, body, opener).await?;
        if (200..300).contains(&again.status) {
            return Err(Failure::new(
                "no-replay",
                format!("a replayed sync envelope was accepted: {}", again.body),
            ));
        }
        env.observe.cover("replay-refused");
    }
    let response: android_dm_protocol::SyncResponse = serde_json::from_value(reply.body.clone())
        .map_err(|error| {
            Failure::new(
                "check-in",
                format!("the sync response doesn't decode: {error}: {}", reply.body),
            )
        })?;
    for command in &response.commands {
        judge_command(env, tenant, index, command.id().as_str())?;
    }
    let stored = &mut env.tenants.at_mut(tenant).devices[index];
    stored.platform.android_mut().sequence = sequence;
    stored
        .server
        .as_mut()
        .expect("an enrolled device has a server row")
        .checked_in = true;
    let acks = std::mem::take(&mut stored.platform.android_mut().acks);
    for ack in acks {
        if let Some(action) = stored
            .actions
            .iter_mut()
            .find(|action| action.id == ack.id.as_str())
        {
            action.state = CommandState::Completed;
        }
    }
    let mut unenroll = false;
    let mut redelivered = false;
    for command in &response.commands {
        let id = command.id().as_str().to_owned();
        let android = stored.platform.android_mut();
        let count = android.executed.entry(id.clone()).or_insert(0);
        if *count == 0 {
            *count = 1;
            let ack = if matches!(command, android_dm_protocol::Command::Unenroll { .. }) {
                CommandAck {
                    id: command.id().clone(),
                    outcome: CommandOutcome::Received,
                    detail: None,
                }
            } else {
                completed(command.id())
            };
            android.acks.push(ack);
        } else {
            redelivered = true;
        }
        if let Some(action) = stored.actions.iter_mut().find(|action| action.id == id)
            && action.state == CommandState::Queued
        {
            action.state = CommandState::Delivered;
            if action.kind == DeviceActionKind::Unenroll
                && let Some(server) = stored.server.as_mut()
                && server.state == DeviceState::Enrolled
            {
                server.state = DeviceState::Unenrolling;
            }
        }
        if matches!(command, android_dm_protocol::Command::Unenroll { .. }) {
            unenroll = true;
        }
    }
    if redelivered {
        env.observe.cover("command-redelivered");
    }
    env.observe.cover("check-in");
    if !response.commands.is_empty() {
        env.observe.cover("command-delivered");
    }
    if unenroll {
        device_leaves(env, services, replica, tenant, index).await?;
    }
    Ok(())
}

pub(crate) async fn complete(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    tenant: &TenantId,
    session: &str,
    key: &DeviceKey,
) -> Result<Reply, Failure> {
    let signing_input = envelope::enrollment_proof_signing_input(session, &key.public_key())
        .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
    let proof = envelope::assemble_enrollment_proof(
        &signing_input,
        &key.sign_der(signing_input.as_bytes()),
    )
    .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
    mdm(
        env,
        services,
        replica,
        &format!("{MDM_PREFIX}/enroll/sessions/{session}/complete"),
        &json!({ "tenant_id": tenant, "proof": proof }),
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "each collaborator is passed explicitly, so the step names what it reads and writes"
)]
pub(crate) async fn browser_confirm(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    actor: Actor,
    tenant: Option<&str>,
    handoff: &str,
    user_code: &str,
    device_user: Option<&str>,
    wrong_code_first: bool,
) -> Result<Option<Reply>, Failure> {
    let origin = ("origin", PUBLIC_URL.to_owned());
    let start = env
        .requests()
        .browser(
            &services.fake_handle(),
            replica,
            Method::POST,
            "/internal/auth/sso/start",
            std::slice::from_ref(&origin),
            Some(sso_start_body(env, tenant, Some(handoff))),
        )
        .await?;
    if start.status != 303 {
        if env.shared.idp_down_for(&env.replicas, replica) {
            return Ok(None);
        }
        return Err(Failure::new(
            "sign-in",
            format!(
                "starting a sign-in returned {} {}",
                start.status, start.body
            ),
        ));
    }
    let location = start
        .header("location")
        .and_then(|location| url::Url::parse(location).ok())
        .ok_or_else(|| Failure::new("sign-in", "the sign-in start has no redirect"))?;
    let query = |key: &str| {
        location
            .query_pairs()
            .find_map(|(name, value)| (name == key).then(|| value.into_owned()))
    };
    let (Some(nonce), Some(state), Some(binding)) =
        (query("nonce"), query("state"), start.cookie(BINDING_COOKIE))
    else {
        return Err(Failure::new(
            "sign-in",
            format!("the sign-in start redirected to {location} without a nonce, state or binding"),
        ));
    };
    let Some(code) = env.shared.idp.authorize(actor.email().as_str(), &nonce) else {
        return Ok(None);
    };
    let callback = env
        .requests()
        .browser(
            &services.fake_handle(),
            replica,
            Method::GET,
            &format!("/auth/sso/callback?code={code}&state={state}"),
            &[("cookie", format!("{BINDING_COOKIE}={binding}"))],
            None,
        )
        .await?;
    let Some(handoff_cookie) = callback.cookie(HANDOFF_COOKIE) else {
        if (400..500).contains(&callback.status) {
            return Ok(Some(callback));
        }
        return Err(Failure::new(
            "sign-in",
            format!(
                "the callback returned {} {} without an handoff cookie",
                callback.status, callback.body
            ),
        ));
    };
    let headers = [
        origin,
        ("cookie", format!("{HANDOFF_COOKIE}={handoff_cookie}")),
    ];
    let path = format!("/internal/handoffs/{handoff}/confirm");
    let decide = |code: String| {
        let mut body = json!({ "user_code": code });
        if let Some(ownership) = device_user {
            body["ownership"] = json!(ownership);
        }
        body
    };
    if wrong_code_first {
        let wrong = env
            .requests()
            .browser(
                &services.fake_handle(),
                replica,
                Method::POST,
                &path,
                &headers,
                Some(decide("WRONG-CODE".to_owned())),
            )
            .await?;
        if confirmed(&wrong) {
            return Err(Failure::new(
                "single-use",
                format!("a wrong code confirmed {handoff}: {}", wrong.body),
            ));
        }
    }
    let decided = env
        .requests()
        .browser(
            &services.fake_handle(),
            replica,
            Method::POST,
            &path,
            &headers,
            Some(decide(user_code.to_owned())),
        )
        .await?;
    if wrong_code_first && confirmed(&decided) {
        return Err(Failure::new(
            "single-use",
            format!("handoff {handoff} was confirmed after a wrong code denied it"),
        ));
    }
    if confirmed(&decided) {
        let again = env
            .requests()
            .browser(
                &services.fake_handle(),
                replica,
                Method::POST,
                &path,
                &headers,
                Some(decide(user_code.to_owned())),
            )
            .await?;
        if confirmed(&again) {
            return Err(Failure::new(
                "single-use",
                format!("handoff {handoff} was confirmed twice"),
            ));
        }
    }
    Ok(Some(decided))
}

/// Sends an unauthenticated request to a replica's Android management routes.
pub(crate) async fn mdm(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    path: &str,
    body: &Value,
) -> Result<Reply, Failure> {
    mdm_bytes(
        env,
        services,
        replica,
        path,
        Bytes::from(body.to_string()),
        None,
    )
    .await
}
