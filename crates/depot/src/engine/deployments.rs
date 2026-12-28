use super::*;
use crate::ObjectKind;
use crate::machines::draft::{
    DRAFT_LIFETIME_SECONDS, DraftLifecycle, DraftState, Error as DraftError, Event as DraftEvent,
};
use crate::machines::{machine_cx, machine_run};
use crate::{
    Compiled, DraftCommit, DraftCreate, DraftExpiry, DraftFile, DraftRecord, ExpiredDraft, NewDraft,
};
use mttx_authz::{
    DeploymentsApprove, DeploymentsRead, DeploymentsWrite, Grant, Granted, Sweep, System,
};
use mttx_domain::audit::{AuditData, Outcome};

sql_row! {
    struct DraftRow {
        id: DeploymentId,
        base_id: Option<DeploymentId>,
        message: Option<String>,
        created_at: Timestamp,
        created_by: Json<Actor>,
        warnings: Option<Json<Vec<Issue>>>,
        committed_at: Option<Timestamp>,
        compiled: bool,
        config_sha256: Sha256,
        android_manifest: Option<Sha256>,
        apple_bundle: Option<Sha256>,
        windows_bundle: Option<Sha256>,
    }
}

/// A deployment row to insert. A row without `compiled` is a draft waiting for its files.
struct Insert {
    id: DeploymentId,
    base: Option<DeploymentId>,
    config: Sha256,
    message: Option<String>,
    created_at: Timestamp,
    created_by: Actor,
    committed_at: Option<Timestamp>,
    compiled: Option<Compiled>,
}

/// Runs the draft lifecycle from `state` (None for a new draft) and returns the state it moves to.
fn step_draft(
    state: Option<&DraftState>,
    event: DraftEvent,
    now: Timestamp,
) -> Result<Option<DraftState>, DraftError> {
    machine_run::<DraftLifecycle>(state, event, &machine_cx(now))
        .map(|transition| transition.to().cloned())
}

/// The secret references that are not the latest live version of an existing secret.
async fn secret_rejections(
    tx: &mut Transaction,
    tenant: &TenantId,
    secret_refs: &BTreeSet<SecretRef>,
) -> Result<Vec<SecretRejection>, Error> {
    if secret_refs.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT name, MAX(version) FROM secret_versions
             WHERE tenant_id = ? AND deleted_at IS NULL AND name IN ({})
             GROUP BY name",
        placeholders(secret_refs.len())
    );
    let mut query = mttx_sql::query(sql.as_str()).bind(tenant);
    for reference in secret_refs {
        query = query.bind(&reference.name);
    }
    let latest_versions: std::collections::BTreeMap<SecretName, Option<SecretVersion>> =
        query.fetch_all(&mut *tx).await?.into_iter().collect();
    Ok(secret_refs
        .iter()
        .filter_map(
            |reference| match latest_versions.get(&reference.name).copied().flatten() {
                None => Some(SecretRejection::Missing(reference.clone())),
                Some(latest) if latest != reference.version => Some(SecretRejection::Stale {
                    reference: reference.clone(),
                    latest,
                }),
                Some(_) => None,
            },
        )
        .collect())
}

async fn insert_deployment(
    tx: &mut Transaction,
    tenant: &TenantId,
    row: &Insert,
) -> Result<(), Error> {
    let empty = Compiled::default();
    let compiled = row.compiled.as_ref().unwrap_or(&empty);
    mttx_sql::query(
        "INSERT INTO deployments
            (tenant_id, id, base_id, config_sha256, message, created_at, created_by, warnings,
             android_manifest, apple_bundle, windows_bundle, committed_at, compiled)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(tenant)
    .bind(&row.id)
    .bind(row.base.clone())
    .bind(&row.config)
    .bind(row.message.as_deref())
    .bind(row.created_at)
    .bind(Json(&row.created_by))
    .bind(Json(compiled.warnings.clone()))
    .bind(compiled.android_manifest.clone())
    .bind(compiled.apple_bundle.clone())
    .bind(compiled.windows_bundle.clone())
    .bind(row.committed_at)
    .bind(row.compiled.is_some())
    .execute(&mut *tx)
    .await?;
    if row.compiled.is_some() {
        write_policy_mappings(tx, tenant, &compiled.policies).await?;
    }
    Ok(())
}

async fn insert_secret_refs(
    tx: &mut Transaction,
    tenant: &TenantId,
    id: &DeploymentId,
    secret_refs: &BTreeSet<SecretRef>,
) -> Result<(), Error> {
    if secret_refs.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT INTO deployment_secret_refs (tenant_id, deployment_id, name, version) VALUES {}",
        row_placeholders(secret_refs.len(), 4)
    );
    let mut query = mttx_sql::query(sql.as_str());
    for reference in secret_refs {
        query = query
            .bind(tenant)
            .bind(id)
            .bind(&reference.name)
            .bind(reference.version);
    }
    query.execute(&mut *tx).await?;
    Ok(())
}

/// An object a deployment depends on, and whether its row's draft is responsible for freeing it.
pub(super) type ObjectRow = (ObjectKind, Sha256, bool);

/// The objects a draft depends on: its configuration, its files and what it compiled to.
pub(super) fn draft_rows(
    config: &Sha256,
    compiled: Option<&Compiled>,
    files: &[DraftFile],
) -> Vec<ObjectRow> {
    let mut rows = vec![(ObjectKind::Config, config.clone(), true)];
    rows.extend(
        files
            .iter()
            .map(|file| (ObjectKind::File, file.sha256.clone(), file.uploaded)),
    );
    rows.extend(compiled.map(compiled_rows).unwrap_or_default());
    rows
}

