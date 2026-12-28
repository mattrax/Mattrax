use super::*;
use crate::TenantRecord;
use crate::machines::tenant::{self as machine, TenantState};
use crate::machines::{machine_cx, machine_run};
use mttx_authz::{
    AllowanceRefresh, AuditSource, DeletedTenant, Grant, Granted, Identity, Purge, System,
    TenantScoped, TenantsCreate, TenantsWrite,
};
use mttx_domain::audit::{AuditData, Outcome};

sql_row! {
    struct TenantRow {
        id: TenantId,
        name: String,
        created_at: Timestamp,
        #[sql = "(SELECT a.deployment_id FROM deployment_activations a WHERE a.tenant_id = tenants.id ORDER BY a.seq DESC LIMIT 1)"]
        active_deployment: Option<DeploymentId>,
        deleted_at: Option<Timestamp>,
        domain: Option<String>,
        management_host: Option<String>,
        purge_started_at: Option<Timestamp>,
        created_by: Json<Actor>,
        services_allowance: Option<String>,
    }
}

impl From<TenantRow> for TenantRecord {
    fn from(row: TenantRow) -> Self {
        Self {
            purging: row.purge_started_at.is_some(),
            created_by: row.created_by.0,
            services_allowance: row.services_allowance,
            tenant: Tenant {
                id: row.id,
                name: row.name,
                domain: row.domain,
                management_host: row.management_host,
                created_at: row.created_at,
                active_deployment: row.active_deployment,
                restore_by: row
                    .deleted_at
                    .map(|at| at.add_days(machine::RESTORE_WINDOW_DAYS)),
                deleted_at: row.deleted_at,
            },
        }
    }
}

impl From<TenantRow> for Tenant {
    fn from(row: TenantRow) -> Self {
        TenantRecord::from(row).tenant
    }
}

