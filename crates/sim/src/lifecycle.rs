//! Tenant lifecycle, device actions, enrollment by domain, periodic jobs,
//! replica restarts with new environment and cross-site attacks.
#![expect(
    clippy::disallowed_types,
    reason = "the resolver's lock guards plain data and is never held across an await"
)]

use std::sync::{Arc, Mutex, PoisonError};

use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{
    CommandAck, CommandOutcome, MDM_PREFIX, SyncRequest, WELL_KNOWN_ENROLLMENT, envelope,
};
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_api_backend::sso::BINDING_COOKIE;
use mttx_domain::{EntropyRng, TenantId};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use serde_json::{Value, json};

use crate::actions::{Action, Actor, CsrfTarget, DeviceActionKind, EnrollTwist, Job, Role};
use crate::trial::Prng;
use crate::world::{
    ActionModel, ActionState, Auth, EVIL_ORIGIN, Failure, Outcome, PUBLIC_URL, Replica, Reply,
    SESSION_COOKIE, ServicesMode, World, expect, expect_denied,
};

/// The resolver's host.
pub(crate) const DNS_HOST: &str = "dns.test";
/// The domain tenants claim.
pub(crate) const DOMAIN: &str = "example.test";
/// How long a deleted tenant can be restored, in seconds.
pub(crate) const RESTORE_WINDOW: i64 = 30 * 24 * 3600;

/// A DNS-over-HTTPS resolver. Each tenant that claims the domain publishes a
/// TXT record naming itself at `_mattrax.example.test`.
#[derive(Default)]
pub(crate) struct Dns {
    records: Mutex<Vec<String>>,
}

impl Dns {
    pub(crate) fn publish(&self, tenant: &str) {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        if !records.iter().any(|record| record == tenant) {
            records.push(tenant.to_owned());
        }
    }
}

impl Egress for Dns {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let name = request
            .url
            .query_pairs()
            .find_map(|(key, value)| (key == "name").then(|| value.into_owned()))
            .unwrap_or_default();
        let answers: Vec<Value> = if name.trim_end_matches('.') == format!("_mattrax.{DOMAIN}") {
            self.records
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .map(|record| json!({ "data": format!("\"{record}\"") }))
                .collect()
        } else {
            Vec::new()
        };
        Box::pin(async move {
            let mut headers = HeaderMap::new();
            headers.insert(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/dns-json"),
            );
            Ok(Response {
                status: StatusCode::OK,
                headers,
                body: Bytes::from(json!({ "Answer": answers }).to_string()),
            })
        })
    }
}

