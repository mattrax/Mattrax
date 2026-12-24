//! The tenants a person can reach on a server, across every session stored
//! there and the Mattrax account.

use std::collections::{BTreeMap, BTreeSet};

use mttx_api::{TenantEntry, TenantList};

use crate::client::{Client, normalise_server};
use crate::context::Context;
use crate::credentials::Credentials;
use crate::dpop::KeyStore;
use crate::error::Error;
use crate::select::{account_serves, exchange_account, mattrax_identity};

/// Merges tenant lists: one entry per tenant ID, with every list's
/// permissions in it, in the order the tenants first appear.
pub fn merge(lists: impl IntoIterator<Item = TenantList>) -> TenantList {
    let mut order = Vec::new();
    let mut merged: BTreeMap<String, (TenantEntry, BTreeSet<String>)> = BTreeMap::new();
    for entry in lists.into_iter().flat_map(|list| list.items) {
        let id = entry.tenant.id.to_string();
        let permissions = entry.permissions.iter().cloned();
        match merged.get_mut(&id) {
            Some((_, seen)) => seen.extend(permissions),
            None => {
                order.push(id.clone());
                let seen = permissions.collect();
                merged.insert(id, (entry, seen));
            }
        }
    }
    TenantList {
        items: order
            .into_iter()
            .filter_map(|id| merged.remove(&id))
            .map(|(mut entry, permissions)| {
                entry.permissions = permissions.into_iter().collect();
                entry
            })
            .collect(),
    }
}

/// What listing across sessions found.
#[derive(Debug)]
pub struct Listed {
    pub list: TenantList,
    /// Sessions that couldn't list, by provider identity, and why.
    pub skipped: Vec<(String, Error)>,
}

/// Lists the tenants every stored session on `server` can reach, and those
/// the Mattrax account can reach through `mattrax` when Cloud Services is on
/// there. A token from the environment or CI lists only its own.
pub async fn list_all(
    context: &Context,
    server: &str,
    deleted: bool,
    keys: KeyStore,
) -> Result<Listed, Error> {
    let server = normalise_server(server);
    if context.oidc_token.is_some() || context.github_oidc.is_some() {
        let list = Client::new(&server, context.clone())
            .list_tenants(deleted)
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
            .filter(|identity| account_serves(identity, &account.services_url, &server)),
        None => None,
    };
    if let Some(identity) = &mattrax
        && credentials.get(&server, identity).is_none()
        && let Err(error) = exchange_account(context, &server, identity, keys).await
    {
        skipped.push((identity.clone(), error));
    }
    let credentials = Credentials::load(context).map_err(Error::Credentials)?;
    let sessions: Vec<_> = credentials.sessions(&server).cloned().collect();
    if sessions.is_empty() && skipped.is_empty() {
        return Err(Error::NotSignedIn { server });
    }
    let mut lists = Vec::new();
    for credential in sessions {
        let identity = credential.provider.clone();
        let client = Client::with_credential(&server, context.clone(), Some(credential));
        let listed = match client.list_tenants(deleted).await {
            Err(error) if error.is_session_expired() && mattrax.as_ref() == Some(&identity) => {
                match exchange_account(context, &server, &identity, keys).await {
                    Ok(credential) => {
                        Client::with_credential(&server, context.clone(), Some(credential))
                            .list_tenants(deleted)
                            .await
                    }
                    Err(error) => Err(error),
                }
            }
            other => other,
        };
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
