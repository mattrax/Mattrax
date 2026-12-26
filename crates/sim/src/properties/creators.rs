//! Tenant creation: a tenant exists only if a creator the server trusts
//! created it, and the server records that creator.

use mttx_api_backend::creation::SETUP_SECRET_PROVIDER;
use mttx_domain::TenantId;

use crate::creators::{CreatedBy, operator_subject};
use crate::world::{Failure, World};

impl World {
    /// Every tenant the depot holds, deleted or not, was created with a credential
    /// the world's server trusts, and is recorded as created by its creator: the operator's setup secret by its hash, or a Mattrax account through
    /// the `mattrax` identity.
    pub(super) async fn check_creators(&self) -> Result<(), Failure> {
        let ids: Vec<(String,)> = mttx_sql::query("SELECT id FROM tenants ORDER BY id")
            .fetch_all(self.sqlite.pool())
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let secret = operator_subject();
        let account = self
            .replicas
            .iter()
            .find_map(|replica| replica.state.mattrax_identity())
            .unwrap_or_default();
        for (id,) in ids {
            let expected = if self.home.as_ref().map(TenantId::as_str) == Some(id.as_str()) {
                CreatedBy::Secret
            } else {
                match self
                    .tenants
                    .iter()
                    .find(|tenant| tenant.id == id && !tenant.purged)
                {
                    Some(tenant) => tenant.created_by,
                    None => {
                        return Err(Failure::new(
                            "tenant-creators",
                            format!("tenant {id} exists, but no trusted creator made it"),
                        ));
                    }
                }
            };
            let tenant = TenantId::parse(&id)
                .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
            let recorded = self
                .shared
                .depot
                .tenant_record(&tenant)
                .await
                .map_err(|error| Failure::new("setup", error.to_string()))?
                .map(|record| record.created_by);
            let (provider, subject) = match expected {
                CreatedBy::Secret => (SETUP_SECRET_PROVIDER.to_owned(), secret.clone()),
                CreatedBy::Account(actor) => (account.clone(), actor.email()),
            };
            if recorded
                .as_ref()
                .is_none_or(|actor| actor.provider != provider || actor.subject != subject)
            {
                return Err(Failure::new(
                    "tenant-creators",
                    format!(
                        "tenant {id} records its creator as {recorded:?}, but {provider} {subject} created it"
                    ),
                ));
            }
        }
        Ok(())
    }
}
