//! Deployments created as drafts, as `mttx deployment create` makes them: a
//! draft is started with the files its configuration references, uploads the
//! files the server asks for, then commits. A draft that is abandoned is left
//! to expire, and a purge deletes it and the files only it referenced. The
//! world checks that no committed deployment loses a file and that no draft is
//! visible through the API (`properties/drafts.rs`).

use crate::domains::saml::SamlWorld;
use crate::domains::services::ServicesWorld;
use crate::run::trace::DraftAction;
use crate::run::trace::Intent;
use crate::run::trace::Prepared;
use crate::state::Env;
use std::sync::Arc;

use http::Method;
use mttx_domain::{DeploymentId, Sha256, TenantId};
use mttx_testkit::{Credential, TestRequest};
use serde_json::{Value, json};

use crate::access::Extras;
use crate::access::PUBLIC_URL;
use crate::access::{Actor, Role};
use crate::reply::{Auth, Failure, Reply, expect, expect_denied};
use crate::run::trace::Action;
use crate::seams::faults::Task;
use crate::seams::source::Prng;
use crate::tenant::judge::id_of;
use crate::tenant::model::DeploymentModel;
use crate::tenant::model::DraftModel;

/// The files a configuration can reference, each small enough to upload whole.
pub(crate) const FILES: [&[u8]; 3] = [b"sim icon one", b"sim icon two", b"sim icon three"];

/// How long a draft can be committed for, in seconds from its creation.
const DRAFT_LIFETIME: i64 = 24 * 60 * 60;

/// How many commits a draft gets, with its uploads refreshed between them.
const COMMIT_ROUNDS: usize = 3;

/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &[
    "draft-committed",
    "draft-abandoned",
    "draft-hidden",
    "missing-files-converged",
    "commit-after-expiry",
];

/// How a draft's commit ended.
pub(crate) enum Outcome {
    /// The server committed it. `rounds` counts the commits it took.
    Committed { reply: Reply, rounds: usize },
    /// The server doesn't have the draft: it expired or was never created.
    NotFound,
    /// Its files are still missing after the commits the client makes.
    Missing,
    /// Its stored configuration or a compiled object is gone.
    Incomplete,
}

impl Outcome {
    fn label(&self) -> &'static str {
        match self {
            Self::Committed { .. } => "committed",
            Self::NotFound => "not found",
            Self::Missing => "missing files",
            Self::Incomplete => "incomplete",
        }
    }
}

/// The icon asset a configuration references for `FILES[index]`.
pub(crate) fn file_asset(index: usize) -> Value {
    let bytes = FILES[index % FILES.len()];
    json!({
        "$file": {
            "sha256": Sha256::from_bytes(bytes),
            "size": bytes.len(),
            "name": format!("icon-{index}.png"),
        }
    })
}

/// The bytes of the file whose hash the server named.
fn bytes_of(sha256: &Value) -> Option<&'static [u8]> {
    FILES.iter().copied().find(|bytes| {
        serde_json::to_value(Sha256::from_bytes(bytes))
            .ok()
            .as_ref()
            == Some(sha256)
    })
}

/// Picks a draft step: a new draft, or the commit of an abandoned one.
pub(crate) fn generate(prng: &mut Prng, env: &Env) -> Option<Action> {
    let tenants = env.tenants.count();
    if tenants == 0 {
        return None;
    }
    let replica = prng.below(env.replicas.count());
    let with_drafts: Vec<usize> = (0..tenants)
        .filter(|&tenant| !env.tenants.at(tenant).drafts.is_empty())
        .collect();
    if !with_drafts.is_empty() && prng.chance(35) {
        let tenant = prng.pick(&with_drafts);
        let model = env.tenants.at(tenant);
        let actor = model.creator;
        let draft = prng.below(model.drafts.len());
        return Some(Action::Draft(if prng.chance(30) {
            DraftAction::ResumeRacingPurge {
                actor,
                replica,
                tenant,
                draft,
                purge: prng.below(env.replicas.count()),
            }
        } else {
            DraftAction::Resume {
                actor,
                replica,
                tenant,
                draft,
            }
        }));
    }
    let tenant = prng.below(tenants);
    let model = env.tenants.at(tenant);
    let actor = if prng.chance(80) {
        model.creator
    } else {
        prng.pick(&Actor::ALL)
    };
    Some(Action::Draft(DraftAction::Create {
        actor,
        replica,
        tenant,
        file: prng.chance(70).then(|| prng.below(FILES.len())),
        upload: prng.chance(75),
        commit: prng.chance(70),
    }))
}

