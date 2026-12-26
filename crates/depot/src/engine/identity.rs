use super::*;

pub(super) const SESSION_RECORD_COLUMNS: &str = "id, jkt, provider, origin, subject, email, claims, claims_checked_at, idp_refresh_token, created_at, revoked_at";

pub(super) fn session_record_from_row(
    row: &mttx_sql::Row,
    operation: &'static str,
) -> Result<SessionRecord, Error> {
    let id: &str = row_text(row, 0, operation)?;
    let email: Option<&str> = row_opt_text(row, 5, operation)?;
    Ok(SessionRecord {
        id: SessionId::parse(id).db(operation)?,
        jkt: row.get::<Option<String>>(1).db(operation)?,
        provider: row_text(row, 2, operation)?.to_owned(),
        origin: row_text(row, 3, operation)?.to_owned(),
        subject: row_text(row, 4, operation)?.to_owned(),
        email: email.map(Email::parse).transpose().db(operation)?,
        claims: row_text(row, 6, operation)?.to_owned(),
        claims_checked_at: decode_ts(row_text(row, 7, operation)?, operation)?,
        idp_refresh_token: row.get::<Option<Vec<u8>>>(8).db(operation)?,
        created_at: decode_ts(row_text(row, 9, operation)?, operation)?,
        revoked_at: opt_ts(row_opt_text(row, 10, operation)?, operation)?,
    })
}

