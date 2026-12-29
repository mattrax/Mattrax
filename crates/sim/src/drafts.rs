//! Deployments created as drafts, as `mttx deployment create` makes them: a
//! draft is started with the files its configuration references, uploads the
//! files the server asks for, then commits. A draft that is abandoned is left
//! to expire, and a purge deletes it and the files only it referenced. The
//! world checks that no committed deployment loses a file and that no draft is
//! visible through the API (`properties/drafts.rs`).

use std::sync::Arc;

use http::Method;
use mttx_domain::{DeploymentId, Sha256, TenantId};
use mttx_testkit::{Credential, TestRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::base::config::PUBLIC_URL;
use crate::base::failure::{Auth, Failure, Reply, expect, expect_denied};
use crate::base::people::{Actor, Role};
use crate::base::seams::Prng;
use crate::faults::Task;
use crate::race::id_of;
use crate::state::grants::Extras;
use crate::trace::Action;
use crate::world::{DeploymentModel, World};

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

/// One step with drafts. Tenants are named by their creation order, and a draft
/// by its index among the tenant's abandoned drafts, so a shrink can't name a
/// draft that isn't there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftAction {
    /// An administrator starts a deployment whose icon is one of `FILES`, or no
    /// file. `upload` sends the files the server asks for; `commit` commits
    /// the draft, and without it the draft is abandoned.
    Create {
        actor: Actor,
        replica: usize,
        tenant: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<usize>,
        upload: bool,
        commit: bool,
    },
    /// Commits an abandoned draft, as a client does.
    Resume {
        actor: Actor,
        replica: usize,
        tenant: usize,
        draft: usize,
    },
    /// Commits an abandoned draft while a purge runs on `purge`.
    ResumeRacingPurge {
        actor: Actor,
        replica: usize,
        tenant: usize,
        draft: usize,
        purge: usize,
    },
}

