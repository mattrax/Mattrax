use super::*;

impl Depot {
    /// Atomically claims due tenants so only one replica works on each.
    pub async fn tenant_claim_purge(
        &self,
        now: Timestamp,
        limit: u32,
    ) -> Result<Vec<TenantId>, Error> {
        backend_tenant_claim_purge(&self.pool, now, limit).await
    }

    /// Deletes every depot row for a claimed tenant in one transaction.
    pub async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool, Error> {
        op("finish tenant purge", async {
            let mut tx = begin_tx(&self.pool).await?;
            let sql = format!(
                "SELECT deleted_at FROM tenants WHERE id = ?{}",
                self.pool.dialect().lock()
            );
            let row: Option<(Option<String>,)> = mttx_sql::query_as(sql.as_str())
                .bind(id.as_str())
                .fetch_optional(&mut tx)
                .await?;
            let Some((deleted_at,)) = row else {
                return Ok(false);
            };
            let Some(deleted_at_value) = deleted_at else {
                return Ok(false);
            };
            let state = crate::machines::tenant::TenantState::Deleted {
                at: decode_ts(&deleted_at_value)?,
            };
            let cx = crate::machines::machine_cx(self.clock.now());
            match crate::machines::machine_run::<crate::machines::tenant::Tenant>(
                Some(&state),
                crate::machines::tenant::Event::Purge,
                &cx,
            ) {
                Ok(_) => {}
                Err(_) => {
                    return Ok(false);
                }
            }
            const PURGE_STATEMENTS: &[&str] = &[
                "DELETE FROM apple_apns_requests WHERE tenant_id = ?",
                "DELETE FROM apple_commands WHERE tenant_id = ?",
                "DELETE FROM apple_issued_certificates WHERE tenant_id = ?",
                "DELETE FROM apple_ca WHERE tenant_id = ?",
                "DELETE FROM apple_user_channels WHERE tenant_id = ?",
                "DELETE FROM deployment_activations WHERE tenant_id = ?",
                "DELETE FROM deployment_secret_refs WHERE tenant_id = ?",
                "DELETE FROM deployment_files WHERE tenant_id = ?",
                "DELETE FROM deployment_android WHERE tenant_id = ?",
                "DELETE FROM device_actions WHERE tenant_id = ?",
                "DELETE FROM wake_rows WHERE tenant_id = ?",
                "DELETE FROM devices WHERE tenant_id = ?",
                "DELETE FROM tenant_grants WHERE tenant_id = ?",
                "DELETE FROM android_manifests WHERE tenant_id = ?",
                "DELETE FROM android_declarations WHERE tenant_id = ?",
                "DELETE FROM android_policies WHERE tenant_id = ?",
                "DELETE FROM deployments WHERE tenant_id = ?",
                "DELETE FROM secret_versions WHERE tenant_id = ?",
                "DELETE FROM secret_names WHERE tenant_id = ?",
                "DELETE FROM files WHERE tenant_id = ?",
            ];
            for sql in PURGE_STATEMENTS {
                mttx_sql::query(*sql)
                    .bind(id.as_str())
                    .execute(&mut tx)
                    .await?;
            }
            let result = mttx_sql::query("DELETE FROM tenants WHERE id = ? AND deleted_at = ?")
                .bind(id.as_str())
                .bind(&deleted_at_value)
                .execute(&mut tx)
                .await?;
            if result.rows_affected() == 0 {
                return Ok(false);
            }
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    /// Delete revoked sessions and sessions whose claims were checked before `claims_checked_before`.
    pub async fn session_purge(&self, claims_checked_before: Timestamp) -> Result<u64, Error> {
        op("purge sessions", async {
            let result = mttx_sql::query(
                "DELETE FROM sessions WHERE revoked_at IS NOT NULL OR claims_checked_at < ?",
            )
            .bind(claims_checked_before.to_sql_text())
            .execute(&self.pool)
            .await?;
            Ok(result.rows_affected())
        })
        .await
    }

    /// Delete every value that has expired at `now`. Returns the number of
    /// rows deleted.
    pub async fn ephemeral_purge(&self, now: Timestamp) -> Result<u64, Error> {
        op("purge ephemeral values", async {
            let result = mttx_sql::query("DELETE FROM ephemeral_values WHERE expires_at <= ?")
                .bind(now.to_sql_text())
                .execute(&self.pool)
                .await?;
            Ok(result.rows_affected())
        })
        .await
    }
}

pub(super) async fn backend_tenant_claim_purge(
    pool: &Pool,
    now: Timestamp,
    limit: u32,
) -> Result<Vec<TenantId>, Error> {
    op("claim tenant purge", async {
        let due_before = now.add_days(-30).to_sql_text();
        let stale_before = now.add_seconds(-3600).to_sql_text();
        let now_text = now.to_sql_text();
        let sql = format!(
            "SELECT id FROM tenants
         WHERE deleted_at IS NOT NULL
           AND deleted_at <= ?
           AND (purge_started_at IS NULL OR purge_started_at < ?)
         ORDER BY deleted_at, id
         LIMIT ?{}",
            pool.dialect().lock()
        );
        let mut tx = pool.begin().await?;
        let rows: Vec<(String,)> = mttx_sql::query_as(sql.as_str())
            .bind(&due_before)
            .bind(&stale_before)
            .bind(i64::from(limit))
            .fetch_all(&mut tx)
            .await?;
        if !rows.is_empty() {
            let sql = format!(
                "UPDATE tenants SET purge_started_at = ? WHERE id IN ({})",
                placeholders(rows.len())
            );
            let mut query = mttx_sql::query(sql.as_str()).bind(&now_text);
            for (id,) in &rows {
                query = query.bind(id.as_str());
            }
            query.execute(&mut tx).await?;
        }
        tx.commit().await?;
        rows.into_iter()
            .map(|(id,)| TenantId::parse(id.as_str()).map_err(Error::from))
            .collect()
    })
    .await
}
