use super::*;

impl Depot {
    /// Record an uploaded file in the tenant's `files` table.
    pub async fn file_record(&self, tenant: &TenantId, file: &FileInfo) -> Result<(), Error> {
        backend_file_record(&self.pool, self.clock.as_ref(), tenant, file).await
    }

    /// Hashes not present in the tenant's `files` table.
    pub async fn missing_files(
        &self,
        tenant: &TenantId,
        hashes: &[Sha256],
    ) -> Result<Vec<Sha256>, Error> {
        const OP: &str = "find missing files";
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT sha256 FROM files WHERE tenant_id = ? AND sha256 IN ({})",
            placeholders(hashes.len())
        );
        let mut query = mttx_sql::query_scalar::<String>(sql.as_str()).bind(tenant.as_str());
        for hash in hashes {
            query = query.bind(hash.as_hex());
        }
        let present: Vec<String> = query.fetch_all(&self.pool).await.db(OP)?;
        let present: BTreeSet<String> = present.into_iter().collect();
        Ok(hashes
            .iter()
            .filter(|hash| !present.contains(hash.as_hex()))
            .cloned()
            .collect())
    }
}

pub(super) async fn backend_file_record(
    pool: &Pool,
    clock: &dyn Clock,
    tenant: &TenantId,
    file: &FileInfo,
) -> Result<(), Error> {
    const OP: &str = "record file";
    let size = i64::try_from(file.size)
        .map_err(|_| data_error(OP, format!("file size {} is too large", file.size)))?;
    let sql = format!(
        "INSERT INTO files (tenant_id, sha256, size, created_at)
         VALUES (?, ?, ?, ?){}",
        pool.dialect().insert_ignore("tenant_id, sha256", "sha256")
    );
    mttx_sql::query(sql.as_str())
        .bind(tenant.as_str())
        .bind(file.sha256.as_hex())
        .bind(size)
        .bind(clock.now().to_sql_text())
        .execute(pool)
        .await
        .db(OP)?;
    Ok(())
}
