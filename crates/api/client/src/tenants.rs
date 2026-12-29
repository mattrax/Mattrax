//! The tenants a person can reach on a server, across every session stored
//! there and the Mattrax account.

use mttx_api::{ListState, ListTenantsQuery, TenantEntry, TenantList};
use mttx_config_schema::ProviderIdentity;

use crate::error::Error;
use crate::host::context::Context;
use crate::host::credentials::{Credentials, StoredCredential};
use crate::remote::client::Client;
use crate::remote::transport::normalise_server;
use crate::select::{account_credential, mattrax_identity};

/// Merges tenant lists: one entry per tenant ID, with every list's
/// permissions in it, in the order the tenants first appear.
pub fn merge(lists: impl IntoIterator<Item = TenantList>) -> TenantList {
    let mut items: Vec<TenantEntry> = Vec::new();
    for entry in lists.into_iter().flat_map(|list| list.items) {
        match items
            .iter_mut()
            .find(|seen| seen.tenant.id == entry.tenant.id)
        {
            Some(seen) => seen.permissions.extend(entry.permissions),
            None => items.push(entry),
        }
    }
    for entry in &mut items {
        entry.permissions.sort();
        entry.permissions.dedup();
    }
    TenantList { items }
}

/// What listing across sessions found.
#[derive(Debug)]
pub struct Listed {
    pub list: TenantList,
    /// Sessions that couldn't list, by provider identity, and why.
    pub skipped: Vec<(ProviderIdentity, Error)>,
}

/// Lists the tenants every stored session on `server` can reach, and those
/// the Mattrax account can reach through `mattrax` when Cloud Services is on
/// there, in place of a stored session through `mattrax`. A token from the
/// environment or CI lists only its own.
pub async fn list_all(context: &Context, server: &str, state: ListState) -> Result<Listed, Error> {
    let server = normalise_server(server);
    if context.oidc_token.is_some() || context.github_oidc.is_some() {
        let list = Client::new(&server, context.clone())
            .list_tenants(ListTenantsQuery { state: Some(state) })
            .await?;
        return Ok(Listed {
            list,
            skipped: Vec::new(),
        });
    }
    let mut skipped = Vec::new();
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let mattrax = match &credentials.account {
        Some(account) => mattrax_identity(context, &server)
            .await?
            .filter(|identity| identity.audience_for(&account.services_url).is_some()),
        None => None,
    };
    let mut sessions: Vec<(ProviderIdentity, StoredCredential)> = credentials
        .sessions(&server)
        .filter(|(identity, _)| mattrax.as_ref() != Some(identity))
        .map(|(identity, credential)| (identity.clone(), credential.clone()))
        .collect();
    if let Some(identity) = &mattrax {
        match account_credential(context, &server, identity).await {
            Ok(credential) => sessions.push((identity.clone(), credential)),
            Err(error) => skipped.push((identity.clone(), error)),
        }
    }
    if sessions.is_empty() && skipped.is_empty() {
        return Err(Error::NotSignedIn { server });
    }
    let mut lists = Vec::new();
    for (identity, credential) in sessions {
        let listed = Client::with_credential(
            &server,
            context.clone(),
            Some((identity.clone(), credential)),
        )
        .list_tenants(ListTenantsQuery { state: Some(state) })
        .await;
        match listed {
            Ok(list) => lists.push(list),
            Err(error) => skipped.push((identity, error)),
        }
    }
    Ok(Listed {
        list: merge(lists),
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use mttx_domain::{Tenant, TenantId, Timestamp};

    use super::*;

    const IDS: [&str; 3] = [
        "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV",
        "tnt_01BX5ZZKBKACTAV9WEVGEMMVRZ",
        "tnt_01CX5ZZKBKACTAV9WEVGEMMVRZ",
    ];
    const PERMISSIONS: [&str; 4] = [
        "deployments:approve",
        "devices:read",
        "devices:manage",
        "secrets:write",
    ];

    fn entry(tenant: u8, permissions: u8) -> TenantEntry {
        TenantEntry {
            tenant: Tenant {
                id: TenantId::parse(IDS[usize::from(tenant) % IDS.len()])
                    .unwrap_or_else(|_| unreachable!("the test IDs are valid")),
                name: "Acme".to_owned(),
                domain: None,
                management_host: None,
                created_at: Timestamp::from_unix_timestamp(1)
                    .unwrap_or_else(|_| unreachable!("1 is a valid timestamp")),
                active_deployment: None,
                deleted_at: None,
                restore_by: None,
            },
            permissions: PERMISSIONS
                .iter()
                .enumerate()
                .filter(|(index, _)| permissions & (1 << index) != 0)
                .map(|(_, permission)| (*permission).to_owned())
                .collect(),
        }
    }

    #[tear_pbt::test]
    fn merging_keeps_each_tenant_once_with_every_permission(lists: Vec<Vec<(u8, u8)>>) {
        let lists: Vec<TenantList> = lists
            .into_iter()
            .map(|items| TenantList {
                items: items
                    .into_iter()
                    .map(|(tenant, permissions)| entry(tenant, permissions))
                    .collect(),
            })
            .collect();
        let mut expected: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for entry in lists.iter().flat_map(|list| &list.items) {
            expected
                .entry(entry.tenant.id.to_string())
                .or_default()
                .extend(entry.permissions.iter().cloned());
        }
        let merged = merge(lists);
        let ids: Vec<String> = merged
            .items
            .iter()
            .map(|entry| entry.tenant.id.to_string())
            .collect();
        let unique: BTreeSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
        let got: BTreeMap<String, BTreeSet<String>> = merged
            .items
            .into_iter()
            .map(|entry| {
                (
                    entry.tenant.id.to_string(),
                    entry.permissions.into_iter().collect(),
                )
            })
            .collect();
        assert_eq!(got, expected);
    }
}
