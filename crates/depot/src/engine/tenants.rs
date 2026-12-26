use super::*;

pub(super) const TENANT_COLUMNS: &str = "id, name, created_at, active_version, deleted_at, domain";

pub(super) type TenantClaimRow = (
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(super) type TenantRow = (
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
);

pub(super) async fn tenant_creator_of<E>(executor: E, id: &TenantId) -> Result<Option<Actor>, Error>
where
    E: mttx_sql::Executor,
{
    let row: Option<(String,)> = mttx_sql::query_as("SELECT created_by FROM tenants WHERE id = ?")
        .bind(id.as_str())
        .fetch_optional(executor)
        .await?;
    row.map(|(json,)| decode_actor(&json)).transpose()
}

pub(super) fn tenant_from_row(row: TenantRow) -> Result<Tenant, Error> {
    let (id, name, created_at, active_version, deleted_at, domain) = row;
    let id = TenantId::parse(&id)?;
    let created_at = decode_ts(&created_at)?;
    let active_deployment = opt_version(active_version)?;
    let deleted_at = opt_ts(deleted_at)?;
    let restore_by = deleted_at.map(|deleted_at| deleted_at.add_days(30));
    Ok(Tenant {
        id,
        name,
        domain,
        created_at,
        active_deployment,
        deleted_at,
        restore_by,
    })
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
        } = genesis;
        if !secrets.is_empty() || !files.is_empty() {
            return Err(Error::data("a genesis deployment has no secrets or files".to_owned(),
            ));
        }
        let created_by_json = serde_json::to_string(created_by)?;
        let warnings_json = encode_warnings(&warnings)?;
        let now_text = created_at.to_sql_text();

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
        .bind(id.as_str())
        .bind(&name)
        .bind(&created_by_json)
        .bind(&now_text)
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
            (tenant_id, version, base_version, config_sha256, message, created_at, created_by, warnings)
         VALUES (?, 1, NULL, ?, ?, ?, ?, ?)",
    )
    .bind(id.as_str())
    .bind(config.as_hex())
    .bind(message.as_deref())
    .bind(&now_text)
    .bind(&created_by_json)
    .bind(&warnings_json)
    .execute(&mut tx)
    .await
    ?;
        append_activation(&mut tx, &id, 1, &created_by_json, &now_text).await?;
        replace_grant_rows(&mut tx, &id, grants).await?;
        tx.commit().await?;

        Ok(TenantCreate::Created(Tenant {
            id,
            name,
            domain: None,
            created_at,
            active_deployment: Some(parse_version(1)?),
            deleted_at: None,
            restore_by: None,
        }))
    }).await
    }

    /// Every active tenant, for background PKI and maintenance workers.
    pub async fn tenant_list_active(&self) -> Result<Vec<Tenant>, Error> {
        op("list active tenants", async {
        let sql = format!(
            "SELECT {TENANT_COLUMNS} FROM tenants WHERE deleted_at IS NULL ORDER BY created_at, id"
        );
        let rows: Vec<TenantRow> = mttx_sql::query_as(sql.as_str())
            .fetch_all(&self.pool)
            .await
            ?;
        rows.into_iter()
            .map(tenant_from_row)
            .collect()
    }).await
    }

    /// Active tenant by id. A soft-deleted tenant returns `None`.
    pub async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        op("get tenant", async {
            let sql =
                format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE id = ? AND deleted_at IS NULL");
            let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await?;
            row.map(tenant_from_row).transpose()
        })
        .await
    }

    /// Any tenant by id, including soft-deleted ones that purge hasn't removed.
    pub async fn tenant_get_any(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        op("get tenant", async {
            let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE id = ?");
            let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await?;
            row.map(tenant_from_row).transpose()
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
                mttx_sql::query_as("SELECT services_allowance FROM tenants WHERE id = ?")
                    .bind(id.as_str())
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
                .bind(id.as_str())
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
            let sql = format!(
                "SELECT {TENANT_COLUMNS}, purge_started_at FROM tenants WHERE id = ?{}",
                self.pool.dialect().lock()
            );
            let row: Option<TenantClaimRow> = mttx_sql::query_as(sql.as_str())
                .bind(id.as_str())
                .fetch_optional(&mut tx)
                .await?;
            let Some((
                id_text,
                name,
                created_at,
                active_version,
                deleted_at,
                domain,
                purge_started_at,
            )) = row
            else {
                return Ok(TenantDelete::NotFound);
            };
            let state = match deleted_at.as_deref() {
                None => crate::machines::tenant::TenantState::Active,
                Some(value) => crate::machines::tenant::TenantState::Deleted {
                    at: decode_ts(value)?,
                },
            };
            if purge_started_at.is_some() {
                return Ok(TenantDelete::NotFound);
            }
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
            .bind(next_deleted_at.to_sql_text())
            .bind(id.as_str())
            .execute(&mut tx)
            .await?;
            if result.rows_affected() == 0 {
                return Ok(TenantDelete::NotFound);
            }
            let tenant = tenant_from_row((
                id_text,
                name,
                created_at,
                active_version,
                Some(next_deleted_at.to_sql_text()),
                domain,
            ))?;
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
            let sql = format!(
                "SELECT {TENANT_COLUMNS}, purge_started_at FROM tenants WHERE id = ?{}",
                self.pool.dialect().lock()
            );
            let row: Option<TenantClaimRow> = mttx_sql::query_as(sql.as_str())
                .bind(id.as_str())
                .fetch_optional(&mut tx)
                .await?;
            let Some((
                id_text,
                name,
                created_at,
                active_version,
                deleted_at,
                domain,
                purge_started_at,
            )) = row
            else {
                return Ok(TenantRestore::NotFound);
            };
            let tenant = tenant_from_row((
                id_text,
                name,
                created_at,
                active_version,
                deleted_at.clone(),
                domain,
            ))?;
            let Some(deleted_at_value) = deleted_at else {
                return Ok(TenantRestore::NotDeleted);
            };
            if purge_started_at.is_some() {
                return Ok(TenantRestore::Expired);
            }
            let state = crate::machines::tenant::TenantState::Deleted {
                at: decode_ts(&deleted_at_value)?,
            };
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
            .bind(id.as_str())
            .bind(&deleted_at_value)
            .execute(&mut tx)
            .await?;
            if result.rows_affected() == 0 {
                return Ok(TenantRestore::Expired);
            }
            tx.commit().await?;
            Ok(TenantRestore::Restored(Tenant {
                deleted_at: None,
                restore_by: None,
                ..tenant
            }))
        })
        .await
    }

    /// Find an active tenant configured for a discovery domain.
    pub async fn tenant_find_by_domain(&self, domain: &str) -> Result<Option<Tenant>, Error> {
        op("find tenant by domain", async {
            let sql = format!(
                "SELECT {TENANT_COLUMNS} FROM tenants WHERE domain = ? AND deleted_at IS NULL"
            );
            let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
                .bind(domain)
                .fetch_optional(&self.pool)
                .await?;
            row.map(tenant_from_row).transpose()
        })
        .await
    }
}
