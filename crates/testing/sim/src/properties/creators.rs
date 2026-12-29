//! Tenant creation: a tenant exists only if a creator the server trusts
//! created it, and the server records that creator.

use crate::state::Env;
use mttx_api_backend::identity::creation::SETUP_SECRET_PROVIDER;

use crate::access::operator_subject;
use crate::reply::Failure;
use crate::tenant::model::CreatedBy;

/// Every tenant the depot holds, deleted or not, was created with a credential
/// the world's server trusts, and is recorded as created by its creator: the operator's setup secret by its hash, or a Mattrax account through
/// the `mattrax` identity.
pub(crate) async fn check_creators(env: &Env) -> Result<(), Failure> {
    let tenants = env
        .shared
        .depot
        .tenant_list(true)
        .await
        .map_err(|error| Failure::new("setup", error.to_string()))?;
    let secret = operator_subject();
    let account = env
        .replicas
        .iter()
        .find_map(|replica| replica.state.mattrax_identity())
        .unwrap_or_default();
    for stored in tenants {
        let id = stored.id.as_str();
        let expected = if env.sign_in.is_home(id) {
            CreatedBy::Secret
        } else {
            match env
                .tenants
                .iter()
                .position(|tenant| tenant.id.as_str() == id && !tenant.purged)
            {
                Some(index) => env.tenants.at(index).created_by,
                None => {
                    return Err(Failure::new(
                        "tenant-creators",
                        format!("tenant {id} exists, but no trusted creator made it"),
                    ));
                }
            }
        };
        let recorded = env
            .shared
            .depot
            .tenant_record(&stored.id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.created_by);
        let (provider, subject) = match expected {
            CreatedBy::Secret => (SETUP_SECRET_PROVIDER.to_owned(), secret.clone()),
            CreatedBy::Account(actor) => (account.clone(), actor.email().to_string()),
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
