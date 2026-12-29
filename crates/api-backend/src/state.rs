//! Shared server state: the capabilities the server runs with, and the one
//! place that builds them.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use mttx_authz::Authority;
use mttx_config_schema::{ResolvedConfig, ServerContext};
use mttx_depot::Depot;
use mttx_domain::{
    Clock, Entropy, Identifier, Issue, SecretRef, SystemClock, SystemEntropy, Tenant, Timestamp,
};
use mttx_egress::Egress;
use mttx_storage::Storage;
use saml::IdpDescriptor;

use crate::apple::apple_pki::ApplePki;
use crate::cloud::creation::TenantCreators;
use crate::deploy::catalog_cache::CatalogCache;
use crate::deploy::config_cache::ConfigCache;
use crate::identity::access::CompiledAccess;
use crate::identity::oidc::Issuers;
use crate::identity::providers::{ProviderRuntime, mattrax_runtime};
use crate::net::fetch_cache::FetchCache;
use crate::net::hosts::Hosts;
use crate::util::crypto::SecretCrypto;
use crate::util::env::{Deploy, Env};
use crate::util::management_key::ManagementKey;
use crate::util::settings::Settings;

/// Runs background work that a response started.
///
/// Production spawns it on the server's runtime. The test world queues it and
/// drains the queue at step boundaries.
pub trait Spawner: Send + Sync + 'static {
    fn spawn(&self, task: Pin<Box<dyn Future<Output = ()> + Send + 'static>>);
}

/// Spawns on the server's Tokio runtime.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioSpawner;

impl Spawner for TokioSpawner {
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the production implementation of ApiState::spawn"
    )]
    fn spawn(&self, task: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
        let _handle = tokio::spawn(task);
    }
}

/// Waits for a duration. Production waits on the server's runtime; the test world releases each wait itself.
pub trait Sleeper: Send + Sync + 'static {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
}

/// Waits on the server's Tokio runtime.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioSleeper;

impl Sleeper for TokioSleeper {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        Box::pin(tokio::time::sleep(duration))
    }
}

/// The injectable sources of time, randomness, outbound HTTP and background work.
#[derive(Clone)]
pub struct Seams {
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
    pub spawner: Arc<dyn Spawner>,
    pub sleeper: Arc<dyn Sleeper>,
}

impl Seams {
    /// The wall clock, the OS random number generator and the Tokio runtime.
    pub fn production(egress: Arc<dyn Egress>) -> Self {
        Self {
            clock: Arc::new(SystemClock),
            entropy: Arc::new(SystemEntropy),
            egress,
            spawner: Arc::new(TokioSpawner),
            sleeper: Arc::new(TokioSleeper),
        }
    }
}

/// Everything a handler needs.
pub struct ApiState {
    pub settings: Settings,
    pub storage: Arc<dyn Storage>,
    pub depot: Arc<Depot>,
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
    spawner: Arc<dyn Spawner>,
    sleeper: Arc<dyn Sleeper>,
    pub crypto: SecretCrypto,
    public_url: String,
    hosts: Hosts,
    /// Mattrax SSO, the built-in `mattrax` provider. `None` when Cloud Services is off.
    pub mattrax: Option<ProviderRuntime>,
    /// Who may create tenants, `MATTRAX_TENANT_CREATORS`.
    pub tenant_creators: TenantCreators,
    /// Discovery and JWKS documents, per issuer.
    pub issuers: Issuers,
    /// SAML metadata fetched from `metadata_url`s.
    pub saml_metadata: FetchCache<IdpDescriptor>,
    pub management_key: ManagementKey,
    pub apple_pki: ApplePki,
    pub configs: ConfigCache,
    pub catalogs: CatalogCache,
    pub apns_url: String,
    pub mdm: MdmConfig,
    /// This replica's connection to Mattrax Cloud Services.
    pub services: crate::cloud::cloud_link::Services,
    /// The peers whose forwarding headers are believed, and the location headers they set.
    pub origin: crate::util::origin::OriginSettings,
    /// Mints the grants that tenant routes provide. Only the auth module uses it.
    pub(crate) authority: Authority,
}

