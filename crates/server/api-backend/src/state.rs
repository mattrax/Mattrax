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

use crate::crypto::SecretCrypto;
use crate::crypto::management_key::ManagementKey;
use crate::deploy::apple_pki::ApplePki;
use crate::deploy::caps::Deploy;
use crate::deploy::catalog_cache::CatalogCache;
use crate::identity::access::CompiledAccess;
use crate::identity::config_cache::ConfigCache;
use crate::identity::creation::TenantCreators;
use crate::identity::env::Env;
use crate::identity::oidc::Issuers;
use crate::identity::providers::{ProviderRuntime, mattrax_runtime};
use crate::net::fetch_cache::FetchCache;
use crate::net::hosts::Hosts;
use crate::settings::Settings;
use crate::settings::origin::OriginSettings;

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

/// The database and the object store.
pub struct Store {
    pub depot: Arc<Depot>,
    pub storage: Arc<dyn Storage>,
}

/// The clock and the randomness that identifiers, secrets and expiries draw from.
pub struct Time {
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
}

/// Outbound HTTP, and the runtime that background work and waits run on.
pub struct Net {
    pub egress: Arc<dyn Egress>,
    pub spawner: Arc<dyn Spawner>,
    pub sleeper: Arc<dyn Sleeper>,
}

/// Secret encryption, the management key and the Apple device CA.
pub struct Secrets {
    pub crypto: SecretCrypto,
    pub management_key: ManagementKey,
    pub apple_pki: ApplePki,
}

/// Mattrax Cloud Services, and the identity providers whose documents the server fetches.
pub struct Cloud {
    /// This replica's connection to Mattrax Cloud Services.
    pub services: crate::cloud_link::Services,
    /// Mattrax SSO, the built-in `mattrax` provider. `None` when Cloud Services is off.
    pub mattrax: Option<ProviderRuntime>,
    /// Discovery and JWKS documents, per issuer.
    pub issuers: Issuers,
    /// SAML metadata fetched from `metadata_url`s.
    pub saml_metadata: FetchCache<IdpDescriptor>,
}

/// How this server is configured and the state it keeps for its own requests.
pub struct Server {
    pub settings: Settings,
    /// The server's public origin, the only base for signed and absolute URLs.
    pub public_url: String,
    /// Which hostnames this server answers for, and the management origins it hands out.
    pub hosts: Hosts,
    /// The peers whose forwarding headers are believed, and the location headers they set.
    pub origin: OriginSettings,
    pub apns_url: String,
    pub mdm: MdmConfig,
    /// Who may create tenants, `MATTRAX_TENANT_CREATORS`.
    pub tenant_creators: TenantCreators,
    pub configs: ConfigCache,
    pub catalogs: CatalogCache,
}

/// Everything a handler needs, as capability groups.
pub struct ApiState {
    pub store: Store,
    pub time: Time,
    pub net: Net,
    pub secrets: Secrets,
    pub cloud: Cloud,
    pub server: Server,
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
    /// Builds the state and the authority that mints its grants, from settings, storage, the
    /// depot and the seams. The authority is not part of the state: routes take it for tenant
    /// checks, and background jobs take its `background()` view. With Cloud Services on, it
    /// loads the server key first (creating it the first time), whose ID is Mattrax SSO's
    /// client ID.
    pub async fn compose(
        settings: &Settings,
        storage: Arc<dyn Storage>,
        depot: Arc<Depot>,
        crypto: SecretCrypto,
        seams: Seams,
    ) -> Result<(Arc<Self>, Authority), String> {
        let tenant_creators = TenantCreators::resolve(
            settings.tenant_creators.as_deref(),
            settings.services_url.is_some(),
        )?;
        let services = crate::cloud_link::Services::default();
        let mattrax = match &settings.services_url {
            Some(services_url) => {
                let key = crate::cloud_link::load_key(&depot, &crypto, &*seams.entropy).await?;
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
        let state = Arc::new(Self {
            store: Store { depot, storage },
            time: Time {
                clock: Arc::clone(&seams.clock),
                entropy: seams.entropy,
            },
            net: Net {
                egress: seams.egress,
                spawner: seams.spawner,
                sleeper: seams.sleeper,
            },
            secrets: Secrets {
                crypto,
                management_key,
                apple_pki,
            },
            cloud: Cloud {
                services,
                mattrax,
                issuers: Issuers::default(),
                saml_metadata: FetchCache::default(),
            },
            server: Server {
                settings: settings.clone(),
                public_url: settings.public_url.clone(),
                hosts: Hosts::from_settings(settings),
                origin: settings.origin.clone(),
                apns_url: settings.apns_url.clone(),
                mdm: MdmConfig::default(),
                tenant_creators,
                configs: ConfigCache::new(),
                catalogs: CatalogCache::new(),
            },
        });
        Ok((state, Authority::new()))
    }

    /// Accept Apple device identities issued by `ca` as well as Apple's, so
    /// tests can enroll simulated devices. The server never calls this.
    pub fn trust_apple_device_identity_ca(
        state: &mut Arc<Self>,
        ca: apple_certs::Certificate,
    ) -> Result<(), String> {
        let inner =
            Arc::get_mut(state).ok_or_else(|| "server state is already shared".to_owned())?;
        inner.secrets.apple_pki.trust_device_identity_ca(ca);
        Ok(())
    }

    /// The capabilities identity flows run with, for one request.
    pub fn env(&self) -> Env<'_> {
        Env {
            depot: Arc::clone(&self.store.depot),
            storage: Arc::clone(&self.store.storage),
            crypto: self.secrets.crypto.clone(),
            clock: Arc::clone(&self.time.clock),
            entropy: Arc::clone(&self.time.entropy),
            egress: Arc::clone(&self.net.egress),
            configs: &self.server.configs,
            issuers: &self.cloud.issuers,
            saml_metadata: &self.cloud.saml_metadata,
            mattrax: self.cloud.mattrax.as_ref(),
            server: self.server_context(),
            base_url: &self.server.public_url,
            client_secret: self.cloud.services.client_secret(),
        }
    }

    /// What a deployment runs with, for one request.
    pub fn deploy(&self) -> Deploy<'_> {
        Deploy {
            depot: &self.store.depot,
            storage: &*self.store.storage,
            clock: &*self.time.clock,
            entropy: &*self.time.entropy,
            crypto: &self.secrets.crypto,
            catalogs: &self.server.catalogs,
            hosts: &self.server.hosts,
            server: self.server_context(),
        }
    }

