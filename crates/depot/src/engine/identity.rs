use super::*;

pub(super) async fn replace_grant_rows(
    tx: &mut Transaction,
    tenant: &TenantId,
    grants: &[[u8; 32]],
) -> Result<(), Error> {
    mttx_sql::query("DELETE FROM tenant_grants WHERE tenant_id = ?")
        .bind(tenant)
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
        query = query.bind(tenant).bind(hash.to_vec());
    }
    query.execute(&mut *tx).await?;
    Ok(())
}

impl Depot {
    /// Create a session. Its `secret_sha256` is unique.
    pub async fn session_create(&self, session: NewSession) -> Result<(), Error> {
        op("create session", async {
        let secret = session.secret_sha256.to_vec();
        mttx_sql::query(
            "INSERT INTO sessions (id, secret_sha256, jkt, provider, origin, subject, email, claims, claims_checked_at, idp_refresh_token, created_at, revoked_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)",
        )
        .bind(session.id)
        .bind(secret)
        .bind(session.jkt)
        .bind(session.provider)
        .bind(session.origin)
        .bind(session.subject)
        .bind(session.email.map(|email| email.as_str().to_owned()))
        .bind(session.claims)
        .bind(session.claims_checked_at)
        .bind(session.idp_refresh_token)
        .bind(session.created_at)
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
            mttx_sql::query(format!(
                "SELECT {} FROM sessions WHERE secret_sha256 = ?",
                SessionRecord::COLUMNS
            ))
            .bind(secret_sha256.to_vec())
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::from)
        })
        .await
    }

    pub async fn session_get(&self, id: &SessionId) -> Result<Option<SessionRecord>, Error> {
        op("get session", async {
            mttx_sql::query(format!(
                "SELECT {} FROM sessions WHERE id = ?",
                SessionRecord::COLUMNS
            ))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::from)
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
        .bind(update.claims_checked_at)
        .bind(update.idp_refresh_token)
        .bind(id)
        .bind(expected)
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
            .bind(now)
            .bind(id)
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
                    mttx_sql::query("SELECT tenant_id FROM tenant_grants WHERE lookup_hash = ?")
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

    /// Writes `write` (`None` deletes) when the live value under `kind` and `key`
    /// satisfies `expect`, and returns whether it did. A value whose `expires_at` is
    /// not after `now` counts as absent.
    pub async fn ephemeral_put(
        &self,
        kind: &str,
        key: &str,
        expect: Expect<'_>,
        write: Option<(&[u8], Timestamp)>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        op("put ephemeral value", async {
            match (expect, write) {
                (Expect::Any, Some((value, expires_at))) => {
                    let sql = format!(
                        "INSERT INTO ephemeral_values (kind, `key`, value, expires_at) VALUES (?, ?, ?, ?){}",
                        self.pool.dialect().upsert("kind, `key`", &["value", "expires_at"])
                    );
                    mttx_sql::query(sql.as_str())
                        .bind(kind)
                        .bind(key)
                        .bind(value)
                        .bind(expires_at)
                        .execute(&self.pool)
                        .await?;
                    Ok(true)
                }
                (Expect::Absent, Some((value, expires_at))) => {
                    let sql = format!(
                        "INSERT INTO ephemeral_values (kind, `key`, value, expires_at) VALUES (?, ?, ?, ?){}",
                        self.pool.dialect().insert_ignore("kind, `key`", "kind")
                    );
                    let mut tx = begin_tx(&self.pool).await?;
                    let inserted = mttx_sql::query(sql.as_str())
                        .bind(kind)
                        .bind(key)
                        .bind(value)
                        .bind(expires_at)
                        .execute(&mut tx)
                        .await?
                        .rows_affected();
                    let claimed = inserted == 1
                        || mttx_sql::query(
                            "UPDATE ephemeral_values SET value = ?, expires_at = ? WHERE kind = ? AND `key` = ? AND expires_at <= ?",
                        )
                        .bind(value)
                        .bind(expires_at)
                        .bind(kind)
                        .bind(key)
                        .bind(now)
                        .execute(&mut tx)
                        .await?
                        .rows_affected()
                            == 1;
                    tx.commit().await?;
                    Ok(claimed)
                }
                (expect, write) => {
                    let sql = format!(
                        "SELECT value, expires_at FROM ephemeral_values WHERE kind = ? AND `key` = ?{}",
                        self.pool.dialect().lock()
                    );
                    let mut tx = begin_tx(&self.pool).await?;
                    let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query(sql.as_str())
                        .bind(kind)
                        .bind(key)
                        .fetch_optional(&mut tx)
                        .await?;
                    let live = row.and_then(|(value, expires)| {
                        (expires > now.to_sql_text()).then(|| value.unwrap_or_default())
                    });
                    let holds = match expect {
                        Expect::Absent => live.is_none(),
                        Expect::Unchanged(bytes) => live.as_deref() == Some(bytes),
                        Expect::Any => true,
                    };
                    if holds {
                        match write {
                            Some((value, expires_at)) => {
                                mttx_sql::query(
                                    "UPDATE ephemeral_values SET value = ?, expires_at = ? WHERE kind = ? AND `key` = ?",
                                )
                                .bind(value)
                                .bind(expires_at)
                                .bind(kind)
                                .bind(key)
                                .execute(&mut tx)
                                .await?;
                            }
                            None => {
                                mttx_sql::query("DELETE FROM ephemeral_values WHERE kind = ? AND `key` = ?")
                                    .bind(kind)
                                    .bind(key)
                                    .execute(&mut tx)
                                    .await?;
                            }
                        }
                    }
                    tx.commit().await?;
                    Ok(holds)
                }
            }
        })
        .await
    }
    /// The live value under `kind` and `key`, if any.
    pub async fn ephemeral_get(
        &self,
        kind: &str,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Vec<u8>>, Error> {
        op("get ephemeral value", async {
            let row: Option<(Option<Vec<u8>>, String)> = mttx_sql::query(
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

    /// Deletes the live value under `kind` and `key` and returns it. Returns `None`
    /// when no live value exists or another writer changed it first.
    pub async fn ephemeral_take(
        &self,
        kind: &str,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Some(value) = self.ephemeral_get(kind, key, now).await? else {
            return Ok(None);
        };
        let taken = self
            .ephemeral_put(kind, key, Expect::Unchanged(&value), None, now)
            .await?;
        Ok(taken.then_some(value))
    }
}
