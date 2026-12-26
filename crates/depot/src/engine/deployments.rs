use super::*;

pub(super) const DEPLOYMENT_COLUMNS: &str =
    "version, base_version, message, created_at, created_by, warnings";

pub(super) type DeploymentRow = (
    i64,
    Option<i64>,
    Option<String>,
    String,
    String,
    Option<String>,
);

pub(super) async fn append_activation(
    tx: &mut Transaction,
    tenant: &TenantId,
    version: i64,
    actor_json: &str,
    now_text: &str,
    operation: &'static str,
) -> Result<(), Error> {
    let (last_seq,): (i64,) = mttx_sql::query_as(
        "SELECT COALESCE(MAX(seq), 0) FROM deployment_activations WHERE tenant_id = ?",
    )
    .bind(tenant.as_str())
    .fetch_one(&mut *tx)
    .await
    .db(operation)?;
    mttx_sql::query(
        "INSERT INTO deployment_activations (tenant_id, seq, version, actor, activated_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(tenant.as_str())
    .bind(last_seq + 1)
    .bind(version)
    .bind(actor_json)
    .bind(now_text)
    .execute(&mut *tx)
    .await
    .db(operation)?;
    Ok(())
}

pub(super) async fn activations_of<E>(
    executor: E,
    tenant: &TenantId,
    versions: &[i64],
    operation: &'static str,
) -> Result<std::collections::BTreeMap<i64, Vec<Activation>>, Error>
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
    let mut query =
        mttx_sql::query_as::<(i64, i64, String, String)>(sql.as_str()).bind(tenant.as_str());
    for version in versions {
        query = query.bind(*version);
    }
    let rows = query.fetch_all(executor).await.db(operation)?;
    let mut by_version: std::collections::BTreeMap<i64, Vec<Activation>> =
        std::collections::BTreeMap::new();
    for (version, seq, actor, activated_at) in rows {
        let seq = u32::try_from(seq)
            .map_err(|_| data_error(operation, format!("invalid activation sequence {seq}")))?;
        by_version.entry(version).or_default().push(Activation {
            seq,
            actor: decode_actor(&actor, operation)?,
            activated_at: decode_ts(&activated_at, operation)?,
        });
    }
    Ok(by_version)
}

pub(super) fn deployment_from_row(
    row: DeploymentRow,
    active_version: Option<DeploymentVersion>,
    activations: Vec<Activation>,
    operation: &'static str,
) -> Result<Deployment, Error> {
    let (version, base, message, created_at, created_by, warnings) = row;
    let version = parse_version(version, operation)?;
    let state = if active_version == Some(version) {
        DeploymentState::Active
    } else if activations.is_empty() {
        DeploymentState::Pending
    } else {
        DeploymentState::Superseded
    };
    Ok(Deployment {
        version,
        state,
        base: opt_version(base, operation)?,
        message,
        created_at: decode_ts(&created_at, operation)?,
        created_by: decode_actor(&created_by, operation)?,
        activations,
        warnings: decode_warnings(warnings, operation)?,
    })
}

impl Depot {
    /// Record a policy source's stable identity and current revision.
    pub async fn policy_mapping_put(
        &self,
        tenant: &TenantId,
        source_key: &str,
        policy_id: &PolicyId,
        revision: &str,
    ) -> Result<(), Error> {
        backend_policy_mapping_put(&self.pool, tenant, source_key, policy_id, revision).await
    }

    /// Store an immutable compiled declaration keyed by identifier and token.
    pub async fn declaration_put(
        &self,
        tenant: &TenantId,
        declaration: &Declaration,
    ) -> Result<(), Error> {
        backend_declaration_put(&self.pool, self.clock.as_ref(), tenant, declaration).await
    }

    /// Store an immutable manifest keyed by its token.
    pub async fn manifest_put(&self, tenant: &TenantId, manifest: &Manifest) -> Result<(), Error> {
        backend_manifest_put(&self.pool, self.clock.as_ref(), tenant, manifest).await
    }