pub(crate) async fn act_draft(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    action: &DraftAction,
) -> Result<(), Failure> {
    match action {
        DraftAction::Create {
            actor,
            replica,
            tenant,
            file,
            upload,
            commit,
        } => {
            create_draft(
                env, services, saml, *actor, *replica, *tenant, *file, *upload, *commit,
            )
            .await
        }
        DraftAction::Resume {
            actor,
            replica,
            tenant,
            draft,
        } => resume_draft(env, services, *actor, *replica, *tenant, *draft).await,
        DraftAction::ResumeRacingPurge {
            actor,
            replica,
            tenant,
            draft,
            purge,
        } => resume_racing_purge(env, services, *actor, *replica, *tenant, *draft, *purge).await,
    }
}

/// Whether the server's lifetime for the draft has passed.
pub(crate) fn draft_expired(env: &Env, draft: &DraftModel) -> bool {
    env.shared.now_unix() >= draft.created + DRAFT_LIFETIME
}

#[expect(
    clippy::too_many_arguments,
    reason = "each collaborator is passed explicitly, so the step names what it reads and writes"
)]
pub(crate) async fn create_draft(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    actor: Actor,
    replica: usize,
    tenant: usize,
    file: Option<usize>,
    upload: bool,
    commit: bool,
) -> Result<(), Failure> {
    let Some(tenant) = ((tenant) < env.tenants.count()).then_some(tenant) else {
        return Ok(());
    };
    let Some(credential) = env.credentials(actor).into_iter().next().cloned() else {
        return Ok(());
    };
    let model = env.tenants.at(tenant).clone();
    let Some(active) = model.active().cloned() else {
        return Ok(());
    };
    let extras = Extras {
        apple: false,
        ..active.extras.clone()
    };
    let mut config = saml.config_with(
        env,
        &model.id,
        &active.access,
        active.max_devices,
        active.android,
        &extras,
    );
    if let Some(index) = file {
        config["tenant"]["icon"] = file_asset(index);
    }
    let path = format!("/api/v1/tenants/{}/deployments", model.id);
    let created = env
        .requests()
        .call(
            &services.fake_handle(),
            replica,
            Method::POST,
            &path,
            Auth::Bearer(&credential),
            Some(json!({ "config": config, "message": "draft" })),
        )
        .await?;
    if !model.live() {
        expect_denied(&created, "effective-access")?;
        return Ok(());
    }
    if env.role_of(actor, tenant) != Some(Role::Administrator) {
        expect_denied(&created, "effective-access")?;
        env.observe.cover("denied-write");
        return Ok(());
    }
    expect(&created, "draft-create", |status| status == 201)?;
    let draft = DraftModel {
        id: id_of(&created)?,
        created: env.shared.now_unix(),
        deployment: DeploymentModel {
            version: 0,
            id: None,
            access: active.access.clone(),
            android: active.android,
            max_devices: active.max_devices,
            extras,
        },
    };
    if upload {
        upload_targets(env, services, replica, &created.body).await?;
    }
    if !commit {
        env.observe.cover("draft-abandoned");
        env.tenants.at_mut(tenant).drafts.push(draft);
        return Ok(());
    }
    let outcome = commit_draft(env, services, replica, &model.id, &credential, &draft.id).await?;
    settle(env, tenant, &draft, false, outcome)?;
    Ok(())
}

