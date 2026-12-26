use super::*;

impl Depot {
    pub async fn pki_state_put(&self, key: &str, value: &str) -> Result<(), Error> {
        op("put PKI state", async {
            let sql = format!(
                "INSERT INTO pki_state (`key`, value) VALUES (?, ?){}",
                self.pool.dialect().upsert("`key`", &["value"])
            );
            mttx_sql::query(sql.as_str())
                .bind(key)
                .bind(value)
                .execute(&self.pool)
                .await?;
            Ok(())
        })
        .await
    }

    /// Stores `value` under `key` unless a value is already there, and returns the
    /// stored value. Racing replicas all get the first value written.
    pub async fn pki_state_insert_if_absent(
        &self,
        key: &str,
        value: &str,
    ) -> Result<String, Error> {
        op("insert PKI state", async {
            let sql = format!(
                "INSERT INTO pki_state (`key`, value) VALUES (?, ?){}",
                self.pool.dialect().insert_ignore("`key`", "value")
            );
            mttx_sql::query(sql.as_str())
                .bind(key)
                .bind(value)
                .execute(&self.pool)
                .await?;
            let stored: Option<(String,)> =
                mttx_sql::query("SELECT value FROM pki_state WHERE `key` = ?")
                    .bind(key)
                    .fetch_optional(&self.pool)
                    .await?;
            stored
                .map(|(value,)| value)
                .ok_or_else(|| Error::data("the inserted value is missing"))
        })
        .await
    }

    pub async fn pki_state_get(&self, key: &str) -> Result<Option<String>, Error> {
        op("get PKI state", async {
            let row: Option<(String,)> =
                mttx_sql::query("SELECT value FROM pki_state WHERE `key` = ?")
                    .bind(key)
                    .fetch_optional(&self.pool)
                    .await?;
            Ok(row.map(|(value,)| value))
        })
        .await
    }
}
