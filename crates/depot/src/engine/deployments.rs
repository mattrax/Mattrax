use super::*;

sql_row! {
    struct DeploymentRow {
        version: DeploymentVersion,
        base_version: Option<DeploymentVersion>,
        message: Option<String>,
        created_at: Timestamp,
        created_by: Json<Actor>,
        warnings: Option<Json<Vec<Issue>>>,
    }
}

pub(super) async fn append_activation(
    tx: &mut Transaction,
    tenant: &TenantId,
    version: DeploymentVersion,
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
        "INSERT INTO deployment_activations (tenant_id, seq, version, actor, activated_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(tenant)
    .bind(last_seq + 1)
    .bind(version)
    .bind(Json(actor))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

pub(super) async fn activations_of<E>(
    executor: E,
    tenant: &TenantId,
    versions: &[DeploymentVersion],
) -> Result<std::collections::BTreeMap<DeploymentVersion, Vec<Activation>>, Error>
where
    E: mttx_sql::Executor,
{
    if versions.is_empty() {
        return Ok(std::collections::BTreeMap::new());
    }
    let sql = format!(
        "SELECT version, seq, actor, activated_at FROM deployment_activations
         WHERE tenant_id = ? AND version IN ({})
         ORDER BY version, seq",
        placeholders(versions.len())
    );
    let mut query = mttx_sql::query(sql.as_str()).bind(tenant);
    for version in versions {
        query = query.bind(*version);
    }
    let rows = query.fetch_all(executor).await?;
    let mut by_version: std::collections::BTreeMap<DeploymentVersion, Vec<Activation>> =
        std::collections::BTreeMap::new();
    for (version, seq, Json(actor), activated_at) in rows {
        by_version.entry(version).or_default().push(Activation {
            seq,
            actor,
            activated_at,
        });
    }
    Ok(by_version)
}

/// The tenant's active version: the version of its latest activation.
pub(super) async fn active_version<E>(
    executor: E,
    tenant: &TenantId,
) -> Result<Option<DeploymentVersion>, Error>
where
    E: mttx_sql::Executor,
{
    let row: Option<(DeploymentVersion,)> = mttx_sql::query(
        "SELECT version FROM deployment_activations WHERE tenant_id = ? ORDER BY seq DESC LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(executor)
    .await?;
    Ok(row.map(|(version,)| version))
}

/// A deployment's config and compiled artefacts: config, Android manifest, Apple bundle, Windows bundle.
type ArtefactRow = (Sha256, Option<Sha256>, Option<Sha256>, Option<Sha256>);

fn deployment_from_row(
    row: DeploymentRow,
    active_version: Option<DeploymentVersion>,
    activations: Vec<Activation>,
) -> Deployment {
    let state = if active_version == Some(row.version) {
        DeploymentState::Active
    } else if activations.is_empty() {
        DeploymentState::Pending
    } else {
        DeploymentState::Superseded
    };
    Deployment {
        version: row.version,
        state,
        base: row.base_version,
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
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> Result<DeploymentCreate, Error> {
        op("create deployment", async {
            let NewDeployment {
                config,
                message,
                secrets,
                android_manifest,
                warnings,
                apple_bundle,
                windows_bundle,
                policies,
            } = deployment;
            let created_at = self.clock.now();
            let secret_refs: BTreeSet<SecretRef> = secrets.into_iter().collect();

            let mut tx = begin_tx(&self.pool).await?;
            if !self.lock_live_tenant(&mut tx, tenant).await? {
                return Ok(DeploymentCreate::TenantNotFound);
            }
            let (version,): (DeploymentVersion,) = mttx_sql::query(
                "SELECT COALESCE(MAX(version), 0) + 1 FROM deployments WHERE tenant_id = ?",
            )
            .bind(tenant)
            .fetch_one(&mut tx)
            .await?;
            let base = active_version(&mut tx, tenant).await?;


            if !secret_refs.is_empty() {
                let sql = format!(
                    "SELECT name, MAX(version) FROM secret_versions
             WHERE tenant_id = ? AND deleted_at IS NULL AND name IN ({})
             GROUP BY name",
                    placeholders(secret_refs.len())
                );
                let mut query = mttx_sql::query(sql.as_str()).bind(tenant);
                for reference in &secret_refs {
                    query = query.bind(&reference.name);
                }
                let latest_versions: std::collections::BTreeMap<SecretName, Option<SecretVersion>> =
                    query.fetch_all(&mut tx).await?.into_iter().collect();
                let rejections: Vec<SecretRejection> = secret_refs
                    .iter()
                    .filter_map(|reference| {
                        match latest_versions.get(&reference.name).copied().flatten() {
                            None => Some(SecretRejection::Missing(reference.clone())),
                            Some(latest) if latest != reference.version => {
                                Some(SecretRejection::Stale {
                                    reference: reference.clone(),
                                    latest,
                                })
                            }
                            Some(_) => None,
                        }
                    })
                    .collect();
                if !rejections.is_empty() {
                    return Ok(DeploymentCreate::Rejected(rejections));
                }
            }

            mttx_sql::query(
                "INSERT INTO deployments
            (tenant_id, version, base_version, config_sha256, message, created_at, created_by, warnings,
             android_manifest, apple_bundle, windows_bundle)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(tenant)
            .bind(version)
            .bind(base)
            .bind(config.clone())
            .bind(message.as_deref())
            .bind(created_at)
            .bind(Json(created_by))
            .bind(Json(warnings.clone()))
            .bind(android_manifest.clone())
            .bind(apple_bundle.clone())
            .bind(windows_bundle.clone())
            .execute(&mut tx)
            .await?;
            write_policy_mappings(&mut tx, tenant, &policies).await?;

            if !secret_refs.is_empty() {
                let sql = format!(
                    "INSERT INTO deployment_secret_refs (tenant_id, deployment, name, version) VALUES {}",
                    row_placeholders(secret_refs.len(), 4)
                );
                let mut query = mttx_sql::query(sql.as_str());
                for reference in &secret_refs {
                    query = query
                        .bind(tenant)
                        .bind(version)
                        .bind(&reference.name)
                        .bind(reference.version);
                }
                query.execute(&mut tx).await?;
            }

            tx.commit().await?;
            Ok(DeploymentCreate::Created(Deployment {
                version,
                state: DeploymentState::Pending,
                base,
                message,
                created_at,
                created_by: created_by.clone(),
                activations: Vec::new(),
                warnings,
            }))
        })
        .await
    }

    pub async fn deployment_list(
        &self,
        tenant: &TenantId,
        page: Page,
    ) -> Result<DeploymentPage, Error> {
        op("list deployments", async {
            let limit = page_limit(page.limit);
            let active = active_version(&self.pool, tenant).await?;
            let rows = mttx_sql::query(format!(
                "SELECT {} FROM deployments WHERE tenant_id = ?",
                DeploymentRow::COLUMNS
            ))
            .bind(tenant)
            .filter(" AND version < ?", page.cursor)
            .push(" ORDER BY version DESC LIMIT ?")
            .bind(limit as i64 + 1)
            .fetch_all::<DeploymentRow>(&self.pool)
            .await?;
            let (page_rows, next_cursor) = split_page(rows, limit, |row| row.version);
            let versions: Vec<DeploymentVersion> =
                page_rows.iter().map(|row| row.version).collect();
            let mut activations = activations_of(&self.pool, tenant, &versions).await?;
            let items: Vec<Deployment> = page_rows
                .into_iter()
                .map(|row| {
                    let logged = activations.remove(&row.version).unwrap_or_default();
                    deployment_from_row(row, active, logged)
                })
                .collect();
            Ok(DeploymentPage { items, next_cursor })
        })
        .await
    }

    pub async fn deployment_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<DeploymentRecord>, Error> {
        op("get deployment", async {
            let active = active_version(&self.pool, tenant).await?;
            let row = mttx_sql::query(format!(
                "SELECT {} FROM deployments WHERE tenant_id = ? AND version = ?",
                DeploymentRow::COLUMNS
            ))
            .bind(tenant)
            .bind(version)
            .fetch_optional::<DeploymentRow>(&self.pool)
            .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            let mut logged = activations_of(&self.pool, tenant, &[version]).await?;
            let deployment =
                deployment_from_row(row, active, logged.remove(&version).unwrap_or_default());

            let secret_rows: Vec<(SecretName, SecretVersion)> = mttx_sql::query(
                "SELECT name, version FROM deployment_secret_refs
         WHERE tenant_id = ? AND deployment = ? ORDER BY name",
            )
            .bind(tenant)
            .bind(version)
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
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        op("get deployment config", async {
            mttx_sql::query(
                "SELECT config_sha256 FROM deployments WHERE tenant_id = ? AND version = ?",
            )
            .bind(tenant)
            .bind(version)
            .fetch_optional::<(Sha256,)>(&self.pool)
            .await
            .map(|row| row.map(|(sha,)| sha))
            .map_err(Error::from)
        })
        .await
    }

    /// Activate a deployment: append an activation, move the tenant's active
    /// version and set its domain, in one transaction.
    pub async fn deployment_approve(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        approved_by: &Actor,
        plan: ActivationPlan,
    ) -> Result<DeploymentApprove, Error> {
        op("approve deployment", async {
            let now = self.clock.now();
            let ActivationPlan {
                force,
                domain,
                management_host,
                warnings: planned_warnings,
            } = plan;
            let mut tx = begin_tx(&self.pool).await?;
            if !self.lock_live_tenant(&mut tx, tenant).await? {
                return Ok(DeploymentApprove::NotFound);
            }
            let row = mttx_sql::query(format!(
                "SELECT {} FROM deployments WHERE tenant_id = ? AND version = ?",
                DeploymentRow::COLUMNS
            ))
            .bind(tenant)
            .bind(version)
            .fetch_optional::<DeploymentRow>(&mut tx)
            .await?;
            let Some(row) = row else {
                return Ok(DeploymentApprove::NotFound);
            };
            let active = active_version(&mut tx, tenant).await?;
            if active == Some(version) {
                return Ok(DeploymentApprove::AlreadyActive);
            }

            let (previous_activations,): (i64,) = mttx_sql::query(
                "SELECT COUNT(*) FROM deployment_activations WHERE tenant_id = ? AND version = ?",
            )
            .bind(tenant)
            .bind(version)
            .fetch_one(&mut tx)
            .await?;
            let mut warnings = row
                .warnings
                .as_ref()
                .map(|Json(warnings)| warnings.clone())
                .unwrap_or_default();
            if previous_activations == 0 && row.base_version != active {
                warnings.push(stale_base_warning(row.base_version, active));
            }
            warnings.extend(planned_warnings);
            if !warnings.is_empty() && !force {
                return Ok(DeploymentApprove::Warnings(warnings));
            }

            if let Some(domain) = domain.as_deref() {
                let taken: Option<(TenantId,)> =
                    mttx_sql::query("SELECT id FROM tenants WHERE domain = ? AND id <> ?")
                        .bind(domain)
                        .bind(tenant)
                        .fetch_optional::<(TenantId,)>(&mut tx)
                        .await?;
                if taken.is_some() {
                    return Ok(DeploymentApprove::DomainTaken);
                }
            }
            if let Some(host) = management_host.as_deref() {
                let taken: Option<(TenantId,)> =
                    mttx_sql::query("SELECT id FROM tenants WHERE management_host = ? AND id <> ?")
                        .bind(host)
                        .bind(tenant)
                        .fetch_optional::<(TenantId,)>(&mut tx)
                        .await?;
                if taken.is_some() {
                    return Ok(DeploymentApprove::DomainTaken);
                }
            }

            mttx_sql::query("UPDATE tenants SET domain = ?, management_host = ? WHERE id = ?")
                .bind(domain.as_deref())
                .bind(management_host.as_deref())
                .bind(tenant)
                .execute(&mut tx)
                .await?;
            append_activation(&mut tx, tenant, version, approved_by, now).await?;
            wake_android_devices(&mut tx, tenant, now).await?;
            let activations = activations_of(&mut tx, tenant, &[version])
                .await?
                .remove(&version)
                .unwrap_or_default();
            let deployment = deployment_from_row(row, Some(version), activations);

            tx.commit().await?;
            Ok(DeploymentApprove::Approved(deployment))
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
            let row: Option<(String,)> = mttx_sql::query(
                "SELECT policy_id FROM android_policies WHERE tenant_id = ? AND source_key = ?",
            )
            .bind(tenant)
            .bind(source_key)
            .fetch_optional(&self.pool)
            .await?;
            row.map(|(policy_id,)| PolicyId::parse(policy_id).map_err(Error::data))
                .transpose()
        })
        .await
    }

    /// What a deployment was compiled to, or none when the deployment does not exist.
    /// A missing manifest or bundle means the deployment has no policies of that platform.
    pub async fn deployment_artefacts(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<crate::DeploymentArtefacts>, Error> {
        op("get deployment artefacts", async {
            let row: Option<ArtefactRow> = mttx_sql::query(
                "SELECT config_sha256, android_manifest, apple_bundle, windows_bundle FROM deployments WHERE tenant_id = ? AND version = ?",
            )
            .bind(tenant)
            .bind(version)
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
