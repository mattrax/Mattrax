use super::*;

impl Depot {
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

    /// Every live value under `kind`, with its key.
    pub async fn ephemeral_list(
        &self,
        kind: &str,
        now: Timestamp,
    ) -> Result<Vec<(String, Vec<u8>)>, Error> {
        op("list ephemeral values", async {
            let rows: Vec<(String, Option<Vec<u8>>)> = mttx_sql::query(
                "SELECT `key`, value FROM ephemeral_values WHERE kind = ? AND expires_at > ? ORDER BY `key`",
            )
            .bind(kind)
            .bind(now.to_sql_text())
            .fetch_all(&self.pool)
            .await?;
            Ok(rows
                .into_iter()
                .map(|(key, value)| (key, value.unwrap_or_default()))
                .collect())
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