/// The objects a compilation wrote. The deployment that recorded them is responsible for them.
fn compiled_rows(compiled: &Compiled) -> Vec<ObjectRow> {
    let singles = [
        (
            ObjectKind::AndroidManifest,
            compiled.android_manifest.as_ref(),
        ),
        (ObjectKind::AppleBundle, compiled.apple_bundle.as_ref()),
        (ObjectKind::WindowsBundle, compiled.windows_bundle.as_ref()),
    ];
    singles
        .into_iter()
        .filter_map(|(kind, sha256)| sha256.map(|sha256| (kind, sha256.clone(), true)))
        .chain(
            compiled
                .android_declarations
                .iter()
                .map(|sha256| (ObjectKind::AndroidDeclaration, sha256.clone(), true)),
        )
        .chain(
            compiled
                .apple_assets
                .iter()
                .map(|sha256| (ObjectKind::AppleAsset, sha256.clone(), true)),
        )
        .collect()
}

/// Records the objects a deployment depends on. An object listed twice is one row, which is
/// responsible if either listing is.
pub(super) async fn insert_objects(
    tx: &mut Transaction,
    tenant: &TenantId,
    id: &DeploymentId,
    rows: &[ObjectRow],
) -> Result<(), Error> {
    let mut unique: std::collections::BTreeMap<(ObjectKind, &Sha256), bool> =
        std::collections::BTreeMap::new();
    for (kind, sha256, responsible) in rows {
        *unique.entry((*kind, sha256)).or_insert(false) |= *responsible;
    }
    if unique.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT INTO deployment_assets (tenant_id, deployment_id, kind, sha256, uploaded) VALUES {}",
        row_placeholders(unique.len(), 5)
    );
    let mut query = mttx_sql::query(sql.as_str());
    for ((kind, sha256), responsible) in unique {
        query = query
            .bind(tenant)
            .bind(id)
            .bind(kind.as_str())
            .bind(sha256)
            .bind(responsible);
    }
    query.execute(&mut *tx).await?;
    Ok(())
}

/// The objects a draft references that are waiting to be deleted from storage.
async fn pending_deletions_of(
    tx: &mut Transaction,
    tenant: &TenantId,
    id: &DeploymentId,
) -> Result<Vec<(ObjectKind, Sha256)>, Error> {
    let rows: Vec<(String, Sha256)> = mttx_sql::query(
        "SELECT r.kind, r.sha256 FROM deployment_assets r
         JOIN deployment_object_deletions d
           ON d.tenant_id = r.tenant_id AND d.kind = r.kind AND d.sha256 = r.sha256
         WHERE r.tenant_id = ? AND r.deployment_id = ?",
    )
    .bind(tenant)
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    rows.into_iter()
        .map(|(kind, sha256)| object_of(&kind, sha256))
        .collect()
}

