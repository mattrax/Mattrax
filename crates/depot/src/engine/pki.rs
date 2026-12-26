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
        const OP: &str = "insert PKI state";
        backend_pki_state_insert_if_absent(&self.pool, key, value, now).await?;
        let stored: Option<(String,)> =
            mttx_sql::query_as("SELECT value FROM pki_state WHERE `key` = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        stored
            .map(|(value,)| value)
            .ok_or_else(|| data_error(OP, "the inserted value is missing".to_owned()))
    }

    pub async fn pki_state_get(&self, key: &str) -> Result<Option<PkiStateRecord>, Error> {
        const OP: &str = "get PKI state";
        let row: Option<(String, String, String)> =
            mttx_sql::query_as("SELECT `key`, value, updated_at FROM pki_state WHERE `key` = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .db(OP)?;
        match row {
            Some((key, value, updated_at)) => Ok(Some(PkiStateRecord {
                key,
                value,
                updated_at: decode_ts(&updated_at, OP)?,
            })),
            None => Ok(None),
        }
    }
}

pub(super) async fn backend_pki_state_insert_if_absent(
    pool: &Pool,
    key: &str,
    value: &str,
    now: Timestamp,
) -> Result<(), Error> {
    const OP: &str = "insert PKI state";
    let sql = format!(
        "INSERT INTO pki_state (`key`, value, updated_at) VALUES (?, ?, ?){}",
        pool.dialect().insert_ignore("`key`", "value")
    );
    mttx_sql::query(sql.as_str())
        .bind(key)
        .bind(value)
        .bind(now.to_sql_text())
        .execute(pool)
        .await
        .db(OP)?;
    Ok(())
}

pub(super) async fn backend_pki_state_put(
    pool: &Pool,
    key: &str,
    value: &str,
    now: Timestamp,
) -> Result<(), Error> {
    const OP: &str = "put PKI state";
    let sql = format!(
        "INSERT INTO pki_state (`key`, value, updated_at) VALUES (?, ?, ?){}",
        pool.dialect().upsert("`key`", &["value", "updated_at"])
    );
    mttx_sql::query(sql.as_str())
        .bind(key)
        .bind(value)
        .bind(now.to_sql_text())
        .execute(pool)
        .await
        .db(OP)?;
    Ok(())
}
