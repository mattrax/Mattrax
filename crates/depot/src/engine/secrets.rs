use super::*;

impl Depot {
    /// Append a new immutable version to a secret, numbering from 1 per name.
    pub async fn secret_create(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
        created_by: &Actor,
    ) -> Result<SecretVersionInfo, Error> {
        backend_secret_create(
            &self.pool,
            self.clock.as_ref(),
            tenant,
            name,
            envelope,
            created_by,
        )
        .await
    }

    /// List secrets, newest version metadata per name. Deleted secrets are
    /// hidden unless `include_deleted` is set.
    pub async fn secret_list(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<Vec<SecretInfo>, Error> {
        op("list secrets", async {
            let rows: Vec<(String, i64, String, Option<String>)> = mttx_sql::query_as(
                "SELECT name, version, created_at, deleted_at
         FROM secret_versions WHERE tenant_id = ?
         ORDER BY name, version",
            )
            .bind(tenant.as_str())
            .fetch_all(&self.pool)
            .await?;

            struct Group {
                name: String,
                live_latest: Option<u32>,
                any_latest: u32,
                created_at: Timestamp,
                updated_at: Timestamp,
                deleted_at: Option<Timestamp>,
            }
            let mut out: Vec<SecretInfo> = Vec::new();
            let mut group: Option<Group> = None;
            let flush = |out: &mut Vec<SecretInfo>, group: Group| -> Result<(), Error> {
                if include_deleted || group.live_latest.is_some() {
                    let latest_version = group.live_latest.unwrap_or(group.any_latest);
                    out.push(SecretInfo {
                        name: decode_secret_name(&group.name)?,
                        latest_version,
                        created_at: group.created_at,
                        updated_at: group.updated_at,
                        deleted_at: if group.live_latest.is_some() {
                            None
                        } else {
                            group.deleted_at
                        },
                    });
                }
                Ok(())
            };
            for (raw_name, version, created_at, deleted) in rows {
                if group.as_ref().is_none_or(|g| g.name != raw_name) {
                    if let Some(finished) = group.take() {
                        flush(&mut out, finished)?;
                    }
                    group = Some(Group {
                        name: raw_name,
                        live_latest: None,
                        any_latest: 0,
                        created_at: Timestamp::UNIX_EPOCH,
                        updated_at: Timestamp::UNIX_EPOCH,
                        deleted_at: None,
                    });
                }
                let version = u32::try_from(version)
                    .map_err(|_| Error::data(format!("invalid secret version {version}")))?;
                let created_at = decode_ts(&created_at)?;
                let deleted = opt_ts(deleted)?;
                let group = group.as_mut().expect("group is set");
                if group.any_latest == 0 {
                    group.created_at = created_at;
                }
                group.any_latest = group.any_latest.max(version);
                group.updated_at = created_at;
                if deleted.is_none() {
                    group.live_latest = Some(group.live_latest.map_or(version, |v| v.max(version)));
                } else if group.live_latest.is_none() {
                    group.deleted_at = deleted.or(group.deleted_at);
                }
            }
            if let Some(finished) = group.take() {
                flush(&mut out, finished)?;
            }
            Ok(out)
        })
        .await
    }

    /// Soft-delete a secret. Versions still referenced by a deployment are kept.
    pub async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error> {
        op("delete secret", async {
            let now = self.clock.now().to_sql_text();
            let mut tx = begin_tx(&self.pool).await?;
            let result = mttx_sql::query(
                "UPDATE secret_versions SET deleted_at = ?
         WHERE tenant_id = ? AND name = ? AND deleted_at IS NULL",
            )
            .bind(&now)
            .bind(tenant.as_str())
            .bind(name.as_str())
            .execute(&mut tx)
            .await?;
            if result.rows_affected() == 0 {
                return Ok(false);
            }
            mttx_sql::query(
                "DELETE FROM secret_versions
         WHERE tenant_id = ? AND name = ? AND deleted_at IS NOT NULL
           AND NOT EXISTS (
             SELECT 1 FROM deployment_secret_refs r
             WHERE r.tenant_id = secret_versions.tenant_id
               AND r.name = secret_versions.name
               AND r.version = secret_versions.version
           )",
            )
            .bind(tenant.as_str())
            .bind(name.as_str())
            .execute(&mut tx)
            .await?;
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    /// One secret with each of its versions, oldest first, and the deployments
    /// that reference each version. `None` when the name was never created.
    pub async fn secret_detail(
        &self,
        tenant: &TenantId,
        name: &SecretName,
    ) -> Result<Option<SecretDetail>, Error> {
        op("get secret", async {
            let Some(secret) = self
                .secret_list(tenant, true)
                .await?
                .into_iter()
                .find(|secret| &secret.name == name)
            else {
                return Ok(None);
            };
            let rows: Vec<(i64, String, String, Option<String>)> = mttx_sql::query_as(
                "SELECT version, created_at, created_by, deleted_at FROM secret_versions
         WHERE tenant_id = ? AND name = ?
         ORDER BY version",
            )
            .bind(tenant.as_str())
            .bind(name.as_str())
            .fetch_all(&self.pool)
            .await?;
            let references: Vec<(i64, i64)> = mttx_sql::query_as(
                "SELECT version, deployment FROM deployment_secret_refs
         WHERE tenant_id = ? AND name = ?
         ORDER BY version, deployment",
            )
            .bind(tenant.as_str())
            .bind(name.as_str())
            .fetch_all(&self.pool)
            .await?;
            let mut versions = Vec::with_capacity(rows.len());
            for (version, created_at, created_by, deleted_at) in rows {
                let number = u32::try_from(version)
                    .map_err(|_| Error::data(format!("invalid secret version {version}")))?;
                let mut deployments = Vec::new();
                for (_, deployment) in references
                    .iter()
                    .filter(|(referenced, _)| *referenced == version)
                {
                    let deployment = u32::try_from(*deployment).map_err(|_| {
                        Error::data(format!("invalid deployment version {deployment}"))
                    })?;
                    deployments.push(
                        DeploymentVersion::new(deployment)
                            .map_err(|error| Error::data(error.to_string()))?,
                    );
                }
                versions.push(SecretVersionDetail {
                    version: number,
                    created_at: decode_ts(&created_at)?,
                    created_by: decode_actor(&created_by)?,
                    deleted_at: opt_ts(deleted_at)?,
                    deployments,
                });
            }
            Ok(Some(SecretDetail { secret, versions }))
        })
        .await
    }

    /// The stored envelope for an exact secret version, including soft-deleted
    /// secrets whose version is still kept.
    pub async fn secret_version_get(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        version: u32,
    ) -> Result<Option<Envelope>, Error> {
        op("get secret version", async {
            let envelope: Option<(Vec<u8>,)> = mttx_sql::query_as(
                "SELECT envelope FROM secret_versions
         WHERE tenant_id = ? AND name = ? AND version = ?",
            )
            .bind(tenant.as_str())
            .bind(name.as_str())
            .bind(i64::from(version))
            .fetch_optional(&self.pool)
            .await?;
            match envelope {
                Some((bytes,)) => Ok(Some(serde_json::from_slice(&bytes)?)),
                None => Ok(None),
            }
        })
        .await
    }

    pub async fn deployment_secrets(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Vec<(SecretRef, Envelope)>, Error> {
        op("list deployment secrets", async {
            let rows: Vec<(String, i64, Vec<u8>)> = mttx_sql::query_as(
                "SELECT r.name, r.version, sv.envelope
         FROM deployment_secret_refs r
         JOIN secret_versions sv
           ON sv.tenant_id = r.tenant_id AND sv.name = r.name AND sv.version = r.version
         WHERE r.tenant_id = ? AND r.deployment = ?
         ORDER BY r.name",
            )
            .bind(tenant.as_str())
            .bind(i64::from(version.get()))
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter()
                .map(|(name, version, envelope)| {
                    let name = decode_secret_name(&name)?;
                    let version = u32::try_from(version)
                        .map_err(|_| Error::data(format!("invalid secret version {version}")))?;
                    let reference = SecretRef::new(name, version)
                        .map_err(|error| Error::data(error.to_string()))?;
                    Ok((reference, serde_json::from_slice(&envelope)?))
                })
                .collect()
        })
        .await
    }
}

pub(super) async fn backend_secret_create(
    pool: &Pool,
    clock: &dyn Clock,
    tenant: &TenantId,
    name: &SecretName,
    envelope: &Envelope,
    created_by: &Actor,
) -> Result<SecretVersionInfo, Error> {
    op("create secret", async {
    let now = clock.now();
    let envelope_bytes = serde_json::to_vec(envelope)?;
    let created_by_json = serde_json::to_string(created_by)?;
    let dialect = pool.dialect();
    let bump = match dialect {
        Dialect::Sqlite => {
            "INSERT INTO secret_names (tenant_id, name, last_version) VALUES (?, ?, 1)
             ON CONFLICT (tenant_id, name) DO UPDATE SET last_version = secret_names.last_version + 1"
        }
        Dialect::Mysql => {
            "INSERT INTO secret_names (tenant_id, name, last_version) VALUES (?, ?, 1)
             ON DUPLICATE KEY UPDATE last_version = last_version + 1"
        }
    };
    let mut tx = pool.begin().await?;
    mttx_sql::query(format!(
        "SELECT id FROM tenants WHERE id = ?{}",
        dialect.lock()
    ))
    .bind(tenant.as_str())
    .fetch_optional(&mut tx)
    .await
    ?;
    mttx_sql::query(bump)
        .bind(tenant.as_str())
        .bind(name.as_str())
        .execute(&mut tx)
        .await
        ?;
    let version: i64 = mttx_sql::query_scalar(
        "SELECT last_version FROM secret_names WHERE tenant_id = ? AND name = ?",
    )
    .bind(tenant.as_str())
    .bind(name.as_str())
    .fetch_one(&mut tx)
    .await
    ?;
    let version_u32 = u32::try_from(version)
        .map_err(|_| Error::data(format!("invalid secret version {version}")))?;
    mttx_sql::query(
        "INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, created_by, deleted_at)
         VALUES (?, ?, ?, ?, ?, ?, NULL)",
    )
    .bind(tenant.as_str())
    .bind(name.as_str())
    .bind(version)
    .bind(envelope_bytes)
    .bind(now.to_sql_text())
    .bind(&created_by_json)
    .execute(&mut tx)
    .await
    ?;
    tx.commit().await?;
    Ok(SecretVersionInfo {
        name: name.clone(),
        version: version_u32,
        created_at: now,
        created_by: created_by.clone(),
    })
}).await
}
