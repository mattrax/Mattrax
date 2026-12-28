use super::*;
use mttx_authz::{Grant, Granted, SecretsRead, SecretsWrite};
use mttx_domain::audit::{AuditData, Outcome};

/// One secret's name, latest live version, latest version, first and last
/// version times, and the deletion time when nothing is live.
type SecretListRow = (
    SecretName,
    Option<SecretVersion>,
    SecretVersion,
    Timestamp,
    Timestamp,
    Option<Timestamp>,
);

impl Depot {
    /// Append a new immutable version to a secret, numbering from 1 per name.
    /// Version numbers are never reused, because version rows are never removed.
    /// The grant's identity is the version's author. The version and its
    /// `secret.version_created` event commit together.
    pub async fn secret_create(
        &self,
        grant: &Grant<SecretsWrite>,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<SecretVersionInfo, Error> {
        op("create secret", async {
            let now = self.clock.now();
            let tenant = grant.tenant();
            let created_by = grant.principal().actor().clone();
            let envelope_bytes = serde_json::to_vec(envelope)?;
            let mut tx = begin_tx(&self.pool).await?;
            mttx_sql::query(format!(
                "SELECT id FROM tenants WHERE id = ?{}",
                self.pool.dialect().lock()
            ))
            .bind(tenant)
            .fetch_optional::<(String,)>(&mut tx)
            .await?;
            let (version,): (SecretVersion,) = mttx_sql::query(
                "SELECT COALESCE(MAX(version), 0) + 1 FROM secret_versions
         WHERE tenant_id = ? AND name = ?",
            )
            .bind(tenant)
            .bind(name)
            .fetch_one(&mut tx)
            .await?;
            mttx_sql::query(
                "INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, created_by, deleted_at)
         VALUES (?, ?, ?, ?, ?, ?, NULL)",
            )
            .bind(tenant)
            .bind(name)
            .bind(version)
            .bind(envelope_bytes)
            .bind(now)
            .bind(Json(&created_by))
            .execute(&mut tx)
            .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::SecretVersionCreated {
                    name: name.clone(),
                    version,
                },
            )
            .await?;
            tx.commit().await?;
            Ok(SecretVersionInfo {
                name: name.clone(),
                version,
                created_at: now,
                created_by,
            })
        })
        .await
    }

    /// List secrets, newest version metadata per name. Deleted secrets are
    /// hidden unless `include_deleted` is set.
    pub async fn secret_list(
        &self,
        grant: &Grant<SecretsRead>,
        include_deleted: bool,
    ) -> Result<Vec<SecretInfo>, Error> {
        op("list secrets", async {
            let having = if include_deleted {
                ""
            } else {
                "HAVING MAX(CASE WHEN deleted_at IS NULL THEN version END) IS NOT NULL"
            };
            let sql = format!(
                "SELECT name,
                MAX(CASE WHEN deleted_at IS NULL THEN version END),
                MAX(version), MIN(created_at), MAX(created_at), MAX(deleted_at)
         FROM secret_versions WHERE tenant_id = ?
         GROUP BY name {having} ORDER BY name"
            );
            let rows: Vec<SecretListRow> = mttx_sql::query(sql.as_str())
                .bind(grant.tenant())
                .fetch_all(&self.pool)
                .await?;
            Ok(rows
                .into_iter()
                .map(
                    |(name, live_latest, any_latest, created_at, updated_at, deleted_at)| {
                        SecretInfo {
                            name,
                            latest_version: live_latest.unwrap_or(any_latest),
                            created_at,
                            updated_at,
                            deleted_at: if live_latest.is_some() {
                                None
                            } else {
                                deleted_at
                            },
                        }
                    },
                )
                .collect())
        })
        .await
    }

