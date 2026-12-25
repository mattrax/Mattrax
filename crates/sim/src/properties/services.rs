//! Cloud Services and the server's connection to it. Checked after every
//! step: an account sees exactly the tenants whose last published access
//! matches it (by email domain only once the origin is confirmed), Cloud
//! Services never sends a self-hosted server a limit and the server never
//! stores one, every stored limit is the one Cloud Services sent with its
//! version, a purged tenant has no live subscription, and billing happens
//! only on the server's word or, while it is disconnected, on its last
//! published access. Checked after healing: a connected server's
//! published access, as Cloud Services holds it, is the server's own, and
//! its enrollment limits are Cloud Services'.

use std::collections::{BTreeMap, BTreeSet};

use mttx_services_sdk::{Limits, Narrowing, PublishedEntry, account_permissions};

use crate::actions::{Actor, Role};
use crate::cloud::BILLING_PERMISSION;
use crate::services::{BillingBasis, account};
use crate::world::{Failure, Provider, ServicesMode, World};

impl World {
    /// The properties checked after every step.
    pub(crate) async fn check_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        self.check_account_view()?;
        self.check_self_hosted_limits().await?;
        self.check_limit_versions().await?;
        self.check_purge_ends_billing()?;
        let connected = self.services.fake.cloud().connected_replicas();
        let replicas: BTreeSet<usize> = (0..self.replicas.len())
            .filter(|replica| self.replicas[*replica].state.services_enabled())
            .collect();
        if !replicas.is_empty() && connected.is_superset(&replicas) {
            self.coverage.insert("services-connected");
        } else if !connected.is_empty() {
            self.coverage.insert("services-partly-connected");
        }
        Ok(())
    }

    /// An account sees a tenant on mattrax.app exactly when the access its
    /// server last published matches the account, with the permissions those
    /// entries give.
    fn check_account_view(&self) -> Result<(), Failure> {
        let cloud = self.services.fake.cloud();
        let Some(key) = cloud.server_key.clone() else {
            return Ok(());
        };
        let published = cloud.published.get(&key).cloned().unwrap_or_default();
        for actor in Actor::ALL {
            let account = account(&actor.email());
            let seen: BTreeMap<String, BTreeSet<String>> = cloud
                .access_for(&account)
                .into_iter()
                .filter(|((owner, _), _)| *owner == key)
                .map(|((_, tenant), permissions)| (tenant, permissions))
                .collect();
            let confirmed = cloud
                .servers
                .get(&key)
                .is_some_and(|server| server.confirmed);
            let expected: BTreeMap<String, BTreeSet<String>> = published
                .iter()
                .map(|tenant| {
                    let access: Vec<PublishedEntry> = tenant
                        .access
                        .iter()
                        .filter(|entry| {
                            confirmed || !matches!(entry.narrowing, Narrowing::EmailDomain(_))
                        })
                        .cloned()
                        .collect();
                    (tenant.id.as_str().to_owned(), access)
                })
                .filter(|(_, access)| access.iter().any(|entry| entry.matches(&account)))
                .map(|(tenant, access)| (tenant, account_permissions(&access, &account)))
                .collect();
            if seen != expected {
                return Err(Failure::new(
                    "cloud-account-view",
                    format!(
                        "{actor:?} sees {seen:?} on mattrax.app, but the last published access gives {expected:?}"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The limits the server stores, if any.
    async fn stored_limits(&self) -> Result<Option<Limits>, Failure> {
        let fail = |error: String| Failure::new("setup", error);
        let stored = self
            .shared
            .depot
            .pki_state_get(mttx_api_backend::services::LIMITS_STATE)
            .await
            .map_err(|error| fail(error.to_string()))?;
        stored
            .map(|record| {
                serde_json::from_str(&record.value).map_err(|error| fail(error.to_string()))
            })
            .transpose()
    }

    /// Cloud Services never sends a self-hosted server a limit, so none of its
    /// tenants is limited.
    async fn check_self_hosted_limits(&self) -> Result<(), Failure> {
        let sent: Vec<(String, Limits)> = {
            let cloud = self.services.fake.cloud();
            cloud
                .limits_sent
                .iter()
                .filter(|(key, limits)| !cloud.hosted(key) && limits.limit.is_some())
                .cloned()
                .collect()
        };
        if let Some((key, limits)) = sent.first() {
            return Err(Failure::new(
                "self-hosted-no-limit",
                format!("Cloud Services sent self-hosted server {key} {limits:?}"),
            ));
        }
        if self.config().services == ServicesMode::SelfHosted
            && let Some(stored) = self.stored_limits().await?
            && stored.limit.is_some()
        {
            return Err(Failure::new(
                "self-hosted-no-limit",
                format!("a self-hosted server stores {stored:?}"),
            ));
        }
        Ok(())
    }

    /// The stored limits are the ones Cloud Services sent with their version:
    /// a stale push or `hello` never overwrites newer ones.
    async fn check_limit_versions(&self) -> Result<(), Failure> {
        let Some(stored) = self.stored_limits().await? else {
            return Ok(());
        };
        let cloud = self.services.fake.cloud();
        let Some(key) = cloud.server_key.clone() else {
            return Ok(());
        };
        let sent = cloud.limit_history.get(&(key, stored.version));
        if sent != Some(&stored) {
            return Err(Failure::new(
                "limit-versions",
                format!(
                    "the server stores {stored:?}, but Cloud Services sent {sent:?} with its version"
                ),
            ));
        }
        Ok(())
    }

    /// When purge removes a tenant from the server's snapshot, Cloud Services
    /// cancels its subscription.
    fn check_purge_ends_billing(&self) -> Result<(), Failure> {
        let cloud = self.services.fake.cloud();
        let Some(key) = cloud.server_key.clone() else {
            return Ok(());
        };
        let Some(published) = cloud.published.get(&key) else {
            return Ok(());
        };
        let listed: BTreeSet<&str> = published.iter().map(|tenant| tenant.id.as_str()).collect();
        if let Some(((_, tenant), _)) = cloud.tenants.iter().find(|((owner, tenant), row)| {
            *owner == key && !listed.contains(tenant.as_str()) && row.subscribed()
        }) {
            return Err(Failure::new(
                "purge-ends-billing",
                format!("purged tenant {tenant} still has a live subscription"),
            ));
        }
        Ok(())
    }

    /// A billing action happens only after the server answered `authorize`
    /// with `allowed`, or, while the server is disconnected, for an account
    /// the last published access gives `billing:manage`.
    pub(crate) fn judge_billing(
        &self,
        actor: Actor,
        key: &str,
        tenant: &str,
        allowed: bool,
        basis: &BillingBasis,
    ) -> Result<(), Failure> {
        let account = account(&actor.email());
        let published = self
            .services
            .fake
            .cloud()
            .published
            .get(key)
            .and_then(|tenants| {
                tenants
                    .iter()
                    .find(|published| published.id.as_str() == tenant)
                    .map(|published| account_permissions(&published.access, &account))
            })
            .unwrap_or_default();
        let may = match basis {
            BillingBasis::Authorized { allowed } => *allowed,
            BillingBasis::Fallback { connected } => {
                !connected && published.contains(BILLING_PERMISSION)
            }
        };
        if allowed && !may {
            return Err(Failure::new(
                "billing-authorized",
                format!(
                    "{actor:?} managed tenant {tenant}'s billing on {basis:?}, with published permissions {published:?}"
                ),
            ));
        }
        Ok(())
    }

    /// Liveness: once every replica is connected again, Cloud Services holds
    /// the access the server publishes, that access is what each tenant's
    /// active configuration grants through `mattrax`, and every tenant's
    /// enrollment limit is Cloud Services'.
    pub(crate) async fn converged_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        let fail = |detail: String| Failure::new("services-liveness", detail);
        let Some(key) = self.services.server_key() else {
            return Err(fail(
                "no replica ever authenticated to Cloud Services".to_owned(),
            ));
        };
        let connected = self.services.fake.cloud().connected_replicas();
        for (index, replica) in self.replicas.iter().enumerate() {
            if !replica.state.services_enabled() {
                continue;
            }
            if !replica.state.services.status().connected || !connected.contains(&index) {
                return Err(fail(format!(
                    "replica {index} isn't connected to Cloud Services after healing (Cloud Services sees {connected:?})"
                )));
            }
        }
        let snapshot = mttx_api_backend::services::snapshot(&self.replicas[0].state)
            .await
            .map_err(fail)?;
        let held = self.services.fake.cloud().published.get(&key).cloned();
        if held.as_ref() != Some(&snapshot.tenants) {
            return Err(fail(format!(
                "Cloud Services holds {held:?} for the server, which publishes {:?}",
                snapshot.tenants
            )));
        }
        for tenant in self.tenants.iter().filter(|tenant| !tenant.purged) {
            let Some(published) = snapshot
                .tenants
                .iter()
                .find(|published| published.id.as_str() == tenant.id)
            else {
                return Err(fail(format!("tenant {} isn't published", tenant.id)));
            };
            if published.deleted != tenant.deleted_at.is_some() {
                return Err(fail(format!(
                    "tenant {} is published with deleted {}",
                    tenant.id, published.deleted
                )));
            }
            for actor in Actor::ALL {
                let role = match self.config().provider {
                    Provider::Mattrax => tenant
                        .active_access()
                        .and_then(|access| access.get(&actor))
                        .copied(),
                    Provider::Tenant => None,
                };
                let permissions = account_permissions(&published.access, &account(&actor.email()));
                let billing = permissions.contains(BILLING_PERMISSION);
                if permissions.is_empty() != role.is_none()
                    || billing != (role == Some(Role::Administrator))
                {
                    return Err(fail(format!(
                        "tenant {} publishes {permissions:?} for {actor:?}, whose role is {role:?}",
                        tenant.id
                    )));
                }
            }
        }
        let stored = self.stored_limits().await?.unwrap_or_default();
        let expected = self.services.fake.cloud().limits(&key);
        if stored != expected {
            return Err(fail(format!(
                "the server stores limits {stored:?}, Cloud Services' are {expected:?}"
            )));
        }
        self.coverage.insert("services-converged");
        Ok(())
    }
}
