use super::*;
use mttx_authz::{Grant, Purge, Server, System};

impl Depot {
    /// Delete every value that has expired at `now`. Returns the number of
    /// rows deleted.
    pub async fn ephemeral_purge(
        &self,
        _grant: &Grant<Purge, Server, System>,
        now: Timestamp,
    ) -> Result<u64, Error> {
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