    /// Associate a deployment version with the Android manifest it compiles to.
    pub async fn deployment_manifest_set(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        manifest_token: &Sha256,
    ) -> Result<(), Error> {
        backend_deployment_manifest_set(&self.pool, tenant, version, manifest_token).await
    }

    pub async fn deployment_create(
        &self,
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> Result<DeploymentCreate, Error> {
        const OP: &str = "create deployment";
        let NewDeployment {
            config,
            message,
            secrets,
            files,
            warnings,
        } = deployment;
        let created_at = self.clock.now();
        let created_by_json = serde_json::to_string(created_by).db(OP)?;
        let warnings_json = encode_warnings(&warnings, OP)?;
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

        let mut tx = begin_tx(&self.pool, OP).await?;
        let updated =
            mttx_sql::query("UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?")
                .bind(tenant.as_str())
                .execute(&mut tx)
                .await
                .db(OP)?;
        if updated.rows_affected() == 0 {
            drop(tx);
            return Ok(DeploymentCreate::TenantNotFound);
        }
        let (latest_version, active_version): (i64, Option<i64>) =
            mttx_sql::query_as("SELECT latest_version, active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_one(&mut tx)
                .await
                .db(OP)?;
        let version = parse_version(latest_version, OP)?;
        let base = opt_version(active_version, OP)?;

        mttx_sql::query(
        "INSERT INTO deployments
            (tenant_id, version, base_version, config_sha256, message, created_at, created_by, warnings)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(tenant.as_str())
    .bind(latest_version)
    .bind(active_version)
    .bind(config.as_hex())
    .bind(message.as_deref())
    .bind(created_at.to_sql_text())
    .bind(&created_by_json)
    .bind(&warnings_json)
    .execute(&mut tx)
    .await
    .db(OP)?;

        if !secret_refs.is_empty() {
            let sql = format!(
                "SELECT name, MAX(version) FROM secret_versions
             WHERE tenant_id = ? AND deleted_at IS NULL AND name IN ({})
             GROUP BY name",
                placeholders(secret_refs.len())
            );
            let mut query =
                mttx_sql::query_as::<(String, Option<i64>)>(sql.as_str()).bind(tenant.as_str());
            for reference in &secret_refs {
                query = query.bind(reference.name.as_str());
            }
            let latest_versions: std::collections::BTreeMap<String, Option<i64>> =
                query.fetch_all(&mut tx).await.db(OP)?.into_iter().collect();
            let mut missing_secrets = Vec::new();
            let mut stale_secrets = Vec::new();
            for reference in &secret_refs {
                match latest_versions
                    .get(reference.name.as_str())
                    .copied()
                    .flatten()
                {
                    None => missing_secrets.push(reference.clone()),
                    Some(latest) if latest != i64::from(reference.version) => {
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
                    .bind(tenant.as_str())
                    .bind(latest_version)
                    .bind(reference.name.as_str())
                    .bind(i64::from(reference.version));
            }
            query.execute(&mut tx).await.db(OP)?;
        }

        if !file_hashes.is_empty() {
            let sql = format!(
                "INSERT INTO deployment_files (tenant_id, version, sha256)
             SELECT tenant_id, ?, sha256
             FROM files
             WHERE tenant_id = ? AND sha256 IN ({})",
                placeholders(file_hashes.len())
            );
            let mut query = mttx_sql::query(sql.as_str())
                .bind(latest_version)
                .bind(tenant.as_str());
            for hash in &file_hashes {
                query = query.bind(hash.as_hex());
            }
            let inserted = query.execute(&mut tx).await.db(OP)?;
            if inserted.rows_affected() < file_hashes.len() as u64 {
                let copied: Vec<(String,)> = mttx_sql::query_as(
                    "SELECT sha256 FROM deployment_files WHERE tenant_id = ? AND version = ?",
                )
                .bind(tenant.as_str())
                .bind(latest_version)
                .fetch_all(&mut tx)
                .await
                .db(OP)?;
                let copied: BTreeSet<&str> = copied.iter().map(|(sha,)| sha.as_str()).collect();
                let missing: Vec<Sha256> = file_hashes
                    .iter()
                    .filter(|sha| !copied.contains(sha.as_hex()))
                    .cloned()
                    .collect();
                drop(tx);
                return Ok(DeploymentCreate::MissingFiles(missing));
            }
        }

        tx.commit().await.db(OP)?;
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
    }

    pub async fn deployment_list(
        &self,
        tenant: &TenantId,
        page: Page,
    ) -> Result<DeploymentPage, Error> {
        const OP: &str = "list deployments";
        let limit = page.limit.clamp(1, 100) as i64;
        let fetch_limit = limit + 1;
        let active_row: Option<(Option<i64>,)> =
            mttx_sql::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };

        let rows: Vec<DeploymentRow> = match page.cursor {
            Some(cursor) => mttx_sql::query_as(format!(
                "SELECT {DEPLOYMENT_COLUMNS} FROM deployments
                 WHERE tenant_id = ? AND version < ?
                 ORDER BY version DESC
                 LIMIT ?"
            ))
            .bind(tenant.as_str())
            .bind(i64::from(cursor.get()))
            .bind(fetch_limit)
            .fetch_all(&self.pool)
            .await
            .db(OP)?,
            None => mttx_sql::query_as(format!(
                "SELECT {DEPLOYMENT_COLUMNS} FROM deployments
                 WHERE tenant_id = ?
                 ORDER BY version DESC
                 LIMIT ?"
            ))
            .bind(tenant.as_str())
            .bind(fetch_limit)
            .fetch_all(&self.pool)
            .await
            .db(OP)?,
        };

        let mut page_rows = Vec::new();
        let mut has_more = false;
        for (index, row) in rows.into_iter().enumerate() {
            if index == limit as usize {
                has_more = true;
                break;
            }
            page_rows.push(row);
        }
        let versions: Vec<i64> = page_rows.iter().map(|row| row.0).collect();
        let mut activations = activations_of(&self.pool, tenant, &versions, OP).await?;
        let mut items = Vec::new();
        for row in page_rows {
            let logged = activations.remove(&row.0).unwrap_or_default();
            items.push(deployment_from_row(row, active, logged, OP)?);
        }
        let next_cursor = if has_more {
            items.last().map(|deployment| deployment.version)
        } else {
            None
        };
        Ok(DeploymentPage {
            items,
            active,
            next_cursor,
        })
    }

    pub async fn deployment_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<DeploymentDetail>, Error> {
        const OP: &str = "get deployment";
        let active_row: Option<(Option<i64>,)> =
            mttx_sql::query_as("SELECT active_version FROM tenants WHERE id = ?")
                .bind(tenant.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        let active = match active_row {
            Some((active_version,)) => opt_version(active_version, OP)?,
            None => None,
        };
        let sql = format!(
            "SELECT {DEPLOYMENT_COLUMNS} FROM deployments WHERE tenant_id = ? AND version = ?"
        );
        let row: Option<DeploymentRow> = mttx_sql::query_as(sql.as_str())
            .bind(tenant.as_str())
            .bind(i64::from(version.get()))
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let mut logged =
            activations_of(&self.pool, tenant, &[i64::from(version.get())], OP).await?;
        let deployment = deployment_from_row(
            row,
            active,
            logged.remove(&i64::from(version.get())).unwrap_or_default(),
            OP,
        )?;

        let secret_rows: Vec<(String, i64)> = mttx_sql::query_as(
            "SELECT name, version FROM deployment_secret_refs
         WHERE tenant_id = ? AND deployment = ? ORDER BY name",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let secrets = secret_rows
            .into_iter()
            .map(|(name, version)| {
                let name = decode_secret_name(&name, OP)?;
                let version = u32::try_from(version)
                    .map_err(|_| data_error(OP, format!("invalid secret version {version}")))?;
                SecretRef::new(name, version).map_err(|error| data_error(OP, error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let file_rows: Vec<(String, i64)> = mttx_sql::query_as(
            "SELECT df.sha256, f.size
         FROM deployment_files df
         JOIN files f ON f.tenant_id = df.tenant_id AND f.sha256 = df.sha256
         WHERE df.tenant_id = ? AND df.version = ?
         ORDER BY df.sha256",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_all(&self.pool)
        .await
        .db(OP)?;
        let files = file_rows
            .into_iter()
            .map(|(sha256, size)| {
                Ok(FileInfo {
                    sha256: decode_sha256(&sha256, OP)?,
                    size: decode_size(size, OP)?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;

        Ok(Some(DeploymentDetail {
            deployment,
            secrets,
            files,
        }))
    }

    /// The config content hash for a deployment, if it exists.
    pub async fn deployment_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        const OP: &str = "get deployment config";
        let config: Option<String> = mttx_sql::query_scalar(
            "SELECT config_sha256 FROM deployments WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match config {
            Some(config) => Ok(Some(decode_sha256(&config, OP)?)),
            None => Ok(None),
        }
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
        const OP: &str = "approve deployment";
        let now_text = self.clock.now().to_sql_text();
        let actor_json = serde_json::to_string(approved_by).db(OP)?;
        let version_value = i64::from(version.get());
        let ActivationPlan {
            force,
            grants,
            domain,
        } = plan;
        let mut tx = begin_tx(&self.pool, OP).await?;

        let sql = format!(
            "SELECT {DEPLOYMENT_COLUMNS} FROM deployments WHERE tenant_id = ? AND version = ?"
        );
        let row: Option<DeploymentRow> = mttx_sql::query_as(sql.as_str())
            .bind(tenant.as_str())
            .bind(version_value)
            .fetch_optional(&mut tx)
            .await
            .db(OP)?;
        let Some(row) = row else {
            drop(tx);
            return Ok(DeploymentApprove::NotFound);
        };
        let (active_row,): (Option<i64>,) = match mttx_sql::query_as(
            "SELECT active_version FROM tenants WHERE id = ? AND deleted_at IS NULL",
        )
        .bind(tenant.as_str())
        .fetch_optional(&mut tx)
        .await
        .db(OP)?
        {
            Some(active) => active,
            None => {
                drop(tx);
                return Ok(DeploymentApprove::NotFound);
            }
        };
        if active_row == Some(version_value) {
            drop(tx);
            return Ok(DeploymentApprove::AlreadyActive);
        }

        let (previous_activations,): (i64,) = mttx_sql::query_as(
            "SELECT COUNT(*) FROM deployment_activations WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(version_value)
        .fetch_one(&mut tx)
        .await
        .db(OP)?;
        let base_version = row.1;
        let mut warnings = decode_warnings(row.5.clone(), OP)?;
        if previous_activations == 0 && base_version != active_row {
            warnings.push(stale_base_warning(
                opt_version(base_version, OP)?,
                opt_version(active_row, OP)?,
            ));
        }
        if !warnings.is_empty() && !force {
            drop(tx);
            return Ok(DeploymentApprove::Warnings(warnings));
        }

        if let Some(domain) = domain.as_deref() {
            let taken: Option<(String,)> =
                mttx_sql::query_as("SELECT id FROM tenants WHERE domain = ? AND id <> ?")
                    .bind(domain)
                    .bind(tenant.as_str())
                    .fetch_optional(&mut tx)
                    .await
                    .db(OP)?;
            if taken.is_some() {
                drop(tx);
                return Ok(DeploymentApprove::DomainTaken);
            }
        }

        let moved = mttx_sql::query(
            "UPDATE tenants SET active_version = ?, domain = ?
         WHERE id = ? AND deleted_at IS NULL
           AND ((active_version IS NULL AND ? IS NULL) OR active_version = ?)",
        )
        .bind(version_value)
        .bind(domain.as_deref())
        .bind(tenant.as_str())
        .bind(active_row)
        .bind(active_row)
        .execute(&mut tx)
        .await
        .db(OP)?;
        if moved.rows_affected() == 0 {
            drop(tx);
            return Ok(DeploymentApprove::Conflict);
        }

        replace_grant_rows(&mut tx, tenant, &grants, OP).await?;
        append_activation(&mut tx, tenant, version_value, &actor_json, &now_text, OP).await?;
        wake_devices_for_new_version(&mut tx, tenant, &now_text, OP).await?;
        tx.commit().await.db(OP)?;

        match self.deployment_get(tenant, version).await? {
            Some(detail) => Ok(DeploymentApprove::Approved(detail.deployment)),
            None => Ok(DeploymentApprove::NotFound),
        }
    }

    /// Look up the stable policy identity assigned to a configuration source.
    pub async fn policy_mapping_get(
        &self,
        tenant: &TenantId,
        source_key: &str,
    ) -> Result<Option<(PolicyId, String)>, Error> {
        const OP: &str = "get Android policy mapping";
        let row: Option<(String, String)> = mttx_sql::query_as(
        "SELECT policy_id, revision FROM android_policies WHERE tenant_id = ? AND source_key = ?",
    )
    .bind(tenant.as_str())
    .bind(source_key)
    .fetch_optional(&self.pool)
    .await
    .db(OP)?;
        match row {
            Some((policy_id, revision)) => Ok(Some((decode_policy_id(&policy_id, OP)?, revision))),
            None => Ok(None),
        }
    }

    /// Load declarations by reference.
    pub async fn declarations_get(
        &self,
        tenant: &TenantId,
        refs: &[DeclarationRef],
    ) -> Result<Vec<Declaration>, Error> {
        const OP: &str = "get Android declarations";
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT declaration_id, token, content FROM android_declarations
         WHERE tenant_id = ? AND (declaration_id, token) IN ({})",
            row_placeholders(refs.len(), 2)
        );
        let mut query =
            mttx_sql::query_as::<(String, String, String)>(sql.as_str()).bind(tenant.as_str());
        for reference in refs {
            query = query
                .bind(reference.id.as_str())
                .bind(reference.token.as_hex());
        }
        let rows = query.fetch_all(&self.pool).await.db(OP)?;
        let contents: std::collections::BTreeMap<(&str, &str), &str> = rows
            .iter()
            .map(|(id, token, content)| ((id.as_str(), token.as_str()), content.as_str()))
            .collect();
        let mut declarations = Vec::with_capacity(refs.len());
        for reference in refs {
            if let Some(content) = contents.get(&(reference.id.as_str(), reference.token.as_hex()))
            {
                declarations.push(serde_json::from_str(content).db(OP)?);
            }
        }
        Ok(declarations)
    }

    /// Load a manifest by token.
    pub async fn manifest_get(
        &self,
        tenant: &TenantId,
        token: &Sha256,
    ) -> Result<Option<Manifest>, Error> {
        const OP: &str = "get Android manifest";
        let content: Option<String> = mttx_sql::query_scalar(
            "SELECT manifest FROM android_manifests WHERE tenant_id = ? AND token = ?",
        )
        .bind(tenant.as_str())
        .bind(token.as_hex())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        match content {
            Some(content) => Ok(Some(serde_json::from_str(content.as_str()).db(OP)?)),
            None => Ok(None),
        }
    }

    /// The Android manifest token of a deployment, if it has Android policies.
    pub async fn deployment_manifest_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        const OP: &str = "get deployment Android manifest";
        let token: Option<String> = mttx_sql::query_scalar(
            "SELECT manifest_token FROM deployment_android WHERE tenant_id = ? AND version = ?",
        )
        .bind(tenant.as_str())
        .bind(i64::from(version.get()))
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        token.map(|value| decode_sha256(&value, OP)).transpose()
    }
}
