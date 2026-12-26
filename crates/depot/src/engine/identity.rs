use super::*;

pub(super) const SESSION_RECORD_COLUMNS: &str = "id, jkt, provider, origin, subject, email, claims, claims_checked_at, idp_refresh_token, created_at, revoked_at";

pub(super) fn session_record_from_row(row: &mttx_sql::Row) -> Result<SessionRecord, Error> {
    let id: &str = row_text(row, 0)?;
    let email: Option<&str> = row_opt_text(row, 5)?;
    Ok(SessionRecord {
        id: SessionId::parse(id)?,
        jkt: row.get::<Option<String>>(1)?,
        provider: row_text(row, 2)?.to_owned(),
        origin: row_text(row, 3)?.to_owned(),
        subject: row_text(row, 4)?.to_owned(),
        email: email.map(Email::parse).transpose()?,
        claims: row_text(row, 6)?.to_owned(),
        claims_checked_at: decode_ts(row_text(row, 7)?)?,
        idp_refresh_token: row.get::<Option<Vec<u8>>>(8)?,
        created_at: decode_ts(row_text(row, 9)?)?,
        revoked_at: opt_ts(row_opt_text(row, 10)?)?,
    })
}

pub(super) async fn replace_grant_rows(
    tx: &mut Transaction,
    tenant: &TenantId,
    grants: &[[u8; 32]],
) -> Result<(), Error> {
    mttx_sql::query("DELETE FROM tenant_grants WHERE tenant_id = ?")
        .bind(tenant.as_str())
        .execute(&mut *tx)
        .await?;
    let unique: BTreeSet<[u8; 32]> = grants.iter().copied().collect();
    if unique.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT INTO tenant_grants (tenant_id, lookup_hash) VALUES {}",
        row_placeholders(unique.len(), 2)
    );
    let mut query = mttx_sql::query(sql.as_str());
    for hash in &unique {
        query = query.bind(tenant.as_str()).bind(hash.to_vec());
    }
    query.execute(&mut *tx).await?;
    Ok(())
}