/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &[
    "tenant-deleted",
    "tenant-restored",
    "restore-live-refused",
    "token-rotated",
    "rotated-token-dead",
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
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Option<Action> {
    let actor = prng.pick(&Actor::ALL);
    let replica = prng.below(world.replicas());
    let tenants = world.tenants.len();
    if tenants == 0 {
        return None;
    }
    let tenant = prng.below(tenants);
    let admin = |prng: &mut Prng| {
        if prng.chance(75) {
            world.tenants[tenant].creator
        } else {
            actor
        }
    };
    let with_devices: Vec<usize> = (0..tenants)
        .filter(|&index| !world.tenants[index].devices.is_empty())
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
        16..=21 => Action::RotateEnrollmentToken {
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
                    world.tenants[tenant].creator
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
                actor: world.tenants[tenant].creator,
                replica,
                tenant,
                device: prng.below(4),
            }
        }
        60..=71 => Action::RunJob {
            replica,
            job: prng.pick(&[Job::Purge, Job::Heartbeat, Job::Sweep, Job::Worker]),
        },
        72..=75 if world.config().services != ServicesMode::Off => Action::RestartWithEnv {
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

fn code(reply: &Reply) -> Option<&str> {
    reply.body.get("code").and_then(Value::as_str)
}

fn ok(reply: &Reply) -> bool {
    (200..300).contains(&reply.status)
}

impl World {
    /// Whether the tenant's active configuration makes `actor` an
    /// administrator, deleted or not.
    fn admin_including_deleted(&self, actor: Actor, tenant: usize) -> bool {
        !self.tenants[tenant].purged
            && self.tenants[tenant]
                .active_access()
                .and_then(|access| access.get(&actor))
                == Some(&Role::Administrator)
    }

    fn tenant_path(&self, tenant: usize) -> String {
        format!("/api/v1/tenants/{}", self.tenants[tenant].id)
    }

    pub(crate) async fn delete_tenant(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        if self.tenants[tenant].purged {
            return Ok(Outcome::Skipped);
        }
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let reply = self
            .call(
                replica,
                Method::DELETE,
                &self.tenant_path(tenant),
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            if self.tenants[tenant].deleted_at.is_some() {
                self.coverage.insert("delete-deleted-refused");
            }
            return Ok(Outcome::Applied);
        }
        expect(&reply, "tenant-delete", |status| {
            (200..300).contains(&status)
        })?;
        self.tenants[tenant].deleted_at = Some(self.now_unix());
        self.coverage.insert("tenant-deleted");
        Ok(Outcome::Applied)
    }

    pub(crate) async fn restore_tenant(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        if self.tenants[tenant].purged {
            return Ok(Outcome::Skipped);
        }
        let allowed = self.admin_including_deleted(actor, tenant);
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("{}/restore", self.tenant_path(tenant)),
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        }
        let Some(deleted_at) = self.tenants[tenant].deleted_at else {
            if reply.status != 409 || code(&reply) != Some("not-deleted") {
                return Err(Failure::new(
                    "tenant-restore",
                    format!(
                        "restoring a live tenant returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
            self.coverage.insert("restore-live-refused");
            return Ok(Outcome::Applied);
        };
        let age = self.now_unix() - deleted_at;
        if ok(&reply) {
            if age > RESTORE_WINDOW + 1 {
                return Err(Failure::new(
                    "restore-window",
                    format!("a tenant deleted {age}s ago was restored"),
                ));
            }
            self.tenants[tenant].deleted_at = None;
            self.coverage.insert("tenant-restored");
        } else if reply.status == 410 && code(&reply) == Some("tenant-expired") {
            if age < RESTORE_WINDOW - 1 {
                return Err(Failure::new(
                    "restore-window",
                    format!(
                        "a tenant deleted {age}s ago couldn't be restored: {}",
                        reply.body
                    ),
                ));
            }
            self.coverage.insert("restore-expired");
        } else {
            return Err(Failure::new(
                "tenant-restore",
                format!(
                    "restoring a tenant deleted {age}s ago returned {} {}",
                    reply.status, reply.body
                ),
            ));
        }
        Ok(Outcome::Applied)
    }

    pub(crate) async fn enrollment_token(&self, tenant: usize) -> Result<Option<String>, Failure> {
        let id = TenantId::parse(&self.tenants[tenant].id)
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        self.shared
            .depot
            .tenant_enrollment_token(&id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))
    }

    async fn discover(&self, replica: usize, query: &str) -> Result<Reply, Failure> {
        self.mdm_send(
            replica,
            Method::GET,
            &format!("{WELL_KNOWN_ENROLLMENT}?{query}"),
            Bytes::new(),
            None,
        )
        .await
    }

    pub(crate) async fn rotate_enrollment_token(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        if self.tenants[tenant].purged {
            return Ok(Outcome::Skipped);
        }
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let before = self.enrollment_token(tenant).await?;
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("{}/enrollment-token", self.tenant_path(tenant)),
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        }
        expect(&reply, "token-rotation", |status| status == 200)?;
        if let Some(old) = before {
            self.tenants[tenant].old_tokens.push(old);
        }
        self.coverage.insert("token-rotated");
        let android = self.tenants[tenant]
            .active_deployment()
            .is_some_and(|deployment| deployment.android);
        let current = self.enrollment_token(tenant).await?;
        let olds = self.tenants[tenant].old_tokens.clone();
        for old in &olds {
            let found = self.discover(replica + 1, &format!("token={old}")).await?;
            if found.status != 404 || code(&found) != Some("tenant-not-found") {
                return Err(Failure::new(
                    "rotated-token-dead",
                    format!(
                        "a rotated-away enrollment token still finds a tenant: {} {}",
                        found.status, found.body
                    ),
                ));
            }
        }
        self.coverage.insert("rotated-token-dead");
        if android && let Some(current) = current {
            let found = self
                .discover(replica + 1, &format!("token={current}"))
                .await?;
            if found.status != 200 {
                return Err(Failure::new(
                    "token-rotation",
                    format!(
                        "the new enrollment token finds no tenant: {} {}",
                        found.status, found.body
                    ),
                ));
            }
        }
        Ok(Outcome::Applied)
    }

    /// The tenant that holds the domain: live, with an active configuration
    /// that claims it.
    pub(crate) fn domain_holder(&self) -> Option<usize> {
        self.tenants
            .iter()
            .position(|tenant| tenant.live() && tenant.domain)
    }

    pub(crate) async fn enroll_by_domain(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        let Some(holder) = self.domain_holder() else {
            let found = self.discover(replica, &format!("domain={DOMAIN}")).await?;
            if found.status != 404 || code(&found) != Some("tenant-not-found") {
                return Err(Failure::new(
                    "domains",
                    format!(
                        "no live tenant claims {DOMAIN}, yet discovery answered {} {}",
                        found.status, found.body
                    ),
                ));
            }
            self.coverage.insert("domain-unclaimed-refused");
            return Ok(Outcome::Applied);
        };
        let found = self.discover(replica, &format!("domain={DOMAIN}")).await?;
        let found_id = found
            .body
            .get("tenant_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let android = self.tenants[holder]
            .active_deployment()
            .is_some_and(|deployment| deployment.android);
        let answered = if android {
            found.status == 200 && found_id.as_deref() == Some(self.tenants[holder].id.as_str())
        } else {
            found.status == 409 && code(&found) == Some("android-enrollment-disabled")
        };
        if !answered {
            return Err(Failure::new(
                "domains",
                format!(
                    "discovery for {DOMAIN} answered {} {}, but {} holds it",
                    found.status, found.body, self.tenants[holder].id
                ),
            ));
        }
        let _ = tenant;
        let outcome = self
            .enroll_android(actor, replica, holder, false, EnrollTwist::None, true)
            .await?;
        self.coverage.insert("enroll-by-domain");
        Ok(outcome)
    }

    fn device_index(&self, tenant: usize, device: usize) -> Option<usize> {
        let devices = &self.tenants[tenant].devices;
        (!devices.is_empty()).then(|| device % devices.len())
    }

    pub(crate) async fn queue_device_action(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
        kind: DeviceActionKind,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if !self.tenants[tenant].live() {
            return Ok(Outcome::Skipped);
        }
        let Some(index) = self.device_index(tenant, device) else {
            return Ok(Outcome::Skipped);
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let model = self.tenants[tenant].devices[index].clone();
        let device_path = format!("{}/devices/{}", self.tenant_path(tenant), model.id);
        if kind == DeviceActionKind::Unenroll && model.unenrolled {
            let reply = self
                .call(
                    replica,
                    Method::DELETE,
                    &device_path,
                    Auth::Bearer(&credential),
                    None,
                )
                .await?;
            if !allowed {
                expect_denied(&reply, "effective-access")?;
                return Ok(Outcome::Applied);
            }
            expect(&reply, "device-remove", |status| {
                (200..300).contains(&status)
            })?;
            self.tenants[tenant].devices.remove(index);
            self.coverage.insert("device-removed");
            return Ok(Outcome::Applied);
        }
        let body = match kind {
            DeviceActionKind::Sync => json!({ "type": "sync" }),
            DeviceActionKind::Restart => json!({ "type": "restart" }),
            DeviceActionKind::Lock => json!({ "type": "lock" }),
            DeviceActionKind::Unenroll => json!({ "type": "unenroll" }),
        };
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("{device_path}/actions"),
                Auth::Bearer(&credential),
                Some(body),
            )
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        }
        let pending = model.actions.iter().any(|action| {
            action.kind == kind
                && matches!(action.state, ActionState::Queued | ActionState::Delivered)
        });
        if ok(&reply) {
            if pending {
                return Err(Failure::new(
                    "one-pending-action",
                    format!(
                        "a second pending {kind:?} action was queued on {}",
                        model.id
                    ),
                ));
            }
            let id = reply
                .body
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| Failure::new("device-action", format!("no id in {}", reply.body)))?
                .to_owned();
            self.tenants[tenant].devices[index]
                .actions
                .push(ActionModel {
                    id,
                    kind,
                    state: ActionState::Queued,
                });
            self.coverage.insert("action-queued");
        } else if reply.status == 409 && code(&reply) == Some("action-pending") {
            if !pending {
                return Err(Failure::new(
                    "one-pending-action",
                    format!(
                        "queueing {kind:?} on {} was refused as pending, the model has none: {}",
                        model.id, reply.body
                    ),
                ));
            }
            self.coverage.insert("action-pending");
        } else if reply.status == 409 && code(&reply) == Some("action-unsupported") {
            self.coverage.insert("action-unsupported");
        } else {
            return Err(Failure::new(
                "device-action",
                format!("queueing {kind:?} returned {} {}", reply.status, reply.body),
            ));
        }
        if kind == DeviceActionKind::Unenroll && ok(&reply) {
            let removed = self
                .call(
                    replica,
                    Method::DELETE,
                    &device_path,
                    Auth::Bearer(&credential),
                    None,
                )
                .await?;
            if removed.status != 409 || code(&removed) != Some("device-still-managed") {
                return Err(Failure::new(
                    "device-remove",
                    format!(
                        "removing a managed device returned {} {}",
                        removed.status, removed.body
                    ),
                ));
            }
            self.coverage.insert("remove-managed-refused");
        }
        Ok(Outcome::Applied)
    }

    pub(crate) async fn cancel_device_action(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if !self.tenants[tenant].live() {
            return Ok(Outcome::Skipped);
        }
        let Some(index) = self.device_index(tenant, device) else {
            return Ok(Outcome::Skipped);
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let model = &self.tenants[tenant].devices[index];
        let Some(position) = model.actions.iter().position(|action| {
            matches!(action.state, ActionState::Queued | ActionState::Delivered)
        }) else {
            return Ok(Outcome::Skipped);
        };
        let action = model.actions[position].clone();
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let path = format!(
            "{}/devices/{}/actions/{}",
            self.tenant_path(tenant),
            model.id,
            action.id
        );
        let reply = self
            .call(
                replica,
                Method::DELETE,
                &path,
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        }
        match action.state {
            ActionState::Queued => {
                expect(&reply, "action-cancel", |status| status == 200)?;
                self.tenants[tenant].devices[index].actions[position].state =
                    ActionState::Cancelled;
                self.coverage.insert("action-cancelled");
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
                self.coverage.insert("cancel-delivered-refused");
            }
        }
        Ok(Outcome::Applied)
    }

    /// Sends a sealed management request from an enrolled device and returns
    /// the opened reply.
    pub(crate) async fn device_request(
        &mut self,
        replica: usize,
        tenant: usize,
        index: usize,
        path: &str,
        payload: &Value,
    ) -> Result<Reply, Failure> {
        let model = self.tenants[tenant].devices[index].clone();
        let sequence = model.sequence + 1;
        let plaintext = serde_json::to_vec(payload)
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let mut rng = EntropyRng::new(&*self.shared.entropy);
        let mut prepared = envelope::prepare_device_request(
            &mut rng,
            &model.enrolled.server_public_key_spki_b64,
            &model.enrolled.tenant_id,
            &model.enrolled.device_id,
            &model.enrolled.server_key_id,
            "POST",
            path,
            self.shared.clock.now(),
            sequence,
            &plaintext,
        )
        .map_err(|error| Failure::new("envelope", format!("{error:?}")))?;
        let signature = model.key.sign(&prepared.signature_message);
        envelope::finish_device_request(&mut prepared, &signature);
        let body = Bytes::from(
            serde_json::to_vec(&prepared.request)
                .map_err(|error| Failure::new("setup", error.to_string()))?,
        );
        let opener = Some((&prepared.response_key, &prepared.context_hash));
        let reply = self.mdm_bytes(replica, path, body, opener).await?;
        self.tenants[tenant].devices[index].sequence = sequence;
        Ok(reply)
    }

    /// The device ran an unenroll command: it sends its acknowledgements, reports
    /// that it left and stops checking in.
    pub(crate) async fn device_leaves(
        &mut self,
        replica: usize,
        tenant: usize,
        index: usize,
    ) -> Result<(), Failure> {
        let acks: Vec<CommandAck> = std::mem::take(&mut self.tenants[tenant].devices[index].acks);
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
        let payload = serde_json::to_value(&sync)
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let synced = self
            .device_request(
                replica,
                tenant,
                index,
                &format!("{MDM_PREFIX}/sync"),
                &payload,
            )
            .await?;
        if synced.status == 200 {
            let device = &mut self.tenants[tenant].devices[index];
            for ack in &acks {
                if let Some(action) = device
                    .actions
                    .iter_mut()
                    .find(|action| action.id == ack.id.as_str())
                {
                    action.state = ActionState::Done;
                }
            }
        }
        let reported = self
            .device_request(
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
        let device = &mut self.tenants[tenant].devices[index];
        device.unenrolled = true;
        for action in &mut device.actions {
            if action.state == ActionState::Delivered {
                action.state = ActionState::Done;
            }
        }
        self.coverage.insert("device-unenrolled");
        Ok(())
    }

    /// Checks one command a device received against what was queued: a
    /// cancelled action is never delivered, and an acknowledged one never again.
    pub(crate) fn judge_command(
        &self,
        tenant: usize,
        index: usize,
        id: &str,
    ) -> Result<(), Failure> {
        let device = &self.tenants[tenant].devices[index];
        match device.actions.iter().find(|action| action.id == id) {
            Some(action) if action.state == ActionState::Cancelled => Err(Failure::new(
                "cancelled-never-delivered",
                format!("device {} received cancelled action {id}", device.id),
            )),
            Some(action) if action.state == ActionState::Done => Err(Failure::new(
                "acknowledged-never-redelivered",
                format!(
                    "device {} received acknowledged action {id} again",
                    device.id
                ),
            )),
            _ => Ok(()),
        }
    }

    pub(crate) async fn run_job(&mut self, replica: usize, job: Job) -> Result<Outcome, Failure> {
        let index = self.replica(replica);
        let state = Arc::clone(&self.replicas[index].state);
        match job {
            Job::Purge => {
                mttx_api_backend::purge::run_once(&state).await;
                self.coverage.insert("job-purge");
                self.resync_purged(true).await?;
            }
            Job::Heartbeat => {
                mttx_api_backend::services::run_once(&state).await;
                self.coverage.insert("job-heartbeat");
            }
            Job::Sweep => {
                mttx_api_backend::sweep::run_once(&state).await;
                self.coverage.insert("job-sweep");
            }
            Job::Worker => {
                mttx_api_backend::worker::run_once(&state).await;
                self.coverage.insert("job-worker");
            }
        }
        Ok(Outcome::Applied)
    }

    /// Marks the tenants a purge removed. A tenant may only go once its restore
    /// window has passed; with `complete`, every such tenant must have gone
    /// unless something outside the server could stop it.
    pub(crate) async fn resync_purged(&mut self, complete: bool) -> Result<(), Failure> {
        let now = self.now_unix();
        let services_off = self.config().services == ServicesMode::Off;
        for tenant in 0..self.tenants.len() {
            let Some(deleted_at) = self.tenants[tenant].deleted_at else {
                continue;
            };
            if self.tenants[tenant].purged {
                continue;
            }
            let id = TenantId::parse(&self.tenants[tenant].id)
                .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
            let present = self
                .shared
                .depot
                .tenant_get_any(&id)
                .await
                .map_err(|error| Failure::new("setup", error.to_string()))?
                .is_some();
            let age = now - deleted_at;
            if !present {
                if age < RESTORE_WINDOW - 1 {
                    return Err(Failure::new(
                        "purge-window",
                        format!("tenant {id} was purged {age}s after it was deleted"),
                    ));
                }
                self.tenants[tenant].purged = true;
                self.tenants[tenant].domain = false;
                self.coverage.insert("tenant-purged");
            } else if complete && services_off && age > RESTORE_WINDOW + 1 {
                return Err(Failure::new(
                    "purge-window",
                    format!("tenant {id}, deleted {age}s ago, survived a purge"),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn restart_with_env(
        &mut self,
        replica: usize,
        services: bool,
    ) -> Result<Outcome, Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(Outcome::Skipped);
        }
        let index = self.replica(replica);
        let state = self.shared.state(services)?;
        let services = state.services_enabled();
        self.replicas[index] = Replica::new(state, services);
        self.routers
            .set(index, Arc::clone(&self.replicas[index].router));
        self.coverage.insert("restart-env");
        Ok(Outcome::Applied)
    }

    pub(crate) async fn csrf(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        target: CsrfTarget,
    ) -> Result<Outcome, Failure> {
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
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
                let Some(tenant) = self.tenant(tenant) else {
                    return Ok(Outcome::Skipped);
                };
                let Some(version) = self.tenants[tenant].deployments.last().map(|d| d.version)
                else {
                    return Ok(Outcome::Skipped);
                };
                let reply = self
                    .call(
                        replica,
                        Method::POST,
                        &format!("{}/deployments/{version}/approve", self.tenant_path(tenant)),
                        Auth::Cookie(&credential, EVIL_ORIGIN),
                        Some(json!({ "force": true })),
                    )
                    .await?;
                refused(&reply, "approval")?;
                self.coverage.insert("csrf-approve-refused");
            }
            CsrfTarget::DeleteTenant => {
                let Some(tenant) = self.tenant(tenant) else {
                    return Ok(Outcome::Skipped);
                };
                if self.tenants[tenant].purged {
                    return Ok(Outcome::Skipped);
                }
                let reply = self
                    .call(
                        replica,
                        Method::DELETE,
                        &self.tenant_path(tenant),
                        Auth::Cookie(&credential, EVIL_ORIGIN),
                        None,
                    )
                    .await?;
                refused(&reply, "tenant delete")?;
                self.coverage.insert("csrf-delete-refused");
            }
            CsrfTarget::SignOut => {
                let reply = self
                    .call(
                        replica,
                        Method::DELETE,
                        "/auth/session",
                        Auth::Cookie(&credential, EVIL_ORIGIN),
                        None,
                    )
                    .await?;
                refused(&reply, "sign-out")?;
                let still = self
                    .call(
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
                self.coverage.insert("csrf-signout-refused");
            }
            CsrfTarget::LoginAsAttacker => {
                return self.login_csrf(actor, replica).await;
            }
        }
        Ok(Outcome::Applied)
    }

    async fn sso_start(&self, replica: usize) -> Result<Reply, Failure> {
        self.browser(
            replica,
            Method::POST,
            "/auth/sso/start",
            &[("origin", PUBLIC_URL.to_owned())],
            Some(json!({ "provider": "mattrax", "return_to": "/" })),
        )
        .await
    }

    /// The attacker starts a sign-in, finishes it at the IdP as themself and
    /// lands the victim's browser on the callback. The victim's browser holds
    /// its own binding, not the attacker's, so no session may come of it.
    async fn login_csrf(&mut self, victim: Actor, replica: usize) -> Result<Outcome, Failure> {
        let attacker = if victim == Actor::Mallory {
            Actor::Bob
        } else {
            Actor::Mallory
        };
        let theirs = self.sso_start(replica).await?;
        let ours = self.sso_start(replica).await?;
        if theirs.status != 303 || ours.status != 303 {
            if self.shared.idp.is_down() {
                return Ok(Outcome::Skipped);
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
        let Some(code) = self.shared.idp.authorize(&attacker.email(), &nonce) else {
            return Ok(Outcome::Skipped);
        };
        let callback = self
            .browser(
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
        self.coverage.insert("csrf-login-refused");
        Ok(Outcome::Applied)
    }
}

/// Acknowledges a command as completed.
pub(crate) fn completed(id: &android_dm_protocol::CommandId) -> CommandAck {
    CommandAck {
        id: id.clone(),
        outcome: CommandOutcome::Completed,
        detail: None,
    }
}
