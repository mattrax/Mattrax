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

pub(super) async fn tenant_creator_of<E>(
    executor: E,
    id: &TenantId,
    operation: &'static str,
) -> Result<Option<Actor>, Error>
where
    E: mttx_sql::Executor,
{
    let row: Option<(String,)> = mttx_sql::query_as("SELECT created_by FROM tenants WHERE id = ?")
        .bind(id.as_str())
        .fetch_optional(executor)
        .await
        .db(operation)?;
    row.map(|(json,)| decode_actor(&json, operation))
        .transpose()
}

pub(super) fn tenant_from_row(row: TenantRow, operation: &'static str) -> Result<Tenant, Error> {
    let (id, name, created_at, active_version, deleted_at, domain) = row;
    let id = TenantId::parse(&id).db(operation)?;
    let created_at = decode_ts(&created_at, operation)?;
    let active_deployment = opt_version(active_version, operation)?;
    let deleted_at = opt_ts(deleted_at, operation)?;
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
        const OP: &str = "create tenant";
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
            return Err(data_error(
                OP,
                "a genesis deployment has no secrets or files".to_owned(),
            ));
        }
        let created_by_json = serde_json::to_string(created_by).db(OP)?;
        let warnings_json = encode_warnings(&warnings, OP)?;
        let now_text = created_at.to_sql_text();

        let mut tx = begin_tx(&self.pool, OP).await?;
        if let Some(existing) = tenant_creator_of(&mut tx, &id, OP).await? {
            drop(tx);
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
            if let Some(existing) = tenant_creator_of(&self.pool, &id, OP).await? {
                return Ok(TenantCreate::Exists {
                    created_by: existing,
                });
            }
            inserted.db(OP)?;
            return Err(data_error(OP, "tenant insert failed".to_owned()));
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
    .db(OP)?;
        append_activation(&mut tx, &id, 1, &created_by_json, &now_text, OP).await?;
        replace_grant_rows(&mut tx, &id, grants, OP).await?;
        tx.commit().await.db(OP)?;

        Ok(TenantCreate::Created(Tenant {
            id,
            name,
            domain: None,
            created_at,
            active_deployment: Some(parse_version(1, OP)?),
            deleted_at: None,
            restore_by: None,
        }))
    }

    /// Every active tenant, for background PKI and maintenance workers.
    pub async fn tenant_list_active(&self) -> Result<Vec<Tenant>, Error> {
        const OP: &str = "list active tenants";
        let sql = format!(
            "SELECT {TENANT_COLUMNS} FROM tenants WHERE deleted_at IS NULL ORDER BY created_at, id"
        );
        let rows: Vec<TenantRow> = mttx_sql::query_as(sql.as_str())
            .fetch_all(&self.pool)
            .await
            .db(OP)?;
        rows.into_iter()
            .map(|row| tenant_from_row(row, OP))
            .collect()
    }

    /// Active tenant by id. A soft-deleted tenant returns `None`.
    pub async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let sql =
            format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE id = ? AND deleted_at IS NULL");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    /// Any tenant by id, including soft-deleted ones that purge hasn't removed.
    pub async fn tenant_get_any(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        const OP: &str = "get tenant";
        let sql = format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE id = ?");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }

    /// Who created a tenant, including soft-deleted ones.
    pub async fn tenant_created_by(&self, id: &TenantId) -> Result<Option<Actor>, Error> {
        tenant_creator_of(&self.pool, id, "get tenant creator").await
    }

    /// The device allowance Cloud Services last answered for a tenant, as JSON. `None`
    /// until Cloud Services answers, or for a tenant that doesn't exist.
    pub async fn tenant_services_allowance(&self, id: &TenantId) -> Result<Option<String>, Error> {
        const OP: &str = "get tenant services allowance";
        let row: Option<(Option<String>,)> =
            mttx_sql::query_as("SELECT services_allowance FROM tenants WHERE id = ?")
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        Ok(row.and_then(|(allowance,)| allowance))
    }

    /// Replaces a tenant's Cloud Services allowance. Returns false if the tenant doesn't exist.
    pub async fn tenant_services_allowance_set(
        &self,
        id: &TenantId,
        allowance: &str,
    ) -> Result<bool, Error> {
        const OP: &str = "set tenant services allowance";
        let result = mttx_sql::query("UPDATE tenants SET services_allowance = ? WHERE id = ?")
            .bind(allowance)
            .bind(id.as_str())
            .execute(&self.pool)
            .await
            .db(OP)?;
        Ok(result.rows_affected() > 0)
    }

    /// Soft-delete a tenant. Its grants are kept until purge.
    pub async fn tenant_delete(&self, id: &TenantId) -> Result<TenantDelete, Error> {
        const OP: &str = "delete tenant";
        let now = self.clock.now();
        let mut tx = begin_tx(&self.pool, OP).await?;
        let sql = format!(
            "SELECT {TENANT_COLUMNS}, purge_started_at FROM tenants WHERE id = ?{}",
            self.pool.dialect().lock()
        );
        let row: Option<TenantClaimRow> = mttx_sql::query_as(sql.as_str())
            .bind(id.as_str())
            .fetch_optional(&mut tx)
            .await
            .db(OP)?;
        let Some((id_text, name, created_at, active_version, deleted_at, domain, purge_started_at)) =
            row
        else {
            drop(tx);
            return Ok(TenantDelete::NotFound);
        };
        let state = match deleted_at.as_deref() {
            None => crate::machines::tenant::TenantState::Active,
            Some(value) => crate::machines::tenant::TenantState::Deleted {
                at: decode_ts(value, OP)?,
            },
        };
        if purge_started_at.is_some() {
            drop(tx);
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
                drop(tx);
                return Ok(TenantDelete::NotFound);
            }
        };
        let next = transition
            .to()
            .ok_or_else(|| data_error(OP, "tenant delete produced no state".to_owned()))?;
        let next_deleted_at = match next {
            crate::machines::tenant::TenantState::Deleted { at } => *at,
            crate::machines::tenant::TenantState::Active => {
                drop(tx);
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
        .await
        .db(OP)?;
        if result.rows_affected() == 0 {
            drop(tx);
            return Ok(TenantDelete::NotFound);
        }
        let tenant = tenant_from_row(
            (
                id_text,
                name,
                created_at,
                active_version,
                Some(next_deleted_at.to_sql_text()),
                domain,
            ),
            OP,
        )?;
        tx.commit().await.db(OP)?;
        Ok(TenantDelete::Deleted(tenant))
    }

    /// Restore a soft-deleted tenant within its 30-day window.
    pub async fn tenant_restore(&self, id: &TenantId) -> Result<TenantRestore, Error> {
        const OP: &str = "restore tenant";
        let now = self.clock.now();
        let mut tx = begin_tx(&self.pool, OP).await?;
        let sql = format!(
            "SELECT {TENANT_COLUMNS}, purge_started_at FROM tenants WHERE id = ?{}",
            self.pool.dialect().lock()
        );
        let row: Option<TenantClaimRow> = mttx_sql::query_as(sql.as_str())
            .bind(id.as_str())
            .fetch_optional(&mut tx)
            .await
            .db(OP)?;
        let Some((id_text, name, created_at, active_version, deleted_at, domain, purge_started_at)) =
            row
        else {
            drop(tx);
            return Ok(TenantRestore::NotFound);
        };
        let tenant = tenant_from_row(
            (
                id_text,
                name,
                created_at,
                active_version,
                deleted_at.clone(),
                domain,
            ),
            OP,
        )?;
        let Some(deleted_at_value) = deleted_at else {
            drop(tx);
            return Ok(TenantRestore::NotDeleted);
        };
        if purge_started_at.is_some() {
            drop(tx);
            return Ok(TenantRestore::Expired);
        }
        let state = crate::machines::tenant::TenantState::Deleted {
            at: decode_ts(&deleted_at_value, OP)?,
        };
        let cx = crate::machines::machine_cx(now);
        match crate::machines::machine_run::<crate::machines::tenant::Tenant>(
            Some(&state),
            crate::machines::tenant::Event::Restore,
            &cx,
        ) {
            Ok(_) => {}
            Err(crate::machines::tenant::Error::Expired) => {
                drop(tx);
                return Ok(TenantRestore::Expired);
            }
            Err(_) => {
                drop(tx);
                return Ok(TenantRestore::NotFound);
            }
        }
        let result =
            mttx_sql::query("UPDATE tenants SET deleted_at = NULL WHERE id = ? AND deleted_at = ?")
                .bind(id.as_str())
                .bind(&deleted_at_value)
                .execute(&mut tx)
                .await
                .db(OP)?;
        if result.rows_affected() == 0 {
            drop(tx);
            return Ok(TenantRestore::Expired);
        }
        tx.commit().await.db(OP)?;
        Ok(TenantRestore::Restored(Tenant {
            deleted_at: None,
            restore_by: None,
            ..tenant
        }))
    }

    /// Find an active tenant configured for a discovery domain.
    pub async fn tenant_find_by_domain(&self, domain: &str) -> Result<Option<Tenant>, Error> {
        const OP: &str = "find tenant by domain";
        let sql =
            format!("SELECT {TENANT_COLUMNS} FROM tenants WHERE domain = ? AND deleted_at IS NULL");
        let row: Option<TenantRow> = mttx_sql::query_as(sql.as_str())
            .bind(domain)
            .fetch_optional(&self.pool)
            .await
            .db(OP)?;
        row.map(|row| tenant_from_row(row, OP)).transpose()
    }
}