/// Every depot row for a tenant, in the order a purge deletes them.
const PURGE_STATEMENTS: &[&str] = &[
    "DELETE FROM apple_apns_requests WHERE tenant_id = ?",
    "DELETE FROM apple_issued_certificates WHERE tenant_id = ?",
    "DELETE FROM apple_ca WHERE tenant_id = ?",
    "DELETE FROM apple_user_channels WHERE tenant_id = ?",
    "DELETE FROM audit_events WHERE tenant_id = ?",
    "DELETE FROM audit_session_markers WHERE tenant_id = ?",
    "DELETE FROM deployment_activations WHERE tenant_id = ?",
    "DELETE FROM deployment_assets WHERE tenant_id = ?",
    "DELETE FROM deployment_object_deletions WHERE tenant_id = ?",
    "DELETE FROM deployment_secret_refs WHERE tenant_id = ?",
    "DELETE FROM device_actions WHERE tenant_id = ?",
    "DELETE FROM devices WHERE tenant_id = ?",
    "DELETE FROM android_policies WHERE tenant_id = ?",
    "DELETE FROM deployments WHERE tenant_id = ?",
    "DELETE FROM secret_versions WHERE tenant_id = ?",
];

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
    /// Creates a tenant with its genesis deployment, activated, in one transaction. The grant names
    /// the tenant and its creator, and the tenant's `tenant.created` event commits with it. Returns
    /// `Exists` when the ID is already taken, and records nothing then.
    pub async fn tenant_create(
        &self,
        grant: &Grant<TenantsCreate, mttx_authz::Tenant, Identity>,
        tenant: NewTenant,
        genesis: NewDeployment,
    ) -> Result<TenantCreate, Error> {
        op("create tenant", async {
            let NewTenant {
                id,
                name,
                created_at,
                audit_retention_days,
            } = tenant;
            if &id != grant.tenant() {
                return Err(Error::data("the creation grant names another tenant"));
            }
            let created_by = grant.principal().actor().clone();
            let NewDeployment {
                id: deployment,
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
            } = genesis;
            if !secrets.is_empty() {
                return Err(Error::data("a genesis deployment has no secrets"));
            }

            let mut tx = begin_tx(&self.pool).await?;
            if let Some(existing) = tenant_creator_of(&mut tx, &id).await? {
                return Ok(TenantCreate::Exists {
                    created_by: existing,
                });
            }
            let inserted = mttx_sql::query(
                "INSERT INTO tenants
            (id, name, domain, management_host, created_by, created_at, deleted_at, purge_started_at, audit_retention_days)
         VALUES (?, ?, NULL, NULL, ?, ?, NULL, NULL, ?)",
            )
            .bind(&id)
            .bind(&name)
            .bind(Json(&created_by))
            .bind(created_at)
            .bind(i64::from(audit_retention_days))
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

            let compiled = crate::Compiled {
                android_manifest: android_manifest.clone(),
                apple_bundle: apple_bundle.clone(),
                windows_bundle: windows_bundle.clone(),
                warnings: warnings.clone(),
                policies: policies.clone(),
                android_declarations: android_declarations.clone(),
                apple_assets: apple_assets.clone(),
            };
            let objects = draft_rows(&config, Some(&compiled), &[]);
            mttx_sql::query(
                "INSERT INTO deployments
            (tenant_id, id, base_id, config_sha256, message, created_at, created_by, warnings,
             android_manifest, apple_bundle, windows_bundle, committed_at, compiled)
         VALUES (?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(&deployment)
            .bind(config)
            .bind(message.as_deref())
            .bind(created_at)
            .bind(Json(&created_by))
            .bind(Json(warnings))
            .bind(android_manifest)
            .bind(apple_bundle)
            .bind(windows_bundle)
            .bind(created_at)
            .bind(true)
            .execute(&mut tx)
            .await?;
            write_policy_mappings(&mut tx, &id, &policies).await?;
            insert_objects(&mut tx, &id, &deployment, &objects).await?;
            append_activation(&mut tx, &id, &deployment, &created_by, created_at).await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::TenantCreated { name: name.clone() },
            )
            .await?;
            tx.commit().await?;

            Ok(TenantCreate::Created(Tenant {
                id,
                name,
                domain: None,
                management_host: None,
                created_at,
                active_deployment: Some(deployment),
                deleted_at: None,
                restore_by: None,
            }))
        })
        .await
    }

    /// Every tenant, or only the live ones, for background workers and access checks.
    pub async fn tenant_list(&self, include_deleted: bool) -> Result<Vec<Tenant>, Error> {
        op("list tenants", async {
            let filter = if include_deleted {
                ""
            } else {
                " WHERE deleted_at IS NULL"
            };
            let rows = mttx_sql::query(format!(
                "SELECT {} FROM tenants{filter} ORDER BY created_at, id",
                TenantRow::COLUMNS
            ))
            .fetch_all::<TenantRow>(&self.pool)
            .await?;
            Ok(rows.into_iter().map(Tenant::from).collect())
        })
        .await
    }

    /// Replaces a tenant's Cloud Services allowance. Returns false if the tenant doesn't exist. A
    /// value equal to the stored one changes nothing and records nothing. A change records
    /// `tenant.allowance_changed` in the same transaction.
    pub async fn tenant_services_allowance_set(
        &self,
        grant: &Grant<AllowanceRefresh, mttx_authz::Tenant, System>,
        allowance: &str,
    ) -> Result<bool, Error> {
        op("set tenant services allowance", async {
            let mut tx = begin_tx(&self.pool).await?;
            let row: Option<(Option<String>,)> = mttx_sql::query(format!(
                "SELECT services_allowance FROM tenants WHERE id = ?{}",
                self.pool.dialect().lock()
            ))
            .bind(grant.tenant())
            .fetch_optional::<(Option<String>,)>(&mut tx)
            .await?;
            let Some((before,)) = row else {
                return Ok(false);
            };
            if before.as_deref() == Some(allowance) {
                return Ok(true);
            }
            mttx_sql::query("UPDATE tenants SET services_allowance = ? WHERE id = ?")
                .bind(allowance)
                .bind(grant.tenant())
                .execute(&mut tx)
                .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::TenantAllowanceChanged {
                    before,
                    after: Some(allowance.to_owned()),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    /// The stored tenant, including a soft-deleted one that purge hasn't removed.
    pub async fn tenant_record(&self, id: &TenantId) -> Result<Option<TenantRecord>, Error> {
        op("get tenant", async {
            let row = mttx_sql::query(format!(
                "SELECT {} FROM tenants WHERE id = ?",
                TenantRow::COLUMNS
            ))
            .bind(id)
            .fetch_optional::<TenantRow>(&self.pool)
            .await?;
            Ok(row.map(TenantRecord::from))
        })
        .await
    }

    /// Active tenant by id. A soft-deleted tenant returns `None`.
    pub async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error> {
        Ok(self
            .tenant_record(id)
            .await?
            .map(|record| record.tenant)
            .filter(|tenant| tenant.deleted_at.is_none()))
    }

    /// Soft-deletes a live tenant. Its `tenant.deleted` event commits with the change. A refused
    /// change returns the machine's error and records nothing.
    pub async fn tenant_delete(
        &self,
        grant: &Grant<TenantsWrite>,
        now: Timestamp,
    ) -> Result<Result<Option<Tenant>, machine::Error>, Error> {
        op("delete tenant", async {
            self.recorded_transition(
                grant,
                machine::Event::Delete,
                now,
                AuditData::TenantDeleted {},
            )
            .await
        })
        .await
    }

    /// Restores a deleted tenant inside its restore window. Its `tenant.restored` event commits with
    /// the change.
    pub async fn tenant_restore(
        &self,
        grant: &Grant<TenantsWrite, DeletedTenant>,
        now: Timestamp,
    ) -> Result<Result<Option<Tenant>, machine::Error>, Error> {
        op("restore tenant", async {
            self.recorded_transition(
                grant,
                machine::Event::Restore,
                now,
                AuditData::TenantRestored {},
            )
            .await
        })
        .await
    }

    /// Begins the purge of a deleted tenant once its restore window has passed. The purge removes
    /// the tenant's audit log, so it records no event.
    pub async fn tenant_purge_begin(
        &self,
        grant: &Grant<Purge, mttx_authz::Tenant, System>,
        now: Timestamp,
    ) -> Result<Result<Option<Tenant>, machine::Error>, Error> {
        op("begin tenant purge", async {
            self.transition(grant.tenant(), machine::Event::BeginPurge, now)
                .await
        })
        .await
    }

    /// Removes a purging tenant's rows. Returns `Ok(None)` once they are gone.
    pub async fn tenant_purge_finish(
        &self,
        grant: &Grant<Purge, mttx_authz::Tenant, System>,
        now: Timestamp,
    ) -> Result<Result<Option<Tenant>, machine::Error>, Error> {
        op("finish tenant purge", async {
            self.transition(grant.tenant(), machine::Event::FinishPurge, now)
                .await
        })
        .await
    }

    async fn recorded_transition<G>(
        &self,
        grant: &G,
        event: machine::Event,
        now: Timestamp,
        data: AuditData,
    ) -> Result<Result<Option<Tenant>, machine::Error>, Error>
    where
        G: Granted,
        G::Principal: AuditSource,
        G::Scope: TenantScoped,
    {
        let mut tx = begin_tx(&self.pool).await?;
        let outcome = self
            .tenant_step(&mut tx, grant.tenant(), event, now)
            .await?;
        if outcome.is_ok() {
            self.record(&mut tx, grant, Outcome::Success, data).await?;
            tx.commit().await?;
        }
        Ok(outcome)
    }

    async fn transition(
        &self,
        id: &TenantId,
        event: machine::Event,
        now: Timestamp,
    ) -> Result<Result<Option<Tenant>, machine::Error>, Error> {
        let mut tx = begin_tx(&self.pool).await?;
        let outcome = self.tenant_step(&mut tx, id, event, now).await?;
        if outcome.is_ok() {
            tx.commit().await?;
        }
        Ok(outcome)
    }

    async fn tenant_step(
        &self,
        tx: &mut Transaction,
        id: &TenantId,
        event: machine::Event,
        now: Timestamp,
    ) -> Result<Result<Option<Tenant>, machine::Error>, Error> {
        let row = mttx_sql::query(format!(
            "SELECT {} FROM tenants WHERE id = ?{}",
            TenantRow::COLUMNS,
            self.pool.dialect().lock()
        ))
        .bind(id)
        .fetch_optional::<TenantRow>(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(Err(machine::Error::NotFound));
        };
        let state = match row.deleted_at {
            None => TenantState::Active,
            Some(at) if row.purge_started_at.is_some() => TenantState::Purging { at },
            Some(at) => TenantState::Deleted { at },
        };
        let transition = match machine_run::<machine::Tenant>(Some(&state), event, &machine_cx(now))
        {
            Ok(transition) => transition,
            Err(error) => return Ok(Err(error)),
        };
        let Some(next) = transition.to() else {
            for sql in PURGE_STATEMENTS {
                mttx_sql::query(*sql).bind(id).execute(&mut *tx).await?;
            }
            mttx_sql::query("DELETE FROM tenants WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            return Ok(Ok(None));
        };
        let deleted_at = match next {
            TenantState::Active => None,
            TenantState::Deleted { at } | TenantState::Purging { at } => Some(*at),
        };
        match next {
            TenantState::Active => {
                mttx_sql::query("UPDATE tenants SET deleted_at = NULL WHERE id = ?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            TenantState::Deleted { at } => {
                mttx_sql::query("UPDATE tenants SET deleted_at = ? WHERE id = ?")
                    .bind(*at)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            TenantState::Purging { .. } => {
                mttx_sql::query(
                    "UPDATE tenants SET purge_started_at = COALESCE(purge_started_at, ?) WHERE id = ?",
                )
                .bind(now)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
        }
        Ok(Ok(Some(Tenant::from(TenantRow { deleted_at, ..row }))))
    }

    /// Up to `limit` tenants whose restore window has passed at `now`, oldest first.
    /// Includes a purge that began and was not finished.
    pub async fn tenant_purge_due(
        &self,
        now: Timestamp,
        limit: u32,
    ) -> Result<Vec<TenantId>, Error> {
        op("list tenants due for purge", async {
            let rows: Vec<(String,)> = mttx_sql::query(
                "SELECT id FROM tenants
             WHERE deleted_at IS NOT NULL AND deleted_at <= ?
             ORDER BY deleted_at, id
             LIMIT ?",
            )
            .bind(now.add_days(-machine::RESTORE_WINDOW_DAYS))
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter()
                .map(|(id,)| TenantId::parse(id.as_str()).map_err(Error::from))
                .collect()
        })
        .await
    }

    /// The active tenant that serves a host: the one whose `management_host` is `host`, or
    /// whose `domain` `d` makes `host` `enterpriseenrollment.<d>`.
    pub async fn tenant_find_by_host(&self, host: &str) -> Result<Option<Tenant>, Error> {
        op("find tenant by host", async {
            let row = mttx_sql::query(format!(
                "SELECT {} FROM tenants WHERE management_host = ? AND deleted_at IS NULL",
                TenantRow::COLUMNS
            ))
            .bind(host)
            .fetch_optional::<TenantRow>(&self.pool)
            .await?;
            if let Some(row) = row {
                return Ok(Some(Tenant::from(row)));
            }
            let Some(domain) = host.strip_prefix(mttx_domain::WINDOWS_DISCOVERY_HOST_PREFIX) else {
                return Ok(None);
            };
            self.tenant_find_by_domain(domain).await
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
