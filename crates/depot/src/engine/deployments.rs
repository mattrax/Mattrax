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
                files,
                warnings,
                android_manifest,
                apple_bundle,
                policies,
            } = deployment;
            let created_at = self.clock.now();
            let secret_refs: Vec<SecretRef> = secrets
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let file_hashes: Vec<Sha256> = files
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();

            let mut tx = begin_tx(&self.pool).await?;
            let updated =
                mttx_sql::query("UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?")
                    .bind(tenant)
                    .execute(&mut tx)
                    .await?;
            if updated.rows_affected() == 0 {
                return Ok(DeploymentCreate::TenantNotFound);
            }
            let (version, base): (DeploymentVersion, Option<DeploymentVersion>) =
                mttx_sql::query("SELECT latest_version, active_version FROM tenants WHERE id = ?")
                    .bind(tenant)
                    .fetch_one(&mut tx)
                    .await?;

            mttx_sql::query(
                "INSERT INTO deployments
            (tenant_id, version, base_version, config_sha256, message, created_at, created_by, warnings,
             android_manifest, apple_bundle)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
            .execute(&mut tx)
            .await?;
            write_policy_mappings(&mut tx, tenant, &policies).await?;

            if !secret_refs.is_empty() {
                let sql = format!(
                    "SELECT name, MAX(version) FROM secret_versions
             WHERE tenant_id = ? AND deleted_at IS NULL AND name IN ({})
             GROUP BY name",
                    placeholders(secret_refs.len())
                );
                let mut query =
                    mttx_sql::query(sql.as_str()).bind(tenant);
                for reference in &secret_refs {
                    query = query.bind(&reference.name);
                }
                let latest_versions: std::collections::BTreeMap<SecretName, Option<u32>> =
                    query.fetch_all(&mut tx).await?.into_iter().collect();
                let mut missing_secrets = Vec::new();
                let mut stale_secrets = Vec::new();
                for reference in &secret_refs {
                    match latest_versions.get(&reference.name).copied().flatten() {
                        None => missing_secrets.push(reference.clone()),
                        Some(latest) if latest != reference.version => {
                            stale_secrets.push(reference.clone())
                        }
                        Some(_) => {}
                    }
                }
                if !missing_secrets.is_empty() || !stale_secrets.is_empty() {
                    drop(tx);
                    if !missing_secrets.is_empty() {
                        return Ok(DeploymentCreate::MissingSecrets(missing_secrets));
                    }
                    return Ok(DeploymentCreate::StaleSecrets(stale_secrets));
                }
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

            if !file_hashes.is_empty() {
                let sql = format!(
                    "INSERT INTO deployment_files (tenant_id, version, sha256)
             SELECT tenant_id, ?, sha256
             FROM files
             WHERE tenant_id = ? AND sha256 IN ({})",
                    placeholders(file_hashes.len())
                );
                let mut query = mttx_sql::query(sql.as_str()).bind(version).bind(tenant);
                for hash in &file_hashes {
                    query = query.bind(hash);
                }
                let inserted = query.execute(&mut tx).await?;
                if inserted.rows_affected() < file_hashes.len() as u64 {
                    let copied: BTreeSet<Sha256> = mttx_sql::query(
                        "SELECT sha256 FROM deployment_files WHERE tenant_id = ? AND version = ?",
                    )
                    .bind(tenant)
                    .bind(version)
                    .fetch_all::<(Sha256,)>(&mut tx)
                    .await?
                    .into_iter()
                    .map(|(sha,)| sha).collect();
                    let missing: Vec<Sha256> = file_hashes
                        .iter()
                        .filter(|sha| !copied.contains(sha))
                        .cloned()
                        .collect();
                    return Ok(DeploymentCreate::MissingFiles(missing));
                }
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

    /// The tenant's active version, if it has one.
    async fn active_deployment_version(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<DeploymentVersion>, Error> {
        let active: Option<(Option<DeploymentVersion>,)> =
            mttx_sql::query("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant)
                .fetch_optional::<(Option<DeploymentVersion>,)>(&self.pool)
                .await?;
        Ok(active.and_then(|(version,)| version))
    }

    pub async fn deployment_list(
        &self,
        tenant: &TenantId,
        page: Page,
    ) -> Result<DeploymentPage, Error> {
        op("list deployments", async {
            let limit = page_limit(page.limit);
            let active = self.active_deployment_version(tenant).await?;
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
            Ok(DeploymentPage {
                items,
                active,
                next_cursor,
            })
        })
        .await
    }

    pub async fn deployment_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<DeploymentDetail>, Error> {
        op("get deployment", async {
            let active = self.active_deployment_version(tenant).await?;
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

            let secret_rows: Vec<(SecretName, u32)> = mttx_sql::query(
                "SELECT name, version FROM deployment_secret_refs
         WHERE tenant_id = ? AND deployment = ? ORDER BY name",
            )
            .bind(tenant)
            .bind(version)
            .fetch_all(&self.pool)
            .await?;
            let secrets = secret_rows
                .into_iter()
                .map(|(name, version)| {
                    SecretRef::new(name, version).map_err(|error| Error::data(error.to_string()))
                })
                .collect::<Result<Vec<_>, _>>()?;

            let file_rows: Vec<(Sha256, u64)> = mttx_sql::query(
                "SELECT df.sha256, f.size
         FROM deployment_files df
         JOIN files f ON f.tenant_id = df.tenant_id AND f.sha256 = df.sha256
         WHERE df.tenant_id = ? AND df.version = ?
         ORDER BY df.sha256",
            )
            .bind(tenant)
            .bind(version)
            .fetch_all(&self.pool)
            .await?;
            let files = file_rows
                .into_iter()
                .map(|(sha256, size)| FileInfo { sha256, size })
                .collect();

            Ok(Some(DeploymentDetail {
                deployment,
                secrets,
                files,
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
    /// version, replace its access index and set its domain, in one transaction.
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
                grants,
                domain,
            } = plan;
            let mut tx = begin_tx(&self.pool).await?;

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
            let active_row: Option<DeploymentVersion> = match mttx_sql::query(
                "SELECT active_version FROM tenants WHERE id = ? AND deleted_at IS NULL",
            )
            .bind(tenant)
            .fetch_optional::<(Option<DeploymentVersion>,)>(&mut tx)
            .await?
            {
                Some((active,)) => active,
                None => {
                    return Ok(DeploymentApprove::NotFound);
                }
            };
            if active_row == Some(version) {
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
                .map(|Json(warnings)| warnings)
                .unwrap_or_default();
            if previous_activations == 0 && row.base_version != active_row {
                warnings.push(stale_base_warning(row.base_version, active_row));
            }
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

            let moved = mttx_sql::query(
                "UPDATE tenants SET active_version = ?, domain = ?
         WHERE id = ? AND deleted_at IS NULL
           AND ((active_version IS NULL AND ? IS NULL) OR active_version = ?)",
            )
            .bind(version)
            .bind(domain.as_deref())
            .bind(tenant)
            .bind(active_row)
            .bind(active_row)
            .execute(&mut tx)
            .await?;
            if moved.rows_affected() == 0 {
                return Ok(DeploymentApprove::Conflict);
            }

            replace_grant_rows(&mut tx, tenant, &grants).await?;
            append_activation(&mut tx, tenant, version, approved_by, now).await?;
            wake_devices_for_new_version(&mut tx, tenant, now).await?;
            tx.commit().await?;

            match self.deployment_get(tenant, version).await? {
                Some(detail) => Ok(DeploymentApprove::Approved(detail.deployment)),
                None => Ok(DeploymentApprove::NotFound),
            }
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

    /// The Android manifest and Apple bundle a deployment was compiled to, or
    /// none when the deployment does not exist. A missing part means the deployment
    /// has no policies of that platform.
    pub async fn deployment_artefacts(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<(Option<Sha256>, Option<Sha256>)>, Error> {
        op("get deployment artefacts", async {
            mttx_sql::query(
                "SELECT android_manifest, apple_bundle FROM deployments WHERE tenant_id = ? AND version = ?",
            )
            .bind(tenant)
            .bind(version)
            .fetch_optional::<(Option<Sha256>, Option<Sha256>)>(&self.pool)
            .await
            .map_err(Error::from)
        })
        .await
    }
}