    /// What a creation grant is checked against, for one request.
    pub fn creation_caps(&self) -> crate::identity::creation::Caps<'_> {
        crate::identity::creation::Caps {
            creators: &self.server.tenant_creators,
            services_url: self.services_url(),
            services: &self.cloud.services,
            depot: &self.store.depot,
            crypto: &self.secrets.crypto,
            entropy: &*self.time.entropy,
            clock: &*self.time.clock,
            issuers: &self.cloud.issuers,
            egress: &*self.net.egress,
        }
    }

    /// The current time from the injected clock.
    pub fn now(&self) -> Timestamp {
        self.time.clock.now()
    }

    /// A new typed identifier from the injected clock and entropy.
    pub fn new_id<T: Identifier>(&self) -> T {
        T::generate(&*self.time.clock, &*self.time.entropy)
    }

    /// Runs `task` in the background after the current request, through the
    /// injected spawner.
    pub fn spawn<F>(&self, task: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.net.spawner.spawn(Box::pin(task));
    }

    /// Returns a future that completes after `duration`, on the injected sleeper.
    pub fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        self.net.sleeper.sleep(duration)
    }

    /// The server's public origin, the only base for signed and absolute URLs.
    pub fn base_url(&self) -> &str {
        &self.server.public_url
    }

    /// Which hostnames this server answers for, and the management origins it hands out.
    pub fn hosts(&self) -> &Hosts {
        &self.server.hosts
    }

    /// The origin devices use to reach a tenant's management endpoints.
    pub fn management_url(&self, tenant: &Tenant) -> String {
        self.server.hosts.management_origin(tenant)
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
            public_url: self.server.public_url.clone(),
            mattrax: self.mattrax_sso(),
        }
    }

    /// Mattrax SSO as this server signs in with it, when Cloud Services is on.
    fn mattrax_sso(&self) -> Option<mttx_config_schema::MattraxSso> {
        self.cloud
            .mattrax
            .as_ref()
            .and_then(|runtime| runtime.protocol.oidc())
            .map(|oidc| mttx_config_schema::MattraxSso {
                services_url: oidc.issuer.clone(),
                key_id: oidc.client_id.clone(),
            })
    }

    /// The identity key of the `mattrax` provider, when Cloud Services is on.
    pub fn mattrax_identity(&self) -> Option<String> {
        self.cloud
            .mattrax
            .as_ref()
            .map(|runtime| runtime.identity.clone())
    }

    /// The access rules of a tenant with no active deployment: nobody has access.
    pub fn no_access(&self) -> CompiledAccess {
        CompiledAccess::empty()
    }

    /// Whether this server uses Mattrax Cloud Services (`MATTRAX_SERVICES` is not `off`).
    pub fn services_enabled(&self) -> bool {
        self.server.settings.services_url.is_some()
    }

    /// Mattrax Cloud Services' URL, when it is on.
    pub fn services_url(&self) -> Option<&str> {
        self.server.settings.services_url.as_deref()
    }
}
