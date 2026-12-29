//! Shared server state.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use mttx_authz::Authority;
use mttx_config_schema::ResolvedConfig;
use mttx_depot::{Depot, ObjectKind};
use mttx_domain::{
    Clock, DeploymentId, Entropy, Identifier, Issue, SecretRef, Sha256, SystemClock, SystemEntropy,
    Tenant, TenantId, Timestamp,
};
use mttx_egress::Egress;
use mttx_storage::Storage;
use saml::IdpDescriptor;
use std::collections::BTreeMap;

use crate::access::CompiledAccess;
use crate::apple_pki::ApplePki;
use crate::catalog_cache::CatalogCache;
use crate::config_cache::{CachedConfig, ConfigCache};
use crate::creation::TenantCreators;
use crate::crypto::SecretCrypto;
use crate::fetch_cache::FetchCache;
use crate::hosts::Hosts;
use crate::management_key::ManagementKey;
use crate::oidc::Issuers;
use crate::providers::{ProviderRuntime, mattrax_runtime};
use crate::settings::Settings;
use crate::time::system_time;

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
    pub services: crate::services::Services,
    /// The peers whose forwarding headers are believed, and the location headers they set.
    pub origin: crate::origin::OriginSettings,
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
        let services = crate::services::Services::default();
        let mattrax = match &settings.services_url {
            Some(services_url) => {
                let key = crate::services::load_key(&depot, &crypto, &*seams.entropy).await?;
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
        let validated = config.validate(&self.server_context()).map_err(|issues| {
            issues
                .into_iter()
                .filter(Issue::is_error)
                .collect::<Vec<_>>()
        })?;
        CompiledAccess::compile(
            &validated,
            self.base_url(),
            secrets,
            system_time(self.now()),
        )
    }

    /// A cached configuration's access rules, compiled once per configuration
    /// and `mattrax` identity (part 01 §4).
    pub async fn cached_access(
        &self,
        cached: &CachedConfig,
    ) -> Result<Arc<CompiledAccess>, Vec<Issue>> {
        let now = self.now();
        cached
            .access(&self.mattrax_identity().unwrap_or_default(), now, || {
                self.compile_access(&cached.config, &cached.secrets)
            })
            .await
    }

    /// The server as configuration validation sees it.
    pub fn server_context(&self) -> mttx_config_schema::ServerContext {
        mttx_config_schema::ServerContext::Known {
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

    /// The configuration a deployment version resolves to, with its secrets.
    pub async fn active_config(
        &self,
        tenant: &TenantId,
        deployment: DeploymentId,
    ) -> Result<Option<Arc<CachedConfig>>, String> {
        self.configs.resolved(self, tenant, deployment).await
    }

    /// The active configuration of a tenant, with its secrets, and its deployment.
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
        let Some(config) = self
            .configs
            .resolved(self, tenant, deployment.clone())
            .await?
        else {
            return Ok(None);
        };
        Ok(Some((config, deployment)))
    }
}

/// Storage key for a resolved config blob.
pub fn config_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/configs/sha256/{}.json", sha.as_hex())
}

/// Storage key for an uploaded file.
/// The storage key of a content-addressed object of `kind` that a deployment depends on.
pub fn object_key(tenant: &TenantId, kind: ObjectKind, sha: &Sha256) -> String {
    match kind {
        ObjectKind::File => file_key(tenant, sha),
        ObjectKind::Config => config_key(tenant, sha),
        ObjectKind::AndroidManifest => crate::android_deploy::manifest_key(tenant, sha),
        ObjectKind::AndroidDeclaration => crate::android_deploy::declaration_key(tenant, sha),
        ObjectKind::AppleBundle => crate::apple_deploy::bundle_key(tenant, sha),
        ObjectKind::AppleAsset => crate::apple_deploy::asset_key(tenant, sha.as_hex()),
        ObjectKind::WindowsBundle => crate::windows_deploy::bundle_key(tenant, sha),
    }
}

pub fn file_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/files/sha256/{}", sha.as_hex())
}