pub(super) async fn replace_grant_rows(
    tx: &mut Transaction,
    tenant: &TenantId,
    grants: &[[u8; 32]],
    operation: &'static str,
) -> Result<(), Error> {
    mttx_sql::query("DELETE FROM tenant_grants WHERE tenant_id = ?")
        .bind(tenant.as_str())
        .execute(&mut *tx)
        .await
        .db(operation)?;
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
    query.execute(&mut *tx).await.db(operation)?;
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
        const OP: &str = "create session";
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
        .db(OP)?;
        Ok(())
    }

    /// The session whose secret hashes to `secret_sha256`, revoked or not.
    pub async fn session_by_secret(
        &self,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<SessionRecord>, Error> {
        const OP: &str = "find session by secret";
        let row = mttx_sql::query(format!(
            "SELECT {SESSION_RECORD_COLUMNS} FROM sessions WHERE secret_sha256 = ?"
        ))
        .bind(secret_sha256.to_vec())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.as_ref()
            .map(|row| session_record_from_row(row, OP))
            .transpose()
    }

    pub async fn session_get(&self, id: &SessionId) -> Result<Option<SessionRecord>, Error> {
        const OP: &str = "get session";
        let row = mttx_sql::query(format!(
            "SELECT {SESSION_RECORD_COLUMNS} FROM sessions WHERE id = ?"
        ))
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        row.as_ref()
            .map(|row| session_record_from_row(row, OP))
            .transpose()
    }

    /// Replace a session's claims if `claims_checked_at` still equals `expected`. Returns whether it did.
    pub async fn session_refresh_claims(
        &self,
        id: &SessionId,
        expected: Timestamp,
        update: SessionClaimsUpdate,
    ) -> Result<bool, Error> {
        const OP: &str = "refresh session claims";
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
        .db(OP)?;
        Ok(result.rows_affected() == 1)
    }

    /// Revoke a session. Returns whether it was live.
    pub async fn session_revoke(&self, id: &SessionId, now: Timestamp) -> Result<bool, Error> {
        const OP: &str = "revoke session";
        let result = mttx_sql::query(
            "UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
        )
        .bind(now.to_sql_text())
        .bind(id.as_str())
        .execute(&self.pool)
        .await
        .db(OP)?;
        Ok(result.rows_affected() == 1)
    }

    /// The tenants whose access index holds any of `lookup_hashes`. Candidates only: callers evaluate each one in full.
    pub async fn tenant_grants_lookup(
        &self,
        lookup_hashes: &[[u8; 32]],
    ) -> Result<Vec<TenantId>, Error> {
        const OP: &str = "look up tenant grants";
        let mut tenants = BTreeSet::new();
        for hash in lookup_hashes {
            let rows: Vec<(String,)> =
                mttx_sql::query_as("SELECT tenant_id FROM tenant_grants WHERE lookup_hash = ?")
                    .bind(hash.to_vec())
                    .fetch_all(&self.pool)
                    .await
                    .db(OP)?;
            for (tenant,) in rows {
                tenants.insert(TenantId::parse(&tenant).db(OP)?);
            }
        }
        Ok(tenants.into_iter().collect())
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
        const OP: &str = "insert ephemeral value";
        let now_text = now.to_sql_text();
        let expires_text = expires_at.to_sql_text();
        let sql = format!(
            "SELECT expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
            self.pool.dialect().lock()
        );
        let mut tx = begin_tx(&self.pool, OP).await?;
        let existing: Option<(String,)> = mttx_sql::query_as(sql.as_str())
            .bind(kind)
            .bind(key)
            .fetch_optional(&mut tx)
            .await
            .db(OP)?;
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
                .db(OP)?;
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
                .db(OP)?;
                true
            }
        };
        tx.commit().await.db(OP)?;
        Ok(inserted)
    }

    /// The live value under `kind` and `key`, if any.
    pub async fn ephemeral_get(
        &self,
        kind: &str,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Vec<u8>>, Error> {
        const OP: &str = "get ephemeral value";
        let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(
            "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?",
        )
        .bind(kind)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .db(OP)?;
        Ok(match row {
            Some((value, expires)) if expires > now.to_sql_text() => {
                Some(value.unwrap_or_default())
            }
            _ => None,
        })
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
        const OP: &str = "update ephemeral value";
        let now_text = now.to_sql_text();
        let sql = format!(
            "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
            self.pool.dialect().lock()
        );
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(sql.as_str())
            .bind(kind)
            .bind(key)
            .fetch_optional(&mut tx)
            .await
            .db(OP)?;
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
                .await
                .db(OP)?;
                true
            }
            _ => false,
        };
        tx.commit().await.db(OP)?;
        Ok(swapped)
    }

    /// Atomically delete a live value and return it. Expired values are
    /// deleted and return `None`.
    pub async fn ephemeral_take(
        &self,
        kind: &str,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Vec<u8>>, Error> {
        const OP: &str = "take ephemeral value";
        let sql = format!(
            "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
            self.pool.dialect().lock()
        );
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(sql.as_str())
            .bind(kind)
            .bind(key)
            .fetch_optional(&mut tx)
            .await
            .db(OP)?;
        let taken = match row {
            Some((value, expires)) => {
                mttx_sql::query("DELETE FROM ephemeral_values WHERE kind = ? AND `key` = ?")
                    .bind(kind)
                    .bind(key)
                    .execute(&mut tx)
                    .await
                    .db(OP)?;
                (expires > now.to_sql_text()).then(|| value.unwrap_or_default())
            }
            None => None,
        };
        tx.commit().await.db(OP)?;
        Ok(taken)
    }

    /// Delete a live value only if its SHA-256 is `expected_sha256`.
    pub async fn ephemeral_take_if(
        &self,
        kind: &str,
        key: &str,
        expected_sha256: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        const OP: &str = "take ephemeral value if unchanged";
        let now_text = now.to_sql_text();
        let sql = format!(
            "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
            self.pool.dialect().lock()
        );
        let mut tx = begin_tx(&self.pool, OP).await?;
        let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query_as(sql.as_str())
            .bind(kind)
            .bind(key)
            .fetch_optional(&mut tx)
            .await
            .db(OP)?;
        let taken = match row {
            Some((Some(current), expires))
                if expires > now_text && Sha256::from_bytes(&current) == *expected_sha256 =>
            {
                mttx_sql::query("DELETE FROM ephemeral_values WHERE kind = ? AND `key` = ?")
                    .bind(kind)
                    .bind(key)
                    .execute(&mut tx)
                    .await
                    .db(OP)?;
                true
            }
            _ => false,
        };
        tx.commit().await.db(OP)?;
        Ok(taken)
    }
}

pub(super) async fn backend_lease_acquire(
    pool: &Pool,
    name: &str,
    holder: &str,
    now: Timestamp,
    expires_at: Timestamp,
) -> Result<bool, Error> {
    const OP: &str = "acquire depot lease";
    let now_text = now.to_sql_text();
    let expires_text = expires_at.to_sql_text();
    let insert = format!(
        "INSERT INTO depot_leases (name, holder, expires_at) VALUES (?, ?, ?){}",
        pool.dialect().insert_ignore("name", "name")
    );
    let mut tx = pool.begin().await.db(OP)?;
    let inserted = mttx_sql::query(insert.as_str())
        .bind(name)
        .bind(holder)
        .bind(&expires_text)
        .execute(&mut tx)
        .await
        .db(OP)?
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
        .await
        .db(OP)?
        .rows_affected();
        if updated > 0 {
            true
        } else {
            let existing: Option<(String,)> =
                mttx_sql::query_as("SELECT holder FROM depot_leases WHERE name = ?")
                    .bind(name)
                    .fetch_optional(&mut tx)
                    .await
                    .db(OP)?;
            matches!(existing, Some((existing_holder,)) if existing_holder.as_str() == holder)
        }
    };
    if acquired {
        tx.commit().await.db(OP)?;
    } else {
        drop(tx);
    }
    Ok(acquired)
}
