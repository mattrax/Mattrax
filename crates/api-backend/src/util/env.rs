//! The capabilities identity flows run with, and loading a tenant's record and
//! compiled access rules with them. `ApiState::env` builds one per request, so a
//! flow names the capabilities it uses and never the whole server state.

use std::sync::Arc;

use mttx_config_schema::ServerContext;
use mttx_depot::Depot;
use mttx_domain::{Clock, DeploymentId, Entropy, Identifier, Issue, Tenant, TenantId, Timestamp};
use mttx_egress::Egress;
use mttx_storage::Storage;
use ruse::Errors;
use saml::IdpDescriptor;

use crate::apple::apple_pki::ApplePki;
use crate::deploy::catalog_cache::CatalogCache;
use crate::deploy::config_cache::{CachedConfig, ConfigCache};
use crate::http_util::{internal_problem, problem_with, tenant_not_found_problem};
use crate::identity::access::{CompiledAccess, TenantContext, compile_for};
use crate::identity::oidc::Issuers;
use crate::identity::providers::ProviderRuntime;
use crate::net::fetch_cache::FetchCache;
use crate::net::hosts::Hosts;
use crate::util::crypto::SecretCrypto;

pub struct Env<'a> {
    pub depot: Arc<Depot>,
    pub storage: Arc<dyn Storage>,
    pub crypto: SecretCrypto,
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
    pub configs: &'a ConfigCache,
    pub issuers: &'a Issuers,
    pub saml_metadata: &'a FetchCache<IdpDescriptor>,
    pub mattrax: Option<&'a ProviderRuntime>,
    pub server: ServerContext,
    pub base_url: &'a str,
    pub client_secret: Option<String>,
}

impl Env<'_> {
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    pub fn new_id<T: Identifier>(&self) -> T {
        T::generate(&*self.clock, &*self.entropy)
    }

    pub async fn tenant_context(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<TenantContext, Errors<()>> {
        self.load_tenant(tenant, include_deleted)
            .await
            .map_err(|problem| problem_with(*problem, &[]))
    }

    pub async fn load_tenant(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<TenantContext, Box<mttx_api::Problem>> {
        let record = self
            .depot
            .tenant_record(tenant)
            .await
            .map_err(internal_problem)?
            .map(|record| record.tenant)
            .ok_or_else(tenant_not_found_problem)?;
        if record.deleted_at.is_some() && !include_deleted {
            return Err(tenant_not_found_problem().into());
        }
        let access = match self
            .active_config_and_version(tenant)
            .await
            .map_err(internal_problem)?
        {
            Some((config, _)) => self.cached_access(&config).await.map_err(|issues| {
                internal_problem(format!(
                    "{} issue(s) in the active configuration",
                    issues.len()
                ))
            })?,
            None => Arc::new(CompiledAccess::empty()),
        };
        Ok(TenantContext {
            tenant: record,
            access,
        })
    }

    pub async fn active_config(
        &self,
        tenant: &TenantId,
        deployment: DeploymentId,
    ) -> Result<Option<Arc<CachedConfig>>, String> {
        self.configs
            .resolved(
                &self.depot,
                &*self.storage,
                &self.crypto,
                tenant,
                deployment,
            )
            .await
    }

    pub async fn active_config_and_version(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<(Arc<CachedConfig>, DeploymentId)>, String> {
        let Some(record) = self
            .depot
            .tenant_record(tenant)
            .await
            .map_err(|error| error.to_string())?
            .map(|record| record.tenant)
        else {
            return Ok(None);
        };
        let Some(deployment) = record.active_deployment else {
            return Ok(None);
        };
        let Some(config) = self.active_config(tenant, deployment.clone()).await? else {
            return Ok(None);
        };
        Ok(Some((config, deployment)))
    }

    pub async fn cached_access(
        &self,
        cached: &CachedConfig,
    ) -> Result<Arc<CompiledAccess>, Vec<Issue>> {
        let now = self.now();
        let identity = self
            .mattrax
            .map(|runtime| runtime.identity.clone())
            .unwrap_or_default();
        cached
            .compiled
            .access_for(&identity, now, || {
                compile_for(
                    &cached.config,
                    &self.server,
                    self.base_url,
                    &cached.secrets,
                    now,
                )
            })
            .await
    }
}

/// Every tenant with its compiled access rules. A tenant without an active deployment
/// has no access and is left out; one whose configuration doesn't compile is logged and left out.
pub async fn tenant_access(
    env: &Env<'_>,
    include_deleted: bool,
) -> Result<Vec<(Tenant, Arc<CompiledAccess>)>, String> {
    let tenants = env
        .depot
        .tenant_list(include_deleted)
        .await
        .map_err(|error| error.to_string())?;
    let mut access = Vec::with_capacity(tenants.len());
    for tenant in tenants {
        let Some((config, _)) = env.active_config_and_version(&tenant.id).await? else {
            continue;
        };
        match env.cached_access(&config).await {
            Ok(rules) => access.push((tenant, rules)),
            Err(_) => {
                tracing::error!(tenant = %tenant.id, "tenants: could not compile a tenant's access")
            }
        }
    }
    Ok(access)
}

/// What a deployment runs with: the store, clocks and keys it uses, and the hosts and
/// server its configuration is checked against.
pub struct Deploy<'a> {
    pub depot: &'a Depot,
    pub storage: &'a dyn Storage,
    pub clock: &'a dyn Clock,
    pub entropy: &'a dyn Entropy,
    pub crypto: &'a SecretCrypto,
    pub apple_pki: &'a ApplePki,
    pub catalogs: &'a CatalogCache,
    pub hosts: &'a Hosts,
    pub server: ServerContext,
}

impl Deploy<'_> {
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    pub fn new_id<T: Identifier>(&self) -> T {
        T::generate(self.clock, self.entropy)
    }

    pub fn management_url(&self, tenant: &Tenant) -> String {
        self.hosts.management_origin(tenant)
    }
}