/// Device-management timings.
#[derive(Clone, Debug)]
pub struct MdmConfig {
    /// How long enrollment sessions live.
    pub enrollment_ttl_minutes: i64,
    /// How long after destructive work-profile unenroll a device becomes
    /// `unenroll_unconfirmed`.
    pub unenroll_unconfirmed_hours: i64,
}

impl Default for MdmConfig {
    fn default() -> Self {
        Self {
            enrollment_ttl_minutes: 15,
            unenroll_unconfirmed_hours: 72,
        }
    }
}

impl ApiState {
    /// Builds the state from settings, storage, the depot and the seams. With Cloud
    /// Services on, it loads the server key first (creating it the first time), whose
    /// ID is Mattrax SSO's client ID.
    pub async fn new(
        settings: &Settings,
        storage: Arc<dyn Storage>,
        depot: Arc<Depot>,
        crypto: SecretCrypto,
        seams: Seams,
    ) -> Result<Arc<Self>, String> {
        let tenant_creators = TenantCreators::resolve(
            settings.tenant_creators.as_deref(),
            settings.services_url.is_some(),
        )?;
        let services = crate::cloud::cloud_link::Services::default();
        let mattrax = match &settings.services_url {
            Some(services_url) => {
                let key =
                    crate::cloud::cloud_link::load_key(&depot, &crypto, &*seams.entropy).await?;
                let runtime = mattrax_runtime(services_url, &key.fingerprint());
                services.set_key(key);
                Some(runtime)
            }
            None => None,
        };
        let management_key = ManagementKey::new(
            Arc::clone(&depot),
            crypto.clone(),
            Arc::clone(&seams.clock),
            Arc::clone(&seams.entropy),
        );
        let apple_pki = ApplePki::new(
            Arc::clone(&storage),
            Arc::clone(&depot),
            crypto.clone(),
            Arc::clone(&seams.clock),
            Arc::clone(&seams.entropy),
        );
        Ok(Arc::new(Self {
            settings: settings.clone(),
            storage,
            depot,
            clock: Arc::clone(&seams.clock),
            entropy: seams.entropy,
            egress: seams.egress,
            spawner: seams.spawner,
            sleeper: seams.sleeper,
            crypto,
            public_url: settings.public_url.clone(),
            hosts: Hosts::from_settings(settings),
            mattrax,
            tenant_creators,
            issuers: Issuers::default(),
            saml_metadata: FetchCache::default(),
            management_key,
            apple_pki,
            configs: ConfigCache::new(),
            catalogs: CatalogCache::new(),
            apns_url: settings.apns_url.clone(),
            mdm: MdmConfig::default(),
            services,
            origin: settings.origin.clone(),
            authority: Authority::new(),
        }))
    }

    /// Accept Apple device identities issued by `ca` as well as Apple's, so
    /// tests can enroll simulated devices. The server never calls this.
    pub fn trust_apple_device_identity_ca(
        state: &mut Arc<Self>,
        ca: apple_certs::Certificate,
    ) -> Result<(), String> {
        let inner =
            Arc::get_mut(state).ok_or_else(|| "server state is already shared".to_owned())?;
        inner.apple_pki.trust_device_identity_ca(ca);
        Ok(())
    }