pub(crate) async fn resume_draft(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    tenant: usize,
    draft: usize,
) -> Result<(), Failure> {
    let Some(tenant) = ((tenant) < env.tenants.count()).then_some(tenant) else {
        return Ok(());
    };
    let Some(model) = env.tenants.at(tenant).drafts.get(draft).cloned() else {
        return Ok(());
    };
    let Some(credential) = env.credentials(actor).into_iter().next().cloned() else {
        return Ok(());
    };
    let tenant_id = env.tenants.at(tenant).id.clone();
    if !env.tenants.at(tenant).live() {
        let path = format!(
            "/api/v1/tenants/{tenant_id}/deployments/{}/commit",
            model.id
        );
        let reply = env
            .requests()
            .call(
                &services.fake_handle(),
                replica,
                Method::POST,
                &path,
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        expect_denied(&reply, "effective-access")?;
        return Ok(());
    }
    let expired = draft_expired(env, &model);
    let outcome = commit_draft(env, services, replica, &tenant_id, &credential, &model.id).await?;
    if settle(env, tenant, &model, expired, outcome)? {
        env.tenants.at_mut(tenant).drafts.remove(draft);
    }
    Ok(())
}

/// Commits an abandoned draft while a purge runs on another replica. Both
/// requests run in one scheduled step, so their order is recorded and replays.
pub(crate) async fn resume_racing_purge(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    tenant: usize,
    draft: usize,
    purge: usize,
) -> Result<(), Failure> {
    let Some(tenant) = ((tenant) < env.tenants.count()).then_some(tenant) else {
        return Ok(());
    };
    let Some(model) = env.tenants.at(tenant).drafts.get(draft).cloned() else {
        return Ok(());
    };
    let Some(credential) = env.credentials(actor).into_iter().next().cloned() else {
        return Ok(());
    };
    if !env.tenants.at(tenant).live() {
        return resume_draft(env, services, actor, replica, tenant, draft).await;
    }
    let tenant_id = env.tenants.at(tenant).id.clone();
    let expired = draft_expired(env, &model);
    let purge_state = Arc::clone(&env.replicas.at(env.replicas.slot(purge)).state);
    let purge_background = env
        .replicas
        .at(env.replicas.slot(purge))
        .authority
        .background();
    let results: Vec<Option<Outcome>> = {
        let commit = Box::pin(async {
            commit_draft(env, services, replica, &tenant_id, &credential, &model.id)
                .await
                .map(Some)
        }) as Task<'_, Result<Option<Outcome>, Failure>>;
        let sweep = Box::pin(async move {
            mttx_api_backend::jobs::purge::run_once(&purge_state, &purge_background).await;
            Ok(None)
        }) as Task<'_, Result<Option<Outcome>, Failure>>;
        env.schedule
            .run_tasks(vec![
                ("commit draft".to_owned(), commit),
                ("purge".to_owned(), sweep),
            ])
            .await?
            .into_iter()
            .collect::<Result<_, Failure>>()?
    };
    let outcome = results
        .into_iter()
        .flatten()
        .next()
        .ok_or_else(|| Failure::new("setup", "the racing commit never answered"))?;
    env.observe.cover("purge-racing-commit");
    crate::domains::audit::resync_purged(env, false).await?;
    if settle(env, tenant, &model, expired, outcome)? {
        env.tenants.at_mut(tenant).drafts.remove(draft);
    }
    Ok(())
}

/// Judges a draft's commit against the model and records the deployment if
/// it committed. An expired draft must answer not found; a live one must
/// commit or report missing files. Returns whether the draft is finished.
pub(crate) fn settle(
    env: &mut Env,
    tenant: usize,
    draft: &DraftModel,
    expired: bool,
    outcome: Outcome,
) -> Result<bool, Failure> {
    let label = outcome.label();
    match (expired, outcome) {
        (true, Outcome::NotFound) => {
            env.observe.cover("commit-after-expiry");
            Ok(true)
        }
        (false, Outcome::Committed { reply, rounds }) => {
            if id_of(&reply)? != draft.id {
                return Err(Failure::new(
                    "draft-commit",
                    format!("committing {} answered with {}", draft.id, reply.body),
                ));
            }
            if rounds > 1 {
                env.observe.cover("missing-files-converged");
            }
            env.observe.cover("draft-committed");
            env.tenants
                .at_mut(tenant)
                .record_deployment(draft.id.clone(), &draft.deployment);
            Ok(true)
        }
        (false, Outcome::Missing) => Ok(false),
        (expired, _) => Err(Failure::new(
            "draft-commit",
            format!(
                "draft {} of tenant {} is {} but its commit was {label}",
                draft.id,
                env.tenants.at(tenant).id,
                if expired { "expired" } else { "live" },
            ),
        )),
    }
}

/// Commits a draft as `mttx deployment create` does: on missing files it
/// refreshes the uploads, uploads again and commits, up to `COMMIT_ROUNDS`.
pub(crate) async fn commit_draft(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    tenant: &TenantId,
    credential: &Credential,
    id: &DeploymentId,
) -> Result<Outcome, Failure> {
    let base = format!("/api/v1/tenants/{tenant}/deployments/{id}");
    let mut round = 1;
    loop {
        let reply = env
            .requests()
            .call(
                &services.fake_handle(),
                replica,
                Method::POST,
                &format!("{base}/commit"),
                Auth::Bearer(credential),
                None,
            )
            .await?;
        if (200..300).contains(&reply.status) {
            return Ok(Outcome::Committed {
                reply,
                rounds: round,
            });
        }
        match reply.code() {
            Some("missing-files") if round < COMMIT_ROUNDS => {
                let refreshed = env
                    .requests()
                    .call(
                        &services.fake_handle(),
                        replica,
                        Method::POST,
                        &format!("{base}/uploads"),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&refreshed, "draft-refresh", |status| {
                    (200..300).contains(&status)
                })?;
                upload_targets(env, services, replica, &refreshed.body).await?;
                round += 1;
            }
            Some("missing-files") => return Ok(Outcome::Missing),
            Some("deployment-not-found") => return Ok(Outcome::NotFound),
            Some("draft-incomplete") => return Ok(Outcome::Incomplete),
            _ => {
                return Err(Failure::new(
                    "draft-commit",
                    format!("committing {id} returned {} {}", reply.status, reply.body),
                ));
            }
        }
    }
}

/// Uploads the whole files a draft's reply asks for, through the blob route
/// the server signs when its storage can't presign.
pub(crate) async fn upload_targets(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    body: &Value,
) -> Result<(), Failure> {
    let targets = body
        .get("uploads")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for target in targets {
        if target.get("kind").and_then(Value::as_str) != Some("single") {
            return Err(Failure::new("setup", "the world uploads whole files only"));
        }
        let sha256 = target.get("sha256").cloned().unwrap_or(Value::Null);
        let bytes = bytes_of(&sha256).ok_or_else(|| {
            Failure::new(
                "draft-upload",
                format!("the server asked for {sha256}, which the world doesn't have"),
            )
        })?;
        let url = target
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let path = url.strip_prefix(PUBLIC_URL).ok_or_else(|| {
            Failure::new(
                "setup",
                format!("upload URL {url} isn't on the public host"),
            )
        })?;
        let replica = env.replicas.slot(replica);
        let label = format!("PUT {path} on replica {replica}");
        let request: TestRequest<'_> =
            TestRequest::new(&*env.replicas.at(replica).router, Method::PUT, path)
                .body(bytes.to_vec());
        let response = request.send().await;
        let text = response.text();
        let reply = env.requests().judge(
            &services.fake_handle(),
            &label,
            response.status.as_u16(),
            response.headers,
            &text,
        )?;
        expect(&reply, "draft-upload", |status| {
            (200..300).contains(&status)
        })?;
    }
    Ok(())
}

/// Judges a deployment's reply: an administrator's is stored under the
/// version the server names, anyone else's is denied.
pub(crate) fn judge_deploy(
    env: &mut Env,
    request: &Prepared,
    reply: &Reply,
) -> Result<(), Failure> {
    let tenant = request.tenant_index();
    if env.role_of(request.actor, tenant) != Some(Role::Administrator) {
        expect_denied(reply, "effective-access")?;
        env.observe.cover("denied-write");
        return Ok(());
    }
    expect(reply, "deploy", |status| (200..300).contains(&status))?;
    let Some(Intent::Deployment { deployment, .. }) = &request.intent else {
        return Err(Failure::new(
            "setup",
            "a deployment request carries its deployment",
        ));
    };
    env.tenants
        .at_mut(tenant)
        .record_deployment(id_of(reply)?, deployment);
    Ok(())
}

pub(crate) fn judge_approve(
    env: &mut Env,
    request: &Prepared,
    reply: &Reply,
    version: u32,
    force: bool,
) -> Result<(), Failure> {
    let tenant = request.tenant_index();
    let actor = request.actor;
    let allowed = env.role_of(actor, tenant) == Some(Role::Administrator);
    if !allowed {
        expect_denied(reply, "effective-access")?;
        env.observe.cover("denied-approve");
        return Ok(());
    }
    if env.tenants.at(tenant).deployment(version).is_none() {
        expect(reply, "approve", |status| status == 404)?;
        return Ok(());
    }
    let code = reply.code();
    let keeps_access = env
        .tenants
        .at(tenant)
        .deployment(version)
        .and_then(|deployment| deployment.access.get(&actor))
        == Some(&Role::Administrator);
    if !keeps_access {
        // The approver would lose `deployments:approve`, and `force` can't override that.
        if reply.status == 409 && code == Some("approver-locked-out") {
            env.observe.cover("lockout-refused");
            return Ok(());
        }
        return Err(Failure::new(
            "approver-locked-out",
            format!(
                "{actor:?} approved v{version} out of its own access and got {} {}",
                reply.status, reply.body
            ),
        ));
    }
    let claims_domain = env
        .tenants
        .at(tenant)
        .deployment(version)
        .is_some_and(|deployment| deployment.extras.domain);
    let domain_held_elsewhere = env
        .tenants
        .indices_where(|other| other.domain && !other.purged)
        .into_iter()
        .any(|index| index != tenant);
    if (200..300).contains(&reply.status) {
        if claims_domain && domain_held_elsewhere {
            return Err(Failure::new(
                "domains",
                format!(
                    "v{version} of {} claimed a domain another tenant holds",
                    env.tenants.at(tenant).id
                ),
            ));
        }
        env.tenants.at_mut(tenant).active = Some(version);
        env.tenants.at_mut(tenant).domain = claims_domain;
        env.observe.cover("deployment-activated");
    } else if reply.status == 409 && code == Some("domain-taken") {
        if !(claims_domain && domain_held_elsewhere) {
            return Err(Failure::new(
                "domains",
                format!(
                    "approving v{version} was refused as domain-taken, but nobody else holds it"
                ),
            ));
        }
        env.observe.cover("domain-taken");
    } else if reply.status == 409
        && env.tenants.at(tenant).active == Some(version)
        && code == Some("already-active")
    {
        env.observe.cover("already-active");
    } else if reply.status == 409 && !force && code == Some("unacknowledged-warnings") {
        env.observe.cover("warnings-need-force");
    } else {
        return Err(Failure::new(
            "approve",
            format!(
                "approve v{version} returned {} {}",
                reply.status, reply.body
            ),
        ));
    }
    Ok(())
}