/// A draft the world abandoned, which is waiting to be committed or to expire.
#[derive(Clone, Debug)]
pub(crate) struct DraftModel {
    pub id: DeploymentId,
    /// When the server created it, in Unix seconds.
    pub created: i64,
    /// What the model records if the draft is committed.
    pub deployment: DeploymentModel,
}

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
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Option<Action> {
    let tenants = world.tenants.len();
    if tenants == 0 {
        return None;
    }
    let replica = prng.below(world.replicas());
    let with_drafts: Vec<usize> = (0..tenants)
        .filter(|&tenant| !world.tenants[tenant].drafts.is_empty())
        .collect();
    if !with_drafts.is_empty() && prng.chance(35) {
        let tenant = prng.pick(&with_drafts);
        let model = &world.tenants[tenant];
        let actor = model.creator;
        let draft = prng.below(model.drafts.len());
        return Some(Action::Draft(if prng.chance(30) {
            DraftAction::ResumeRacingPurge {
                actor,
                replica,
                tenant,
                draft,
                purge: prng.below(world.replicas()),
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
    let model = &world.tenants[tenant];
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

impl World {
    pub(crate) async fn act_draft(&mut self, action: &DraftAction) -> Result<(), Failure> {
        match action {
            DraftAction::Create {
                actor,
                replica,
                tenant,
                file,
                upload,
                commit,
            } => {
                self.create_draft(*actor, *replica, *tenant, *file, *upload, *commit)
                    .await
            }
            DraftAction::Resume {
                actor,
                replica,
                tenant,
                draft,
            } => self.resume_draft(*actor, *replica, *tenant, *draft).await,
            DraftAction::ResumeRacingPurge {
                actor,
                replica,
                tenant,
                draft,
                purge,
            } => {
                self.resume_racing_purge(*actor, *replica, *tenant, *draft, *purge)
                    .await
            }
        }
    }

    /// Whether the server's lifetime for the draft has passed.
    pub(crate) fn draft_expired(&self, draft: &DraftModel) -> bool {
        self.now_unix() >= draft.created + DRAFT_LIFETIME
    }

    async fn create_draft(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        file: Option<usize>,
        upload: bool,
        commit: bool,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(());
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(());
        };
        let model = self.tenants[tenant].clone();
        let Some(active) = model.active_deployment().cloned() else {
            return Ok(());
        };
        let extras = Extras {
            apple: false,
            ..active.extras.clone()
        };
        let mut config = self.config_with(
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
        let created = self
            .call(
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
        if self.role_of(actor, tenant) != Some(Role::Administrator) {
            expect_denied(&created, "effective-access")?;
            self.coverage.insert("denied-write");
            return Ok(());
        }
        expect(&created, "draft-create", |status| status == 201)?;
        let draft = DraftModel {
            id: id_of(&created)?,
            created: self.now_unix(),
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
            self.upload_targets(replica, &created.body).await?;
        }
        if !commit {
            self.coverage.insert("draft-abandoned");
            self.tenants[tenant].drafts.push(draft);
            return Ok(());
        }
        let outcome = self
            .commit_draft(replica, &model.id, &credential, &draft.id)
            .await?;
        self.settle(tenant, &draft, false, outcome)?;
        Ok(())
    }

    async fn resume_draft(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        draft: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(());
        };
        let Some(model) = self.tenants[tenant].drafts.get(draft).cloned() else {
            return Ok(());
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(());
        };
        let tenant_id = self.tenants[tenant].id.clone();
        if !self.tenants[tenant].live() {
            let path = format!(
                "/api/v1/tenants/{tenant_id}/deployments/{}/commit",
                model.id
            );
            let reply = self
                .call(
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
        let expired = self.draft_expired(&model);
        let outcome = self
            .commit_draft(replica, &tenant_id, &credential, &model.id)
            .await?;
        if self.settle(tenant, &model, expired, outcome)? {
            self.tenants[tenant].drafts.remove(draft);
        }
        Ok(())
    }

    /// Commits an abandoned draft while a purge runs on another replica. Both
    /// requests run in one scheduled step, so their order is recorded and replays.
    async fn resume_racing_purge(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        draft: usize,
        purge: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(());
        };
        let Some(model) = self.tenants[tenant].drafts.get(draft).cloned() else {
            return Ok(());
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(());
        };
        if !self.tenants[tenant].live() {
            return self.resume_draft(actor, replica, tenant, draft).await;
        }
        let tenant_id = self.tenants[tenant].id.clone();
        let expired = self.draft_expired(&model);
        let purge_state = Arc::clone(&self.replicas[self.replica(purge)].state);
        let purge_background = self.replicas[self.replica(purge)].authority.background();
        let results: Vec<Option<Outcome>> = {
            let world: &World = self;
            let commit = Box::pin(async {
                world
                    .commit_draft(replica, &tenant_id, &credential, &model.id)
                    .await
                    .map(Some)
            }) as Task<'_, Result<Option<Outcome>, Failure>>;
            let sweep = Box::pin(async move {
                mttx_api_backend::jobs::purge::run_once(&purge_state, &purge_background).await;
                Ok(None)
            }) as Task<'_, Result<Option<Outcome>, Failure>>;
            world
                .sched
                .run(vec![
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
        self.coverage.insert("purge-racing-commit");
        self.resync_purged(false).await?;
        if self.settle(tenant, &model, expired, outcome)? {
            self.tenants[tenant].drafts.remove(draft);
        }
        Ok(())
    }

    /// Judges a draft's commit against the model and records the deployment if
    /// it committed. An expired draft must answer not found; a live one must
    /// commit or report missing files. Returns whether the draft is finished.
    fn settle(
        &mut self,
        tenant: usize,
        draft: &DraftModel,
        expired: bool,
        outcome: Outcome,
    ) -> Result<bool, Failure> {
        let label = outcome.label();
        match (expired, outcome) {
            (true, Outcome::NotFound) => {
                self.coverage.insert("commit-after-expiry");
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
                    self.coverage.insert("missing-files-converged");
                }
                self.coverage.insert("draft-committed");
                self.record_deployment(tenant, draft.id.clone(), &draft.deployment);
                Ok(true)
            }
            (false, Outcome::Missing) => Ok(false),
            (expired, _) => Err(Failure::new(
                "draft-commit",
                format!(
                    "draft {} of tenant {} is {} but its commit was {label}",
                    draft.id,
                    self.tenants[tenant].id,
                    if expired { "expired" } else { "live" },
                ),
            )),
        }
    }

    /// Commits a draft as `mttx deployment create` does: on missing files it
    /// refreshes the uploads, uploads again and commits, up to `COMMIT_ROUNDS`.
    async fn commit_draft(
        &self,
        replica: usize,
        tenant: &TenantId,
        credential: &Credential,
        id: &DeploymentId,
    ) -> Result<Outcome, Failure> {
        let base = format!("/api/v1/tenants/{tenant}/deployments/{id}");
        let mut round = 1;
        loop {
            let reply = self
                .call(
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
                    let refreshed = self
                        .call(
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
                    self.upload_targets(replica, &refreshed.body).await?;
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
    async fn upload_targets(&self, replica: usize, body: &Value) -> Result<(), Failure> {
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
            let replica = self.replica(replica);
            let label = format!("PUT {path} on replica {replica}");
            let request: TestRequest<'_> =
                TestRequest::new(&*self.replicas[replica].router, Method::PUT, path)
                    .body(bytes.to_vec());
            let response = request.send().await;
            let text = response.text();
            let reply = self.judge(&label, response.status.as_u16(), response.headers, &text)?;
            expect(&reply, "draft-upload", |status| {
                (200..300).contains(&status)
            })?;
        }
        Ok(())
    }
}
