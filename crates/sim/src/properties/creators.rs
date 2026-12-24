//! Tenant creation: a tenant exists only if a creator the server trusts
//! created it with a valid grant, and the server records that creator.

use mttx_api_backend::creation::CREATOR_KEY_PROVIDER;
use mttx_domain::TenantId;

use crate::creators::{CreatedBy, CreatorKey};
use crate::world::{Failure, PUBLIC_URL, SERVICES_URL, World};

impl World {
    /// Every tenant the depot holds, deleted or not, was created by a grant
    /// the world's server trusts, and is recorded as created by that grant's
    /// creator: the operator's key by its key ID, or a Mattrax account through
    /// the `mattrax` identity.
    pub(super) async fn check_creators(&self) -> Result<(), Failure> {
        let ids: Vec<(String,)> = mttx_sql::query_as("SELECT id FROM tenants ORDER BY id")
            .fetch_all(self.sqlite.pool())
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let key = CreatorKey::operator().id();
        let account = mttx_config_schema::oidc_identity(SERVICES_URL, PUBLIC_URL);
        for (id,) in ids {
            let expected = if self.home.as_deref() == Some(id.as_str()) {
                CreatedBy::Key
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
                            format!("tenant {id} exists, but no trusted creation grant made it"),
                        ));
                    }
                }
            };
            let tenant = TenantId::parse(&id)
                .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
            let recorded = self
                .shared
                .depot
                .tenant_created_by(&tenant)
                .await
                .map_err(|error| Failure::new("setup", error.to_string()))?;
            let (provider, subject) = match expected {
                CreatedBy::Key => (CREATOR_KEY_PROVIDER.to_owned(), key.clone()),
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
