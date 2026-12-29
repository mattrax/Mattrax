//! What a deployment runs with: the store, clocks, keys and catalogue cache it uses,
//! and the hosts its configuration is checked against.

use mttx_config_schema::ServerContext;
use mttx_depot::Depot;
use mttx_domain::{Clock, Entropy, Identifier, Tenant, Timestamp};
use mttx_storage::Storage;

use crate::crypto::SecretCrypto;
use crate::deploy::catalog_cache::CatalogCache;
use crate::net::hosts::Hosts;

/// What a deployment runs with: the store, clocks and keys it uses, and the hosts and
/// server its configuration is checked against.
pub struct Deploy<'a> {
    pub depot: &'a Depot,
    pub storage: &'a dyn Storage,
    pub clock: &'a dyn Clock,
    pub entropy: &'a dyn Entropy,
    pub crypto: &'a SecretCrypto,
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