    /// The capabilities identity flows run with, for one request.
    pub fn env(&self) -> Env<'_> {
        Env {
            depot: Arc::clone(&self.depot),
            storage: Arc::clone(&self.storage),
            crypto: self.crypto.clone(),
            clock: Arc::clone(&self.clock),
            entropy: Arc::clone(&self.entropy),
            egress: Arc::clone(&self.egress),
            configs: &self.configs,
            issuers: &self.issuers,
            saml_metadata: &self.saml_metadata,
            mattrax: self.mattrax.as_ref(),
            server: self.server_context(),
            base_url: &self.public_url,
            client_secret: self.services.client_secret(),
        }
    }

    /// What a deployment runs with, for one request.
    pub fn deploy(&self) -> Deploy<'_> {
        Deploy {
            depot: &self.depot,
            storage: &*self.storage,
            clock: &*self.clock,
            entropy: &*self.entropy,
            crypto: &self.crypto,
            apple_pki: &self.apple_pki,
            catalogs: &self.catalogs,
            hosts: &self.hosts,
            server: self.server_context(),
        }
    }

    /// What a creation grant is checked against, for one request.
    pub fn creation_caps(&self) -> crate::cloud::creation::Caps<'_> {
        crate::cloud::creation::Caps {
            creators: &self.tenant_creators,
            services_url: self.services_url(),
            services: &self.services,
            depot: &self.depot,
            crypto: &self.crypto,
            entropy: &*self.entropy,
            clock: &*self.clock,
            issuers: &self.issuers,
            egress: &*self.egress,
        }
    }

    /// The current time from the injected clock.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// A new typed identifier from the injected clock and entropy.
    pub fn new_id<T: Identifier>(&self) -> T {
        T::generate(&*self.clock, &*self.entropy)
    }

    /// Runs `task` in the background after the current request, through the
    /// injected spawner.
    pub fn spawn<F>(&self, task: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.spawner.spawn(Box::pin(task));
    }

    /// Returns a future that completes after `duration`, on the injected sleeper.
    pub fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        self.sleeper.sleep(duration)
    }

    /// The server's public origin, the only base for signed and absolute URLs.
    pub fn base_url(&self) -> &str {
        &self.public_url
    }

    /// Which hostnames this server answers for, and the management origins it hands out.
    pub fn hosts(&self) -> &Hosts {
        &self.hosts
    }

    /// The origin devices use to reach a tenant's management endpoints.
    pub fn management_url(&self, tenant: &Tenant) -> String {
        self.hosts.management_origin(tenant)
    }

    /// Compiles a tenant's access rules for this server.
    pub fn compile_access(
        &self,
        config: &ResolvedConfig,
        secrets: &BTreeMap<SecretRef, String>,
    ) -> Result<CompiledAccess, Vec<Issue>> {
        crate::identity::access::compile_for(
            config,
            &self.server_context(),
            self.base_url(),
            secrets,
            self.now(),
        )
    }

    /// The server as configuration validation sees it.
    pub fn server_context(&self) -> ServerContext {
        ServerContext::Known {
            public_url: self.public_url.clone(),
            mattrax: self.mattrax_sso(),
        }
    }

    /// Mattrax SSO as this server signs in with it, when Cloud Services is on.
    fn mattrax_sso(&self) -> Option<mttx_config_schema::MattraxSso> {
        self.mattrax
            .as_ref()
            .and_then(|runtime| runtime.protocol.oidc())
            .map(|oidc| mttx_config_schema::MattraxSso {
                services_url: oidc.issuer.clone(),
                key_id: oidc.client_id.clone(),
            })
    }

    /// The identity key of the `mattrax` provider, when Cloud Services is on.
    pub fn mattrax_identity(&self) -> Option<String> {
        self.mattrax
            .as_ref()
            .map(|runtime| runtime.identity.clone())
    }

    /// The access rules of a tenant with no active deployment: nobody has access.
    pub fn no_access(&self) -> CompiledAccess {
        CompiledAccess::empty()
    }

    /// Whether this server uses Mattrax Cloud Services (`MATTRAX_SERVICES` is not `off`).
    pub fn services_enabled(&self) -> bool {
        self.settings.services_url.is_some()
    }

    /// Mattrax Cloud Services' URL, when it is on.
    pub fn services_url(&self) -> Option<&str> {
        self.settings.services_url.as_deref()
    }
}