impl Depot {
    pub async fn lease_acquire(
        &self,
        name: &str,
        holder: &str,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<bool, Error> {
        backend_lease_acquire(&self.pool, name, holder, now, expires_at).await
    }

    /// Create a session. Its `secret_sha256` is unique.
    pub async fn session_create(&self, session: NewSession) -> Result<(), Error> {
        op("create session", async {
        let secret = session.secret_sha256.to_vec();
        let created_at = session.created_at.to_sql_text();
        let checked_at = session.claims_checked_at.to_sql_text();
        mttx_sql::query(
            "INSERT INTO sessions (id, secret_sha256, jkt, provider, origin, subject, email, claims, claims_checked_at, idp_refresh_token, created_at, revoked_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)",
        )
        .bind(session.id.as_str())
        .bind(secret)
        .bind(session.jkt)
        .bind(session.provider)
        .bind(session.origin)
        .bind(session.subject)
        .bind(session.email.map(|email| email.as_str().to_owned()))
        .bind(session.claims)
        .bind(checked_at)
        .bind(session.idp_refresh_token)
        .bind(created_at)
        .execute(&self.pool)
        .await
        ?;
        Ok(())
    }).await
    }

    /// The session whose secret hashes to `secret_sha256`, revoked or not.
    pub async fn session_by_secret(
        &self,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        op("find session by secret", async {
            let row = mttx_sql::query(format!(
                "SELECT {SESSION_RECORD_COLUMNS} FROM sessions WHERE secret_sha256 = ?"
            ))
            .bind(secret_sha256.to_vec())
            .fetch_optional(&self.pool)
            .await?;
            row.as_ref().map(session_record_from_row).transpose()
        })
        .await
    }

    pub async fn session_get(&self, id: &SessionId) -> Result<Option<SessionRecord>, Error> {
        op("get session", async {
            let row = mttx_sql::query(format!(
                "SELECT {SESSION_RECORD_COLUMNS} FROM sessions WHERE id = ?"
            ))
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await?;
            row.as_ref().map(session_record_from_row).transpose()
        })
        .await
    }

    /// Replace a session's claims if `claims_checked_at` still equals `expected`. Returns whether it did.
    pub async fn session_refresh_claims(
        &self,
        id: &SessionId,
        expected: Timestamp,
        update: SessionClaimsUpdate,
    ) -> Result<bool, Error> {
        op("refresh session claims", async {
        let result = mttx_sql::query(
            "UPDATE sessions SET claims = ?, email = ?, claims_checked_at = ?, idp_refresh_token = COALESCE(?, idp_refresh_token)
             WHERE id = ? AND claims_checked_at = ? AND revoked_at IS NULL",
        )
        .bind(update.claims)
        .bind(update.email.map(|email| email.as_str().to_owned()))
        .bind(update.claims_checked_at.to_sql_text())
        .bind(update.idp_refresh_token)
        .bind(id.as_str())
        .bind(expected.to_sql_text())
        .execute(&self.pool)
        .await
        ?;
        Ok(result.rows_affected() == 1)
    }).await
    }

    /// Revoke a session. Returns whether it was live.
    pub async fn session_revoke(&self, id: &SessionId, now: Timestamp) -> Result<bool, Error> {
        op("revoke session", async {
            let result = mttx_sql::query(
                "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
            )
            .bind(now.to_sql_text())
            .bind(id.as_str())
            .execute(&self.pool)
            .await?;
            Ok(result.rows_affected() == 1)
        })
        .await
    }

    /// The tenants whose access index holds any of `lookup_hashes`. Candidates only: callers evaluate each one in full.
    pub async fn tenant_grants_lookup(
        &self,
        lookup_hashes: &[[u8; 32]],
    ) -> Result<Vec<TenantId>, Error> {
        op("look up tenant grants", async {
            let mut tenants = BTreeSet::new();
            for hash in lookup_hashes {
                let rows: Vec<(String,)> =
                    mttx_sql::query_as("SELECT tenant_id FROM tenant_grants WHERE lookup_hash = ?")
                        .bind(hash.to_vec())
                        .fetch_all(&self.pool)
                        .await?;
                for (tenant,) in rows {
                    tenants.insert(TenantId::parse(&tenant)?);
                }
            }
            Ok(tenants.into_iter().collect())
        })
        .await
    }

    /// Insert a value unless a live one exists under `kind` and `key`. A value
    /// whose `expires_at` is not after `now` counts as absent. Returns whether
    /// the value was inserted.
    pub async fn ephemeral_insert(
        &self,
        kind: &str,
        key: &str,
        value: &[u8],
        expires_at: Timestamp,
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("insert ephemeral value", async {
        let now_text = now.to_sql_text();
        let expires_text = expires_at.to_sql_text();
        let sql = format!(
            "SELECT expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
            self.pool.dialect().lock()
        );
        let mut tx = begin_tx(&self.pool).await?;
        let existing: Option<(String,)> = mttx_sql::query_as(sql.as_str())
            .bind(kind)
            .bind(key)
            .fetch_optional(&mut tx)
            .await
            ?;
        let inserted = match existing {
            Some((expires,)) if expires > now_text => false,
            Some(_) => {
                mttx_sql::query(
                    "UPDATE ephemeral_values SET value = ?, expires_at = ? WHERE kind = ? AND `key` = ?",
                )
                .bind(value)
                .bind(&expires_text)
                .bind(kind)
                .bind(key)
                .execute(&mut tx)
                .await
                ?;
                true
            }
            None => {
                mttx_sql::query(
                    "INSERT INTO ephemeral_values (kind, `key`, value, expires_at) VALUES (?, ?, ?, ?)",
                )
                .bind(kind)
                .bind(key)
                .bind(value)
                .bind(&expires_text)
                .execute(&mut tx)
                .await
                ?;
                true
            }
        };
        tx.commit().await?;
        Ok(inserted)
    }).await
    }

    /// The live value under `kind` and `key`, if any.
    pub async fn ephemeral_get(
        &self,
        kind: &str,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Vec<u8>>, Error> {
        op("get ephemeral value", async {
            let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(
                "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?",
            )
            .bind(kind)
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
            Ok(match row {
                Some((value, expires)) if expires > now.to_sql_text() => {
                    Some(value.unwrap_or_default())
                }
                _ => None,
            })
        })
        .await
    }

    /// Replace a live value with `new_value` only if its SHA-256 is
    /// `expected_sha256`. Returns whether the value was replaced. The expiry
    /// is unchanged.
    pub async fn ephemeral_update(
        &self,
        kind: &str,
        key: &str,
        expected_sha256: &Sha256,
        new_value: &[u8],
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("update ephemeral value", async {
            let now_text = now.to_sql_text();
            let sql = format!(
                "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
                self.pool.dialect().lock()
            );
            let mut tx = begin_tx(&self.pool).await?;
            let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(sql.as_str())
                .bind(kind)
                .bind(key)
                .fetch_optional(&mut tx)
                .await?;
            let swapped = match row {
                Some((Some(current), expires))
                    if expires > now_text && Sha256::from_bytes(&current) == *expected_sha256 =>
                {
                    mttx_sql::query(
                        "UPDATE ephemeral_values SET value = ? WHERE kind = ? AND `key` = ?",
                    )
                    .bind(new_value)
                    .bind(kind)
                    .bind(key)
                    .execute(&mut tx)
                    .await?;
                    true
                }
                _ => false,
            };
            tx.commit().await?;
            Ok(swapped)
        })
        .await
    }

    /// Atomically delete a live value and return it. Expired values are
    /// deleted and return `None`.
    pub async fn ephemeral_take(
        &self,
        kind: &str,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Vec<u8>>, Error> {
        op("take ephemeral value", async {
            let sql = format!(
                "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
                self.pool.dialect().lock()
            );
            let mut tx = begin_tx(&self.pool).await?;
            let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(sql.as_str())
                .bind(kind)
                .bind(key)
                .fetch_optional(&mut tx)
                .await?;
            let taken = match row {
                Some((value, expires)) => {
                    mttx_sql::query("DELETE FROM ephemeral_values WHERE kind = ? AND `key` = ?")
                        .bind(kind)
                        .bind(key)
                        .execute(&mut tx)
                        .await?;
                    (expires > now.to_sql_text()).then(|| value.unwrap_or_default())
                }
                None => None,
            };
            tx.commit().await?;
            Ok(taken)
        })
        .await
    }

    /// Delete a live value only if its SHA-256 is `expected_sha256`.
    pub async fn ephemeral_take_if(
        &self,
        kind: &str,
        key: &str,
        expected_sha256: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("take ephemeral value if unchanged", async {
            let now_text = now.to_sql_text();
            let sql = format!(
                "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
                self.pool.dialect().lock()
            );
            let mut tx = begin_tx(&self.pool).await?;
            let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(sql.as_str())
                .bind(kind)
                .bind(key)
                .fetch_optional(&mut tx)
                .await?;
            let taken = match row {
                Some((Some(current), expires))
                    if expires > now_text && Sha256::from_bytes(&current) == *expected_sha256 =>
                {
                    mttx_sql::query("DELETE FROM ephemeral_values WHERE kind = ? AND `key` = ?")
                        .bind(kind)
                        .bind(key)
                        .execute(&mut tx)
                        .await?;
                    true
                }
                _ => false,
            };
            tx.commit().await?;
            Ok(taken)
        })
        .await
    }
}

pub(super) async fn backend_lease_acquire(
    pool: &Pool,
    name: &str,
    holder: &str,
    now: Timestamp,
    expires_at: Timestamp,
) -> Result<bool, Error> {
    op("acquire depot lease", async {
        let now_text = now.to_sql_text();
        let expires_text = expires_at.to_sql_text();
        let insert = format!(
            "INSERT INTO depot_leases (name, holder, expires_at) VALUES (?, ?, ?){}",
            pool.dialect().insert_ignore("name", "name")
        );
        let mut tx = pool.begin().await?;
        let inserted = mttx_sql::query(insert.as_str())
            .bind(name)
            .bind(holder)
            .bind(&expires_text)
            .execute(&mut tx)
            .await?
            .rows_affected();
        let acquired = if inserted > 0 {
            true
        } else {
            let updated = mttx_sql::query(
                "UPDATE depot_leases SET holder = ?, expires_at = ?
             WHERE name = ? AND (holder = ? OR expires_at <= ?)",
            )
            .bind(holder)
            .bind(&expires_text)
            .bind(name)
            .bind(holder)
            .bind(&now_text)
            .execute(&mut tx)
            .await?
            .rows_affected();
            if updated > 0 {
                true
            } else {
                let existing: Option<(String,)> =
                    mttx_sql::query_as("SELECT holder FROM depot_leases WHERE name = ?")
                        .bind(name)
                        .fetch_optional(&mut tx)
                        .await?;
                matches!(existing, Some((existing_holder,)) if existing_holder.as_str() == holder)
            }
        };
        if acquired {
            tx.commit().await?;
        } else {
            drop(tx);
        }
        Ok(acquired)
    })
    .await
}