    /// Soft-delete a secret. Versions still referenced by a deployment keep
    /// their envelope; the others are cleared. A delete that changes nothing
    /// returns `false` and records no event; otherwise the `secret.deleted`
    /// event commits with the delete.
    pub async fn secret_delete(
        &self,
        grant: &Grant<SecretsWrite>,
        name: &SecretName,
    ) -> Result<bool, Error> {
        op("delete secret", async {
            let now = self.clock.now();
            let tenant = grant.tenant();
            let mut tx = begin_tx(&self.pool).await?;
            let result = mttx_sql::query(
                "UPDATE secret_versions SET deleted_at = ?
         WHERE tenant_id = ? AND name = ? AND deleted_at IS NULL",
            )
            .bind(now)
            .bind(tenant)
            .bind(name)
            .execute(&mut tx)
            .await?;
            if result.rows_affected() == 0 {
                return Ok(false);
            }
            mttx_sql::query(
                "UPDATE secret_versions SET envelope = NULL
         WHERE tenant_id = ? AND name = ? AND deleted_at IS NOT NULL AND envelope IS NOT NULL
           AND NOT EXISTS (
             SELECT 1 FROM deployment_secret_refs r
             WHERE r.tenant_id = secret_versions.tenant_id
               AND r.name = secret_versions.name
               AND r.version = secret_versions.version
           )",
            )
            .bind(tenant)
            .bind(name)
            .execute(&mut tx)
            .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::SecretDeleted { name: name.clone() },
            )
            .await?;
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    /// One secret with each of its versions, oldest first, and the deployments
    /// that reference each version. `None` when the name was never created.
    /// The result is metadata only, so reading it records no event.
    pub async fn secret_detail(
        &self,
        grant: &Grant<SecretsRead>,
        name: &SecretName,
    ) -> Result<Option<SecretDetail>, Error> {
        op("get secret", async {
            let tenant = grant.tenant();
            let Some(secret) = self
                .secret_list(grant, true)
                .await?
                .into_iter()
                .find(|secret| &secret.name == name)
            else {
                return Ok(None);
            };
            let rows: Vec<(SecretVersion, Timestamp, Json<Actor>, Option<Timestamp>)> =
                mttx_sql::query(
                    "SELECT version, created_at, created_by, deleted_at FROM secret_versions
         WHERE tenant_id = ? AND name = ?
         ORDER BY version",
                )
                .bind(tenant)
                .bind(name)
                .fetch_all(&self.pool)
                .await?;
            let references: Vec<(SecretVersion, DeploymentId)> = mttx_sql::query(
                "SELECT r.version, r.deployment_id FROM deployment_secret_refs r
         JOIN deployments d ON d.tenant_id = r.tenant_id AND d.id = r.deployment_id
         WHERE r.tenant_id = ? AND r.name = ? AND d.committed_at IS NOT NULL
         ORDER BY r.version, r.deployment_id",
            )
            .bind(tenant)
            .bind(name)
            .fetch_all(&self.pool)
            .await?;
            let mut versions = Vec::with_capacity(rows.len());
            for (version, created_at, Json(created_by), deleted_at) in rows {
                let mut deployments = Vec::new();
                for (_, deployment) in references
                    .iter()
                    .filter(|(referenced, _)| *referenced == version)
                {
                    deployments.push(deployment.clone());
                }
                versions.push(SecretVersionDetail {
                    version,
                    created_at,
                    created_by,
                    deleted_at,
                    deployments,
                });
            }
            Ok(Some(SecretDetail { secret, versions }))
        })
        .await
    }

    /// The stored envelope for an exact secret version. `None` when the
    /// version does not exist or its envelope was cleared after deletion.
    /// The envelope is encrypted, and no API returns it, so reading it records no event.
    pub async fn secret_version_get(
        &self,
        grant: &Grant<SecretsRead>,
        name: &SecretName,
        version: u32,
    ) -> Result<Option<Envelope>, Error> {
        op("get secret version", async {
            let envelope: Option<(Option<Vec<u8>>,)> = mttx_sql::query(
                "SELECT envelope FROM secret_versions
         WHERE tenant_id = ? AND name = ? AND version = ?",
            )
            .bind(grant.tenant())
            .bind(name)
            .bind(i64::from(version))
            .fetch_optional(&self.pool)
            .await?;
            match envelope.and_then(|(bytes,)| bytes) {
                Some(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
                None => Ok(None),
            }
        })
        .await
    }

    /// The envelopes a deployment references, for building the configuration delivered to its
    /// devices. Devices have no grant for secrets, so this stays keyed by tenant.
    pub async fn deployment_secrets(
        &self,
        tenant: &TenantId,
        deployment: &DeploymentId,
    ) -> Result<Vec<(SecretRef, Envelope)>, Error> {
        op("list deployment secrets", async {
            let rows: Vec<(SecretName, SecretVersion, Vec<u8>)> = mttx_sql::query(
                "SELECT r.name, r.version, sv.envelope
         FROM deployment_secret_refs r
         JOIN secret_versions sv
           ON sv.tenant_id = r.tenant_id AND sv.name = r.name AND sv.version = r.version
         WHERE r.tenant_id = ? AND r.deployment_id = ?
         ORDER BY r.name",
            )
            .bind(tenant)
            .bind(deployment)
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter()
                .map(|(name, version, envelope)| {
                    Ok((
                        SecretRef::new(name, version),
                        serde_json::from_slice(&envelope)?,
                    ))
                })
                .collect()
        })
        .await
    }
}
