use super::*;

impl Depot {
    pub async fn pki_state_put(&self, key: &str, value: &str, now: Timestamp) -> Result<(), Error> {
        backend_pki_state_put(&self.pool, key, value, now).await
    }

    /// Stores `value` under `key` unless a value is already there, and returns the
    /// stored value. Racing replicas all get the first value written.
    pub async fn pki_state_insert_if_absent(
        &self,
        key: &str,
        value: &str,
        now: Timestamp,
    ) -> Result<String, Error> {
        op("insert PKI state", async {
            backend_pki_state_insert_if_absent(&self.pool, key, value, now).await?;
            let stored: Option<(String,)> =
                mttx_sql::query_as("SELECT value FROM pki_state WHERE `key` = ?")
                    .bind(key)
                    .fetch_optional(&self.pool)
                    .await?;
            stored
                .map(|(value,)| value)
                .ok_or_else(|| Error::data("the inserted value is missing"))
        })
        .await
    }

    pub async fn pki_state_get(&self, key: &str) -> Result<Option<PkiStateRecord>, Error> {
        op("get PKI state", async {
            let row: Option<(String, String, String)> = mttx_sql::query_as(
                "SELECT `key`, value, updated_at FROM pki_state WHERE `key` = ?",
            )
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
            match row {
                Some((key, value, updated_at)) => Ok(Some(PkiStateRecord {
                    key,
                    value,
                    updated_at: decode_ts(&updated_at)?,
                })),
                None => Ok(None),
            }
        })
        .await
    }
}

pub(super) async fn backend_pki_state_insert_if_absent(
    pool: &Pool,
    key: &str,
    value: &str,
    now: Timestamp,
) -> Result<(), Error> {
    op("insert PKI state", async {
        let sql = format!(
            "INSERT INTO pki_state (`key`, value, updated_at) VALUES (?, ?, ?){}",
            pool.dialect().insert_ignore("`key`", "value")
        );
        mttx_sql::query(sql.as_str())
            .bind(key)
            .bind(value)
            .bind(now.to_sql_text())
            .execute(pool)
            .await?;
        Ok(())
    })
    .await
}

pub(super) async fn backend_pki_state_put(
    pool: &Pool,
    key: &str,
    value: &str,
    now: Timestamp,
) -> Result<(), Error> {
    op("put PKI state", async {
        let sql = format!(
            "INSERT INTO pki_state (`key`, value, updated_at) VALUES (?, ?, ?){}",
            pool.dialect().upsert("`key`", &["value", "updated_at"])
        );
        mttx_sql::query(sql.as_str())
            .bind(key)
            .bind(value)
            .bind(now.to_sql_text())
            .execute(pool)
            .await?;
        Ok(())
    })
    .await
}