/// Lists an object as waiting to be deleted, unless it already is.
async fn record_deletion(
    tx: &mut Transaction,
    tenant: &TenantId,
    kind: ObjectKind,
    sha256: &Sha256,
) -> Result<(), Error> {
    let (count,): (i64,) = mttx_sql::query(
        "SELECT COUNT(*) FROM deployment_object_deletions WHERE tenant_id = ? AND kind = ? AND sha256 = ?",
    )
    .bind(tenant)
    .bind(kind.as_str())
    .bind(sha256)
    .fetch_one(&mut *tx)
    .await?;
    if count == 0 {
        mttx_sql::query(
            "INSERT INTO deployment_object_deletions (tenant_id, kind, sha256) VALUES (?, ?, ?)",
        )
        .bind(tenant)
        .bind(kind.as_str())
        .bind(sha256)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

fn object_of(kind: &str, sha256: Sha256) -> Result<(ObjectKind, Sha256), Error> {
    ObjectKind::parse(kind)
        .map(|kind| (kind, sha256))
        .ok_or_else(|| Error::data(format!("unknown object kind {kind}")))
}

/// Whether any row, of a deployment or a draft, references the object.
async fn object_referenced(
    tx: &mut Transaction,
    tenant: &TenantId,
    kind: ObjectKind,
    sha256: &Sha256,
) -> Result<bool, Error> {
    let (count,): (i64,) = mttx_sql::query(
        "SELECT COUNT(*) FROM deployment_assets WHERE tenant_id = ? AND kind = ? AND sha256 = ?",
    )
    .bind(tenant)
    .bind(kind.as_str())
    .bind(sha256)
    .fetch_one(&mut *tx)
    .await?;
    Ok(count > 0)
}

impl Depot {
    /// Locks a deployment row, committed or not, until the transaction ends.
    async fn lock_deployment(
        &self,
        tx: &mut Transaction,
        tenant: &TenantId,
        id: &DeploymentId,
    ) -> Result<Option<DraftRow>, Error> {
        mttx_sql::query(format!(
            "SELECT {} FROM deployments WHERE tenant_id = ? AND id = ?{}",
            DraftRow::COLUMNS,
            self.pool.dialect().lock()
        ))
        .bind(tenant)
        .bind(id)
        .fetch_optional::<DraftRow>(&mut *tx)
        .await
        .map_err(Error::from)
    }
}

sql_row! {
    struct DeploymentRow {
        id: DeploymentId,
        base_id: Option<DeploymentId>,
        message: Option<String>,
        created_at: Timestamp,
        created_by: Json<Actor>,
        warnings: Option<Json<Vec<Issue>>>,
    }
}

pub(super) async fn append_activation(
    tx: &mut Transaction,
    tenant: &TenantId,
    deployment: &DeploymentId,
    actor: &Actor,
    now: Timestamp,
) -> Result<(), Error> {
    let (last_seq,): (i64,) = mttx_sql::query(
        "SELECT COALESCE(MAX(seq), 0) FROM deployment_activations WHERE tenant_id = ?",
    )
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await?;
    mttx_sql::query(
        "INSERT INTO deployment_activations (tenant_id, seq, deployment_id, actor, activated_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(tenant)
    .bind(last_seq + 1)
    .bind(deployment)
    .bind(Json(actor))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

pub(super) async fn activations_of<E>(
    executor: E,
    tenant: &TenantId,
    deployments: &[DeploymentId],
) -> Result<std::collections::BTreeMap<DeploymentId, Vec<Activation>>, Error>
where
    E: mttx_sql::Executor,
{
    if deployments.is_empty() {
        return Ok(std::collections::BTreeMap::new());
    }
    let sql = format!(
        "SELECT deployment_id, seq, actor, activated_at FROM deployment_activations
         WHERE tenant_id = ? AND deployment_id IN ({})
         ORDER BY deployment_id, seq",
        placeholders(deployments.len())
    );
    let mut query = mttx_sql::query(sql.as_str()).bind(tenant);
    for deployment in deployments {
        query = query.bind(deployment);
    }
    let rows = query.fetch_all(executor).await?;
    let mut by_deployment: std::collections::BTreeMap<DeploymentId, Vec<Activation>> =
        std::collections::BTreeMap::new();
    for (deployment, seq, Json(actor), activated_at) in rows {
        by_deployment
            .entry(deployment)
            .or_default()
            .push(Activation {
                seq,
                actor,
                activated_at,
            });
    }
    Ok(by_deployment)
}

/// The tenant's active deployment: the deployment of its latest activation.
pub(super) async fn active_version<E>(
    executor: E,
    tenant: &TenantId,
) -> Result<Option<DeploymentId>, Error>
where
    E: mttx_sql::Executor,
{
    let row: Option<(DeploymentId,)> = mttx_sql::query(
        "SELECT deployment_id FROM deployment_activations WHERE tenant_id = ? ORDER BY seq DESC LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(executor)
    .await?;
    Ok(row.map(|(deployment,)| deployment))
}

/// A deployment's config and compiled artefacts: config, Android manifest, Apple bundle, Windows bundle.
type ArtefactRow = (Sha256, Option<Sha256>, Option<Sha256>, Option<Sha256>);

fn deployment_from_row(
    row: DeploymentRow,
    active: Option<DeploymentId>,
    activations: Vec<Activation>,
) -> Deployment {
    let state = if active.as_ref() == Some(&row.id) {
        DeploymentState::Active
    } else if activations.is_empty() {
        DeploymentState::Pending
    } else {
        DeploymentState::Superseded
    };
    Deployment {
        id: row.id,
        state,
        base: row.base_id,
        message: row.message,
        created_at: row.created_at,
        created_by: row.created_by.0,
        activations,
        warnings: row
            .warnings
            .map(|Json(warnings)| warnings)
            .unwrap_or_default(),
    }
}

impl Depot {
    /// Locks a live tenant's row until the transaction ends, so the deployments and
    /// activations of one tenant are ordered. False when the tenant is missing or deleted.
    /// Takes the tenant's row lock. Expiry, commit and the deletion bookkeeping take it first, so
    /// they never interleave on one tenant; a deployment's row lock is always taken after it.
    async fn lock_tenant(&self, tx: &mut Transaction, tenant: &TenantId) -> Result<(), Error> {
        mttx_sql::query(format!(
            "SELECT id FROM tenants WHERE id = ?{}",
            self.pool.dialect().lock()
        ))
        .bind(tenant)
        .fetch_optional::<(TenantId,)>(&mut *tx)
        .await?;
        Ok(())
    }

    async fn lock_live_tenant(
        &self,
        tx: &mut Transaction,
        tenant: &TenantId,
    ) -> Result<bool, Error> {
        let row: Option<(TenantId,)> = mttx_sql::query(format!(
            "SELECT id FROM tenants WHERE id = ? AND deleted_at IS NULL{}",
            self.pool.dialect().lock()
        ))
        .bind(tenant)
        .fetch_optional::<(TenantId,)>(&mut *tx)
        .await?;
        Ok(row.is_some())
    }

    pub async fn deployment_create(
        &self,
        grant: &Grant<DeploymentsWrite>,
        deployment: NewDeployment,
    ) -> Result<DeploymentCreate, Error> {
        op("create deployment", async {
            let tenant = grant.tenant();
            let created_by = grant.principal().actor().clone();
            let NewDeployment {
                id,
                config,
                message,
                secrets,
                android_manifest,
                warnings,
                apple_bundle,
                windows_bundle,
                policies,
                android_declarations,
                apple_assets,
            } = deployment;
            let created_at = self.clock.now();
            let secret_refs: BTreeSet<SecretRef> = secrets.into_iter().collect();

            let mut tx = begin_tx(&self.pool).await?;
            if !self.lock_live_tenant(&mut tx, tenant).await? {
                return Ok(DeploymentCreate::TenantNotFound);
            }
            let base = active_version(&mut tx, tenant).await?;
            let rejections = secret_rejections(&mut tx, tenant, &secret_refs).await?;
            if !rejections.is_empty() {
                return Ok(DeploymentCreate::Rejected(rejections));
            }

            let compiled = Compiled {
                android_manifest,
                apple_bundle,
                windows_bundle,
                warnings,
                policies,
                android_declarations,
                apple_assets,
            };
            let objects = draft_rows(&config, Some(&compiled), &[]);
            let row = Insert {
                id: id.clone(),
                base: base.clone(),
                config,
                message: message.clone(),
                created_at,
                created_by: created_by.clone(),
                committed_at: Some(created_at),
                compiled: Some(compiled.clone()),
            };
            insert_deployment(&mut tx, tenant, &row).await?;
            insert_secret_refs(&mut tx, tenant, &id, &secret_refs).await?;
            insert_objects(&mut tx, tenant, &id, &objects).await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeploymentCreated {
                    deployment: id.clone(),
                    message: message.clone(),
                },
            )
            .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeploymentCommitted {
                    deployment: id.clone(),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(DeploymentCreate::Created(Deployment {
                id,
                state: DeploymentState::Pending,
                base,
                message,
                created_at,
                created_by: created_by.clone(),
                activations: Vec::new(),
                warnings: compiled.warnings,
            }))
        })
        .await
    }

    /// Creates a draft deployment: its configuration, secrets and file references are
    /// recorded, and it is committed later, once its files are uploaded.
    pub async fn deployment_draft_create(
        &self,
        grant: &Grant<DeploymentsWrite>,
        draft: NewDraft,
    ) -> Result<DraftCreate, Error> {
        op("create draft deployment", async {
            let tenant = grant.tenant();
            let created_by = grant.principal().actor().clone();
            let NewDraft {
                id,
                config,
                message,
                secrets,
                files,
                compiled,
            } = draft;
            let created_at = self.clock.now();
            let secret_refs: BTreeSet<SecretRef> = secrets.into_iter().collect();

            let mut tx = begin_tx(&self.pool).await?;
            if !self.lock_live_tenant(&mut tx, tenant).await? {
                return Ok(DraftCreate::TenantNotFound);
            }
            let base = active_version(&mut tx, tenant).await?;
            let rejections = secret_rejections(&mut tx, tenant, &secret_refs).await?;
            if !rejections.is_empty() {
                return Ok(DraftCreate::Rejected(rejections));
            }

            step_draft(
                None,
                DraftEvent::Create {
                    compiled: compiled.is_some(),
                },
                created_at,
            )
            .map_err(|error| Error::data(format!("create draft: {error:?}")))?;
            let objects = draft_rows(&config, compiled.as_ref(), &files);
            let row = Insert {
                id: id.clone(),
                base,
                config,
                message,
                created_at,
                created_by: created_by.clone(),
                committed_at: None,
                compiled,
            };
            insert_deployment(&mut tx, tenant, &row).await?;
            insert_secret_refs(&mut tx, tenant, &id, &secret_refs).await?;
            insert_objects(&mut tx, tenant, &id, &objects).await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeploymentCreated {
                    deployment: id.clone(),
                    message: row.message.clone(),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(DraftCreate::Created)
        })
        .await
    }

    /// Whether a deployment is committed. Writers use it to tell an already committed deployment
    /// from an unknown one, without reading its configuration.
    pub async fn deployment_is_committed(
        &self,
        grant: &Grant<DeploymentsWrite>,
        id: &DeploymentId,
    ) -> Result<bool, Error> {
        op("read deployment commit state", async {
            let (committed,): (i64,) = mttx_sql::query(
                "SELECT COUNT(*) FROM deployments WHERE tenant_id = ? AND id = ? AND committed_at IS NOT NULL",
            )
            .bind(grant.tenant())
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
            Ok(committed > 0)
        })
        .await
    }

    /// A draft that has not expired, or none.
    pub async fn deployment_draft(
        &self,
        grant: &Grant<DeploymentsWrite>,
        id: &DeploymentId,
    ) -> Result<Option<DraftRecord>, Error> {
        op("get draft deployment", async {
            let tenant = grant.tenant();
            let cutoff = self.clock.now().add_seconds(-DRAFT_LIFETIME_SECONDS);
            let row: Option<(DeploymentId, Sha256, bool, Timestamp)> = mttx_sql::query(
                "SELECT id, config_sha256, compiled, created_at FROM deployments
         WHERE tenant_id = ? AND id = ? AND committed_at IS NULL AND created_at > ?",
            )
            .bind(tenant)
            .bind(id)
            .bind(cutoff)
            .fetch_optional(&self.pool)
            .await?;
            Ok(row.map(|(id, config, compiled, created_at)| DraftRecord {
                id,
                config,
                compiled,
                created_at,
            }))
        })
        .await
    }

    /// Marks the files a draft was given upload targets for, so expiring the draft frees them.
    pub async fn deployment_draft_mark_uploaded(
        &self,
        grant: &Grant<DeploymentsWrite>,
        id: &DeploymentId,
        hashes: &[Sha256],
    ) -> Result<(), Error> {
        op("mark draft uploads", async {
            let tenant = grant.tenant();
            if hashes.is_empty() {
                return Ok(());
            }
            let sql = format!(
                "UPDATE deployment_assets SET uploaded = ?
         WHERE tenant_id = ? AND deployment_id = ? AND kind = ? AND sha256 IN ({})",
                placeholders(hashes.len())
            );
            let mut query = mttx_sql::query(sql.as_str())
                .bind(true)
                .bind(tenant)
                .bind(id)
                .bind(ObjectKind::File.as_str());
            for hash in hashes {
                query = query.bind(hash);
            }
            query.execute(&self.pool).await?;
            Ok(())
        })
        .await
    }

    /// Records what a draft's configuration compiled to, once its files are stored. False when
    /// no live draft has this ID.
    pub async fn deployment_draft_compile(
        &self,
        grant: &Grant<DeploymentsWrite>,
        id: &DeploymentId,
        compiled: Compiled,
    ) -> Result<bool, Error> {
        op("compile draft deployment", async {
            let tenant = grant.tenant();
            let now = self.clock.now();
            let mut tx = begin_tx(&self.pool).await?;
            let Some(row) = self.lock_deployment(&mut tx, tenant, id).await? else {
                return Ok(false);
            };
            let state = DraftState::Draft {
                created_at: row.created_at,
                compiled: row.compiled,
            };
            if row.committed_at.is_some()
                || step_draft(Some(&state), DraftEvent::Compile, now).is_err()
            {
                return Ok(false);
            }
            let objects = compiled_rows(&compiled);
            let Compiled {
                android_manifest,
                apple_bundle,
                windows_bundle,
                warnings,
                policies,
                ..
            } = compiled;
            mttx_sql::query(
                "UPDATE deployments
         SET android_manifest = ?, apple_bundle = ?, windows_bundle = ?, warnings = ?, compiled = ?
         WHERE tenant_id = ? AND id = ?",
            )
            .bind(android_manifest)
            .bind(apple_bundle)
            .bind(windows_bundle)
            .bind(Json(warnings))
            .bind(true)
            .bind(tenant)
            .bind(id)
            .execute(&mut tx)
            .await?;
            write_policy_mappings(&mut tx, tenant, &policies).await?;
            insert_objects(&mut tx, tenant, id, &objects).await?;
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    /// Commits a draft, making it a pending deployment. The caller has already checked that its
    /// files are stored.
    pub async fn deployment_commit(
        &self,
        grant: &Grant<DeploymentsWrite>,
        id: &DeploymentId,
    ) -> Result<DraftCommit, Error> {
        op("commit deployment", async {
            let tenant = grant.tenant();
            let now = self.clock.now();
            let mut tx = begin_tx(&self.pool).await?;
            self.lock_tenant(&mut tx, tenant).await?;
            let Some(row) = self.lock_deployment(&mut tx, tenant, id).await? else {
                return Ok(DraftCommit::NotFound);
            };
            if row.committed_at.is_some() {
                return Ok(DraftCommit::AlreadyCommitted);
            }
            let state = DraftState::Draft {
                created_at: row.created_at,
                compiled: row.compiled,
            };
            let committed_at = match step_draft(Some(&state), DraftEvent::Commit, now) {
                Ok(Some(DraftState::Committed { at })) => at,
                Err(DraftError::Expired) => return Ok(DraftCommit::NotFound),
                Err(DraftError::NotCompiled) => return Ok(DraftCommit::NotCompiled),
                other => {
                    return Err(Error::data(format!("commit draft: {other:?}")));
                }
            };
            let pending = pending_deletions_of(&mut tx, tenant, id).await?;
            if !pending.is_empty() {
                return Ok(DraftCommit::PendingDeletion(pending));
            }
            mttx_sql::query(
                "UPDATE deployments SET committed_at = ? WHERE tenant_id = ? AND id = ?",
            )
            .bind(committed_at)
            .bind(tenant)
            .bind(id)
            .execute(&mut tx)
            .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeploymentCommitted {
                    deployment: id.clone(),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(DraftCommit::Committed(Deployment {
                id: row.id,
                state: DeploymentState::Pending,
                base: row.base_id,
                message: row.message,
                created_at: row.created_at,
                created_by: row.created_by.0,
                activations: Vec::new(),
                warnings: row
                    .warnings
                    .map(|Json(warnings)| warnings)
                    .unwrap_or_default(),
            }))
        })
        .await
    }

    /// Objects waiting to be deleted from storage, at most `limit` of them. Each is deleted, then
    /// cleared with `deployment_object_deletion_clear`.
    pub async fn deployment_object_deletions_pending(
        &self,
        limit: u32,
    ) -> Result<Vec<(TenantId, ObjectKind, Sha256)>, Error> {
        op("list pending object deletions", async {
            let rows: Vec<(TenantId, String, Sha256)> = mttx_sql::query(
                "SELECT tenant_id, kind, sha256 FROM deployment_object_deletions
         ORDER BY tenant_id, kind, sha256 LIMIT ?",
            )
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter()
                .map(|(tenant, kind, sha256)| {
                    let (kind, sha256) = object_of(&kind, sha256)?;
                    Ok((tenant, kind, sha256))
                })
                .collect()
        })
        .await
    }

    /// Removes an object's pending deletion. Call it only after the object is gone from storage.
    pub async fn deployment_object_deletion_clear(
        &self,
        grant: &Grant<Sweep, mttx_authz::Tenant, System>,
        kind: ObjectKind,
        sha256: &Sha256,
    ) -> Result<(), Error> {
        op("clear an object deletion", async {
            let tenant = grant.tenant();
            let mut tx = begin_tx(&self.pool).await?;
            self.lock_tenant(&mut tx, tenant).await?;
            mttx_sql::query(
                "DELETE FROM deployment_object_deletions WHERE tenant_id = ? AND kind = ? AND sha256 = ?",
            )
            .bind(tenant)
            .bind(kind.as_str())
            .bind(sha256)
            .execute(&mut tx)
            .await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// The given objects that are waiting to be deleted from storage. A caller that is about to
    /// rely on one of them must not, so it re-uploads or recreates the draft.
    pub async fn deployment_object_deletions_among(
        &self,
        grant: &Grant<DeploymentsWrite>,
        objects: &[(ObjectKind, Sha256)],
    ) -> Result<Vec<(ObjectKind, Sha256)>, Error> {
        op("check pending object deletions", async {
            let tenant = grant.tenant();
            let mut tx = begin_tx(&self.pool).await?;
            self.lock_tenant(&mut tx, tenant).await?;
            let mut pending = Vec::new();
            for (kind, sha256) in objects {
                let (count,): (i64,) = mttx_sql::query(
                    "SELECT COUNT(*) FROM deployment_object_deletions WHERE tenant_id = ? AND kind = ? AND sha256 = ?",
                )
                .bind(tenant)
                .bind(kind.as_str())
                .bind(sha256)
                .fetch_one(&mut tx)
                .await?;
                if count > 0 {
                    pending.push((*kind, sha256.clone()));
                }
            }
            tx.commit().await?;
            Ok(pending)
        })
        .await
    }

    /// Drafts whose lifetime has passed at `now`, oldest first, at most `limit` of them.
    pub async fn deployment_drafts_expired(
        &self,
        now: Timestamp,
        limit: u32,
    ) -> Result<Vec<(TenantId, DeploymentId)>, Error> {
        op("list expired drafts", async {
            let cutoff = now.add_seconds(-DRAFT_LIFETIME_SECONDS);
            mttx_sql::query(
                "SELECT tenant_id, id FROM deployments
         WHERE committed_at IS NULL AND created_at <= ?
         ORDER BY created_at LIMIT ?",
            )
            .bind(cutoff)
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from)
        })
        .await
    }

    /// Expires a draft in one transaction: deletes its rows, then reports each object it was
    /// responsible for that no remaining row references. An object still referenced passes the
    /// responsibility to the rows that remain, so the last of them to go frees it.
    pub async fn deployment_draft_expire(
        &self,
        grant: &Grant<Sweep, mttx_authz::Tenant, System>,
        id: &DeploymentId,
    ) -> Result<DraftExpiry, Error> {
        op("expire draft deployment", async {
            let tenant = grant.tenant();
            let now = self.clock.now();
            let mut tx = begin_tx(&self.pool).await?;
            self.lock_tenant(&mut tx, tenant).await?;
            let Some(row) = self.lock_deployment(&mut tx, tenant, id).await? else {
                return Ok(DraftExpiry::NotFound);
            };
            if row.committed_at.is_some() {
                return Ok(DraftExpiry::NotFound);
            }
            let state = DraftState::Draft {
                created_at: row.created_at,
                compiled: row.compiled,
            };
            match step_draft(Some(&state), DraftEvent::Expire, now) {
                Ok(None) => {}
                Err(DraftError::NotDue) => return Ok(DraftExpiry::NotDue),
                other => return Err(Error::data(format!("expire draft: {other:?}"))),
            }

            let objects: Vec<(String, Sha256, bool)> = mttx_sql::query(
                "SELECT kind, sha256, uploaded FROM deployment_assets
         WHERE tenant_id = ? AND deployment_id = ?",
            )
            .bind(tenant)
            .bind(id)
            .fetch_all(&mut tx)
            .await?;
            for statement in [
                "DELETE FROM deployment_assets WHERE tenant_id = ? AND deployment_id = ?",
                "DELETE FROM deployment_secret_refs WHERE tenant_id = ? AND deployment_id = ?",
                "DELETE FROM deployments WHERE tenant_id = ? AND id = ?",
            ] {
                mttx_sql::query(statement)
                    .bind(tenant)
                    .bind(id)
                    .execute(&mut tx)
                    .await?;
            }

            let mut freed = ExpiredDraft::default();
            for (kind, sha256, responsible) in objects {
                if !responsible {
                    continue;
                }
                let kind = ObjectKind::parse(&kind)
                    .ok_or_else(|| Error::data(format!("unknown object kind {kind}")))?;
                if object_referenced(&mut tx, tenant, kind, &sha256).await? {
                    mttx_sql::query(
                        "UPDATE deployment_assets SET uploaded = ?
         WHERE tenant_id = ? AND kind = ? AND sha256 = ?",
                    )
                    .bind(true)
                    .bind(tenant)
                    .bind(kind.as_str())
                    .bind(&sha256)
                    .execute(&mut tx)
                    .await?;
                } else {
                    freed.objects.push((kind, sha256));
                }
            }
            for (kind, sha256) in &freed.objects {
                record_deletion(&mut tx, tenant, *kind, sha256).await?;
            }
            tx.commit().await?;
            Ok(DraftExpiry::Expired(freed))
        })
        .await
    }

    /// The files a committed deployment references, or none when no committed deployment has this ID.
    pub async fn deployment_files(
        &self,
        grant: &Grant<DeploymentsRead>,
        id: &DeploymentId,
    ) -> Result<Option<Vec<Sha256>>, Error> {
        op("list deployment files", async {
            let tenant = grant.tenant();
            let committed: Option<(DeploymentId,)> = mttx_sql::query(
                "SELECT id FROM deployments WHERE tenant_id = ? AND id = ? AND committed_at IS NOT NULL",
            )
            .bind(tenant)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
            if committed.is_none() {
                return Ok(None);
            }
            let rows: Vec<(Sha256,)> = mttx_sql::query(
                "SELECT sha256 FROM deployment_assets
         WHERE tenant_id = ? AND deployment_id = ? AND kind = ? ORDER BY sha256",
            )
            .bind(tenant)
            .bind(id)
            .bind(ObjectKind::File.as_str())
            .fetch_all(&self.pool)
            .await?;
            Ok(Some(rows.into_iter().map(|(sha256,)| sha256).collect()))
        })
        .await
    }

    /// Every object a deployment depends on, of every kind, as recorded when it was created and
    /// compiled. Empty when no deployment has this ID.
    pub async fn deployment_objects(
        &self,
        grant: &Grant<DeploymentsWrite>,
        id: &DeploymentId,
    ) -> Result<Vec<(ObjectKind, Sha256)>, Error> {
        op("list deployment objects", async {
            let tenant = grant.tenant();
            let rows: Vec<(String, Sha256)> = mttx_sql::query(
                "SELECT kind, sha256 FROM deployment_assets WHERE tenant_id = ? AND deployment_id = ?",
            )
            .bind(tenant)
            .bind(id)
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter()
                .map(|(kind, sha256)| {
                    ObjectKind::parse(&kind)
                        .map(|kind| (kind, sha256))
                        .ok_or_else(|| Error::data(format!("unknown object kind {kind}")))
                })
                .collect()
        })
        .await
    }

    pub async fn deployment_list(
        &self,
        grant: &Grant<DeploymentsRead>,
        page: Page,
    ) -> Result<DeploymentPage, Error> {
        op("list deployments", async {
            let tenant = grant.tenant();
            let limit = page_limit(page.limit);
            let active = active_version(&self.pool, tenant).await?;
            let rows = mttx_sql::query(format!(
                "SELECT {} FROM deployments WHERE tenant_id = ? AND committed_at IS NOT NULL",
                DeploymentRow::COLUMNS
            ))
            .bind(tenant)
            .filter(" AND id < ?", page.cursor)
            .push(" ORDER BY id DESC LIMIT ?")
            .bind(limit as i64 + 1)
            .fetch_all::<DeploymentRow>(&self.pool)
            .await?;
            let (page_rows, next_cursor) = split_page(rows, limit, |row| row.id.clone());
            let ids: Vec<DeploymentId> = page_rows.iter().map(|row| row.id.clone()).collect();
            let mut activations = activations_of(&self.pool, tenant, &ids).await?;
            let items: Vec<Deployment> = page_rows
                .into_iter()
                .map(|row| {
                    let logged = activations.remove(&row.id).unwrap_or_default();
                    deployment_from_row(row, active.clone(), logged)
                })
                .collect();
            Ok(DeploymentPage { items, next_cursor })
        })
        .await
    }

    pub async fn deployment_get(
        &self,
        grant: &Grant<DeploymentsRead>,
        id: &DeploymentId,
    ) -> Result<Option<DeploymentRecord>, Error> {
        op("get deployment", async {
            let tenant = grant.tenant();
            let active = active_version(&self.pool, tenant).await?;
            let row = mttx_sql::query(format!(
                "SELECT {} FROM deployments WHERE tenant_id = ? AND id = ? AND committed_at IS NOT NULL",
                DeploymentRow::COLUMNS
            ))
            .bind(tenant)
            .bind(id)
            .fetch_optional::<DeploymentRow>(&self.pool)
            .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            let mut logged = activations_of(&self.pool, tenant, std::slice::from_ref(id)).await?;
            let deployment =
                deployment_from_row(row, active, logged.remove(id).unwrap_or_default());

            let secret_rows: Vec<(SecretName, SecretVersion)> = mttx_sql::query(
                "SELECT name, version FROM deployment_secret_refs
         WHERE tenant_id = ? AND deployment_id = ? ORDER BY name",
            )
            .bind(tenant)
            .bind(id)
            .fetch_all(&self.pool)
            .await?;
            let secrets = secret_rows
                .into_iter()
                .map(|(name, version)| SecretRef::new(name, version))
                .collect();

            Ok(Some(DeploymentRecord {
                deployment,
                secrets,
            }))
        })
        .await
    }

    /// The config content hash for a deployment, if it exists.
    pub async fn deployment_config(
        &self,
        tenant: &TenantId,
        id: &DeploymentId,
    ) -> Result<Option<Sha256>, Error> {
        op("get deployment config", async {
            mttx_sql::query("SELECT config_sha256 FROM deployments WHERE tenant_id = ? AND id = ? AND committed_at IS NOT NULL")
                .bind(tenant)
                .bind(id)
                .fetch_optional::<(Sha256,)>(&self.pool)
                .await
                .map(|row| row.map(|(sha,)| sha))
                .map_err(Error::from)
        })
        .await
    }

    /// Activates a deployment: appends an activation, moves the tenant's active deployment and
    /// sets its domain and retention, in one transaction. A refused approval records
    /// `deployment.approval_rejected` in a transaction of its own, so the record survives the refusal.
    pub async fn deployment_approve(
        &self,
        grant: &Grant<DeploymentsApprove>,
        id: DeploymentId,
        plan: ActivationPlan,
    ) -> Result<DeploymentApprove, Error> {
        op("approve deployment", async {
            let now = self.clock.now();
            let tenant = grant.tenant();
            let approved_by = grant.principal().actor().clone();
            let ActivationPlan {
                force,
                domain,
                management_host,
                warnings: planned_warnings,
                audit_retention_days,
                verified_domain,
            } = plan;
            let mut tx = begin_tx(&self.pool).await?;
            if !self.lock_live_tenant(&mut tx, tenant).await? {
                return Ok(DeploymentApprove::NotFound);
            }
            let row = mttx_sql::query(format!(
                "SELECT {} FROM deployments WHERE tenant_id = ? AND id = ? AND committed_at IS NOT NULL",
                DeploymentRow::COLUMNS
            ))
            .bind(tenant)
            .bind(&id)
            .fetch_optional::<DeploymentRow>(&mut tx)
            .await?;
            let Some(row) = row else {
                return Ok(DeploymentApprove::NotFound);
            };
            let active = active_version(&mut tx, tenant).await?;
            if active.as_ref() == Some(&id) {
                return Ok(DeploymentApprove::AlreadyActive);
            }

            let (previous_activations,): (i64,) = mttx_sql::query(
                "SELECT COUNT(*) FROM deployment_activations WHERE tenant_id = ? AND deployment_id = ?",
            )
            .bind(tenant)
            .bind(&id)
            .fetch_one(&mut tx)
            .await?;
            let mut warnings = row
                .warnings
                .as_ref()
                .map(|Json(warnings)| warnings.clone())
                .unwrap_or_default();
            if previous_activations == 0 && row.base_id != active {
                warnings.push(stale_base_warning(row.base_id.clone(), active.clone()));
            }
            warnings.extend(planned_warnings);
            if !warnings.is_empty() && !force {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Denied {
                        reason: "the deployment has warnings that need force".to_owned(),
                    },
                    AuditData::DeploymentApprovalRejected {
                        deployment: id.clone(),
                        warnings: warnings.clone(),
                    },
                )
                .await?;
                tx.commit().await?;
                return Ok(DeploymentApprove::Warnings(warnings));
            }

            let mut taken = false;
            if let Some(domain) = domain.as_deref() {
                let other: Option<(TenantId,)> =
                    mttx_sql::query("SELECT id FROM tenants WHERE domain = ? AND id <> ?")
                        .bind(domain)
                        .bind(tenant)
                        .fetch_optional::<(TenantId,)>(&mut tx)
                        .await?;
                taken |= other.is_some();
            }
            if let Some(host) = management_host.as_deref() {
                let other: Option<(TenantId,)> =
                    mttx_sql::query("SELECT id FROM tenants WHERE management_host = ? AND id <> ?")
                        .bind(host)
                        .bind(tenant)
                        .fetch_optional::<(TenantId,)>(&mut tx)
                        .await?;
                taken |= other.is_some();
            }
            if taken {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Denied {
                        reason: "another tenant uses this domain or management host".to_owned(),
                    },
                    AuditData::DeploymentApprovalRejected {
                        deployment: id.clone(),
                        warnings: Vec::new(),
                    },
                )
                .await?;
                tx.commit().await?;
                return Ok(DeploymentApprove::DomainTaken);
            }

            let (before_domain,): (Option<String>,) =
                mttx_sql::query("SELECT domain FROM tenants WHERE id = ?")
                    .bind(tenant)
                    .fetch_one(&mut tx)
                    .await?;
            mttx_sql::query(
                "UPDATE tenants SET domain = ?, management_host = ?, audit_retention_days = ? WHERE id = ?",
            )
            .bind(domain.as_deref())
            .bind(management_host.as_deref())
            .bind(i64::from(audit_retention_days))
            .bind(tenant)
            .execute(&mut tx)
            .await?;
            append_activation(&mut tx, tenant, &id, &approved_by, now).await?;
            wake_android_devices(&mut tx, tenant, now).await?;
            let activations = activations_of(&mut tx, tenant, std::slice::from_ref(&id))
                .await?
                .remove(&id)
                .unwrap_or_default();
            let deployment = deployment_from_row(row, Some(id.clone()), activations);

            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeploymentApproved {
                    deployment: id.clone(),
                    previous: active,
                    forced: force && !warnings.is_empty(),
                    warnings,
                },
            )
            .await?;
            if before_domain != domain {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DomainChanged {
                        before: before_domain,
                        after: domain.clone(),
                    },
                )
                .await?;
            }
            if let (true, Some(domain)) = (verified_domain, domain) {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DomainVerified { domain },
                )
                .await?;
            }
            tx.commit().await?;
            Ok(DeploymentApprove::Approved(deployment))
        })
        .await
    }

    /// Records an approval the caller refused before it reached the depot, such as one that would
    /// lock the approver out. The request fails when the record can't be written.
    pub async fn deployment_approval_refused(
        &self,
        grant: &Grant<DeploymentsApprove>,
        id: &DeploymentId,
        reason: &str,
    ) -> Result<(), Error> {
        op("record a refused approval", async {
            let event = self.audit(
                grant,
                Outcome::Denied {
                    reason: reason.to_owned(),
                },
                AuditData::DeploymentApprovalRejected {
                    deployment: id.clone(),
                    warnings: Vec::new(),
                },
            );
            self.audit_append(&event).await
        })
        .await
    }

    /// Records that a committed deployment's configuration was read. The read fails when the record
    /// can't be written.
    pub async fn deployment_config_read(
        &self,
        grant: &Grant<DeploymentsRead>,
        id: &DeploymentId,
    ) -> Result<(), Error> {
        op("record a configuration read", async {
            let event = self.audit(
                grant,
                Outcome::Success,
                AuditData::DeploymentConfigRead {
                    deployment: id.clone(),
                },
            );
            self.audit_append(&event).await
        })
        .await
    }

    /// Records that download links were issued for stored files. A link works for anyone holding
    /// it, so issuing it is the event. The links are not returned until the record commits.
    pub async fn file_downloads_issued(
        &self,
        grant: &Grant<DeploymentsRead>,
        files: &[Sha256],
    ) -> Result<(), Error> {
        op("record file downloads", async {
            let mut tx = begin_tx(&self.pool).await?;
            for sha256 in files {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::FileDownloaded {
                        sha256: sha256.clone(),
                        name: None,
                    },
                )
                .await?;
            }
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// Look up the stable policy identity assigned to a configuration source.
    pub async fn policy_mapping_get(
        &self,
        tenant: &TenantId,
        source_key: &str,
    ) -> Result<Option<PolicyId>, Error> {
        op("get Android policy mapping", async {
            let row: Option<(PolicyId,)> = mttx_sql::query(
                "SELECT policy_id FROM android_policies WHERE tenant_id = ? AND source_key = ?",
            )
            .bind(tenant)
            .bind(source_key)
            .fetch_optional(&self.pool)
            .await?;
            Ok(row.map(|(policy_id,)| policy_id))
        })
        .await
    }

    /// What a deployment was compiled to, or none when the deployment does not exist.
    /// A missing manifest or bundle means the deployment has no policies of that platform.
    pub async fn deployment_artefacts(
        &self,
        tenant: &TenantId,
        id: &DeploymentId,
    ) -> Result<Option<crate::DeploymentArtefacts>, Error> {
        op("get deployment artefacts", async {
            let row: Option<ArtefactRow> = mttx_sql::query(
                "SELECT config_sha256, android_manifest, apple_bundle, windows_bundle FROM deployments WHERE tenant_id = ? AND id = ? AND committed_at IS NOT NULL",
            )
            .bind(tenant)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
            Ok(row.map(|(config, android_manifest, apple_bundle, windows_bundle)| crate::DeploymentArtefacts {
                config,
                android_manifest,
                apple_bundle,
                windows_bundle,
            }))
        })
        .await
    }
}
