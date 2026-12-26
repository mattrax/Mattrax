use super::*;

impl Depot {
    /// Delete revoked sessions and sessions whose claims were checked before `claims_checked_before`.
    pub async fn session_purge(&self, claims_checked_before: Timestamp) -> Result<u64, Error> {
        op("purge sessions", async {
            let result = mttx_sql::query(
                "DELETE FROM sessions WHERE revoked_at IS NOT NULL OR claims_checked_at < ?",
            )
            .bind(claims_checked_before)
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
                .bind(now)
                .execute(&self.pool)
                .await?;
            Ok(result.rows_affected())
        })
        .await
    }
}
