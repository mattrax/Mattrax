use super::*;

sql_row! {
    struct TenantRow {
        id: TenantId,
        name: String,
        created_at: Timestamp,
        active_version: Option<DeploymentVersion>,
        deleted_at: Option<Timestamp>,
        domain: Option<String>,
        purge_started_at: Option<Timestamp>,
    }
}

impl From<TenantRow> for Tenant {
    fn from(row: TenantRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            domain: row.domain,
            created_at: row.created_at,
            active_deployment: row.active_version,
            restore_by: row.deleted_at.map(|deleted_at| deleted_at.add_days(30)),
            deleted_at: row.deleted_at,
        }
    }
}

pub(super) async fn tenant_creator_of<E>(executor: E, id: &TenantId) -> Result<Option<Actor>, Error>
where
    E: mttx_sql::Executor,
{
    let row: Option<(Json<Actor>,)> =
        mttx_sql::query("SELECT created_by FROM tenants WHERE id = ?")
            .bind(id)
            .fetch_optional(executor)
            .await?;
    Ok(row.map(|(Json(actor),)| actor))
}

impl Depot {
    /// Create a tenant with its genesis deployment, activated, and its access
    /// index in one transaction. Returns `Exists` when the ID is already taken.
    pub async fn tenant_create(
        &self,
        tenant: NewTenant,
        genesis: NewDeployment,
        created_by: &Actor,
        grants: &[[u8; 32]],
    ) -> Result<TenantCreate, Error> {
        op("create tenant", async {
            let NewTenant {
                id,
                name,
                created_at,
            } = tenant;
            let NewDeployment {
                config,
                message,
                secrets,
                files,
                warnings,
                android_manifest,
                apple_bundle,
                policies,
            } = genesis;
            if !secrets.is_empty() || !files.is_empty() {
                return Err(Error::data("a genesis deployment has no secrets or files"));
            }

            let mut tx = begin_tx(&self.pool).await?;
            if let Some(existing) = tenant_creator_of(&mut tx, &id).await? {
                return Ok(TenantCreate::Exists {
                    created_by: existing,
                });
            }
            let inserted = mttx_sql::query(
                "INSERT INTO tenants
            (id, name, domain, created_by, latest_version, active_version,
             created_at, deleted_at, purge_started_at)
         VALUES (?, ?, NULL, ?, 1, 1, ?, NULL, NULL)",
            )
            .bind(&id)
            .bind(&name)
            .bind(Json(created_by))
            .bind(created_at)
            .execute(&mut tx)
            .await;
            if inserted.is_err() {
                drop(tx);
                if let Some(existing) = tenant_creator_of(&self.pool, &id).await? {
                    return Ok(TenantCreate::Exists {
                        created_by: existing,
                    });
                }
                inserted?;
                return Err(Error::data("tenant insert failed"));
            }

            mttx_sql::query(
                "INSERT INTO deployments
            (tenant_id, version, base_version, config_sha256, message, created_at, created_by, warnings,
             android_manifest, apple_bundle)
         VALUES (?, 1, NULL, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(config)
            .bind(message.as_deref())
            .bind(created_at)
            .bind(Json(created_by))
            .bind(Json(warnings))
            .bind(android_manifest)
            .bind(apple_bundle)
            .execute(&mut tx)
            .await?;
            write_policy_mappings(&mut tx, &id, &policies).await?;
            append_activation(&mut tx, &id, DeploymentVersion::new(1)?, created_by, created_at)
                .await?;
            replace_grant_rows(&mut tx, &id, grants).await?;
            tx.commit().await?;

            Ok(TenantCreate::Created(Tenant {
                id,
                name,
                domain: None,
                created_at,
                active_deployment: Some(DeploymentVersion::new(1)?),
                deleted_at: None,
                restore_by: None,
            }))
        })
        .await
    }

    /// Every active tenant, for background PKI and maintenance workers.
    pub async fn tenant_list_active(&self) -> Result<Vec<Tenant>, Error> {
        op("list active tenants", async {
            let rows = mttx_sql::query(format!(
                "SELECT {} FROM tenants WHERE deleted_at IS NULL ORDER BY created_at, id",
                TenantRow::COLUMNS
            ))
            .fetch_all::<TenantRow>(&self.pool)
            .await?;
            Ok(rows.into_iter().map(Tenant::from).collect())
        })
        .await
    }

    /// Active tenant by id. A soft-deleted tenant returns `None`.
    pub async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        op("get tenant", async {
            let row = mttx_sql::query(format!(
                "SELECT {} FROM tenants WHERE id = ? AND deleted_at IS NULL",
                TenantRow::COLUMNS
            ))
            .bind(id)
            .fetch_optional::<TenantRow>(&self.pool)
            .await?;
            Ok(row.map(Tenant::from))
        })
        .await
    }

    /// Any tenant by id, including soft-deleted ones that purge hasn't removed.
    pub async fn tenant_get_any(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        op("get tenant", async {
            let row = mttx_sql::query(format!(
                "SELECT {} FROM tenants WHERE id = ?",
                TenantRow::COLUMNS
            ))
            .bind(id)
            .fetch_optional::<TenantRow>(&self.pool)
            .await?;
            Ok(row.map(Tenant::from))
        })
        .await
    }

    /// Who created a tenant, including soft-deleted ones.
    pub async fn tenant_created_by(&self, id: &TenantId) -> Result<Option<Actor>, Error> {
        tenant_creator_of(&self.pool, id).await
    }

    /// The device allowance Cloud Services last answered for a tenant, as JSON. `None`
    /// until Cloud Services answers, or for a tenant that doesn't exist.
    pub async fn tenant_services_allowance(&self, id: &TenantId) -> Result<Option<String>, Error> {
        op("get tenant services allowance", async {
            let row: Option<(Option<String>,)> =
                mttx_sql::query("SELECT services_allowance FROM tenants WHERE id = ?")
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await?;
            Ok(row.and_then(|(allowance,)| allowance))
        })
        .await
    }

    /// Replaces a tenant's Cloud Services allowance. Returns false if the tenant doesn't exist.
    pub async fn tenant_services_allowance_set(
        &self,
        id: &TenantId,
        allowance: &str,
    ) -> Result<bool, Error> {
        op("set tenant services allowance", async {
            let result = mttx_sql::query("UPDATE tenants SET services_allowance = ? WHERE id = ?")
                .bind(allowance)
                .bind(id)
                .execute(&self.pool)
                .await?;
            Ok(result.rows_affected() > 0)
        })
        .await
    }

    /// Soft-delete a tenant. Its grants are kept until purge.
    pub async fn tenant_delete(&self, id: &TenantId) -> Result<TenantDelete, Error> {
        op("delete tenant", async {
            let now = self.clock.now();
            let mut tx = begin_tx(&self.pool).await?;
            let row = mttx_sql::query(format!(
                "SELECT {} FROM tenants WHERE id = ?{}",
                TenantRow::COLUMNS,
                self.pool.dialect().lock()
            ))
            .bind(id)
            .fetch_optional::<TenantRow>(&mut tx)
            .await?;
            let Some(row) = row else {
                return Ok(TenantDelete::NotFound);
            };
            if row.purge_started_at.is_some() {
                return Ok(TenantDelete::NotFound);
            }
            let state = match row.deleted_at {
                None => crate::machines::tenant::TenantState::Active,
                Some(at) => crate::machines::tenant::TenantState::Deleted { at },
            };
            let cx = crate::machines::machine_cx(now);
            let transition = match crate::machines::machine_run::<crate::machines::tenant::Tenant>(
                Some(&state),
                crate::machines::tenant::Event::Delete,
                &cx,
            ) {
                Ok(transition) => transition,
                Err(_) => {
                    return Ok(TenantDelete::NotFound);
                }
            };
            let next = transition
                .to()
                .ok_or_else(|| Error::data("tenant delete produced no state"))?;
            let next_deleted_at = match next {
                crate::machines::tenant::TenantState::Deleted { at } => *at,
                crate::machines::tenant::TenantState::Active => {
                    return Ok(TenantDelete::NotFound);
                }
            };
            let result = mttx_sql::query(
                "UPDATE tenants SET deleted_at = ?
             WHERE id = ? AND deleted_at IS NULL AND purge_started_at IS NULL",
            )
            .bind(next_deleted_at)
            .bind(id)
            .execute(&mut tx)
            .await?;
            if result.rows_affected() == 0 {
                return Ok(TenantDelete::NotFound);
            }
            let tenant = Tenant::from(TenantRow {
                deleted_at: Some(next_deleted_at),
                ..row
            });
            tx.commit().await?;
            Ok(TenantDelete::Deleted(tenant))
        })
        .await
    }

    /// Restore a soft-deleted tenant within its 30-day window.
    pub async fn tenant_restore(&self, id: &TenantId) -> Result<TenantRestore, Error> {
        op("restore tenant", async {
            let now = self.clock.now();
            let mut tx = begin_tx(&self.pool).await?;
            let row = mttx_sql::query(format!(
                "SELECT {} FROM tenants WHERE id = ?{}",
                TenantRow::COLUMNS,
                self.pool.dialect().lock()
            ))
            .bind(id)
            .fetch_optional::<TenantRow>(&mut tx)
            .await?;
            let Some(row) = row else {
                return Ok(TenantRestore::NotFound);
            };
            let Some(deleted_at) = row.deleted_at else {
                return Ok(TenantRestore::NotDeleted);
            };
            if row.purge_started_at.is_some() {
                return Ok(TenantRestore::Expired);
            }
            let state = crate::machines::tenant::TenantState::Deleted { at: deleted_at };
            let cx = crate::machines::machine_cx(now);
            match crate::machines::machine_run::<crate::machines::tenant::Tenant>(
                Some(&state),
                crate::machines::tenant::Event::Restore,
                &cx,
            ) {
                Ok(_) => {}
                Err(crate::machines::tenant::Error::Expired) => {
                    return Ok(TenantRestore::Expired);
                }
                Err(_) => {
                    return Ok(TenantRestore::NotFound);
                }
            }
            let result = mttx_sql::query(
                "UPDATE tenants SET deleted_at = NULL WHERE id = ? AND deleted_at = ?",
            )
            .bind(id)
            .bind(deleted_at)
            .execute(&mut tx)
            .await?;
            if result.rows_affected() == 0 {
                return Ok(TenantRestore::Expired);
            }
            tx.commit().await?;
            Ok(TenantRestore::Restored(Tenant::from(TenantRow {
                deleted_at: None,
                ..row
            })))
        })
        .await
    }

    /// Find an active tenant configured for a discovery domain.
    pub async fn tenant_find_by_domain(&self, domain: &str) -> Result<Option<Tenant>, Error> {
        op("find tenant by domain", async {
            let row = mttx_sql::query(format!(
                "SELECT {} FROM tenants WHERE domain = ? AND deleted_at IS NULL",
                TenantRow::COLUMNS
            ))
            .bind(domain)
            .fetch_optional::<TenantRow>(&self.pool)
            .await?;
            Ok(row.map(Tenant::from))
        })
        .await
    }
}
