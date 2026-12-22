//! Shared server state.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mttx_config_schema::{ConfigIssue, ResolvedConfig};
use mttx_depot::Depot;
use mttx_domain::{
    Clock, DeploymentVersion, Entropy, Identifier, SecretRef, Sha256, SystemClock, SystemEntropy,
    TenantId, Timestamp,
};
use mttx_egress::Egress;
use mttx_storage::Storage;
use std::collections::BTreeMap;

use crate::access::{CompiledAccess, Identity, ServerSignIn, Who};
use crate::apple_pki::ApplePki;
use crate::config_cache::{CachedConfig, ConfigCache};
use crate::crypto::SecretCrypto;
use crate::management_key::ManagementKey;
use crate::oidc::Issuers;
use crate::settings::Settings;
use crate::sso::{self, ProviderRuntime, SamlMetadataCache};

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

/// The injectable sources of time, randomness, outbound HTTP and background work.
#[derive(Clone)]
pub struct Seams {
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
    pub spawner: Arc<dyn Spawner>,
}

impl Seams {
    /// The wall clock, the OS random number generator and the Tokio runtime.
    pub fn production(egress: Arc<dyn Egress>) -> Self {
        Self {
            clock: Arc::new(SystemClock),
            entropy: Arc::new(SystemEntropy),
            egress,
            spawner: Arc::new(TokioSpawner),
        }
    }
}

/// Everything a handler needs.
pub struct ApiState {
    pub settings: Settings,
    pub storage: Arc<dyn Storage>,
    pub depot: Arc<dyn Depot>,
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
    spawner: Arc<dyn Spawner>,
    pub crypto: SecretCrypto,
    public_url: String,
    /// The server's sign-in provider, ready to start sign-ins.
    pub server_provider: ProviderRuntime,
    /// The server's sign-in provider as access rules see it.
    pub server_sign_in: ServerSignIn,
    /// Discovery and JWKS documents, per issuer.
    pub issuers: Issuers,
    /// SAML metadata fetched from `metadata_url`s.
    pub saml_metadata: SamlMetadataCache,
    pub management_key: ManagementKey,
    pub apple_pki: ApplePki,
    pub configs: ConfigCache,
    pub services_url: String,
    pub apns_url: String,
    pub mdm: MdmConfig,
    /// Mattrax Cloud mode, enabled by `MATTRAX_CLOUD_PLATFORM_KEY`.
    pub cloud: Option<Arc<crate::cloud::Cloud>>,
}

/// Device-management timings.
#[derive(Clone, Debug)]
pub struct MdmConfig {
    /// How long enrollment tokens and sessions live.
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
    /// Builds the state from settings, storage, the depot and the seams.
    pub fn new(
        settings: &Settings,
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
        seams: Seams,
    ) -> Result<Arc<Self>, String> {
        let cloud =
            crate::cloud::Cloud::from_key(settings.cloud_platform_key.as_deref())?.map(Arc::new);
        if cloud.is_some() && settings.services_url == "off" {
            return Err(
                "MATTRAX_CLOUD_PLATFORM_KEY needs Cloud Services: unset MATTRAX_SERVICES_URL=off"
                    .to_owned(),
            );
        }
        if cloud.is_some()
            && (settings.sso_oidc_issuer.is_some()
                || settings.sso_saml_metadata_url.is_some()
                || settings.sso_saml_metadata.is_some())
        {
            return Err(
                "cloud mode uses Mattrax SSO and refuses MATTRAX_SSO_* settings".to_owned(),
            );
        }
        let now = sso::system_time(seams.clock.now());
        let (server_provider, server_sign_in) = sso::server_runtime(settings, now)?;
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
            crypto,
            public_url: settings.public_url.clone(),
            server_provider,
            server_sign_in,
            issuers: Issuers::default(),
            saml_metadata: SamlMetadataCache::default(),
            management_key,
            apple_pki,
            configs: ConfigCache::new(),
            services_url: settings.services_url.clone(),
            apns_url: settings.apns_url.clone(),
            mdm: MdmConfig::default(),
            cloud,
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

    /// The server's public origin, the only base for signed and absolute URLs.
    pub fn base_url(&self) -> &str {
        &self.public_url
    }

    /// Compiles a tenant's access rules against this server's provider.
    pub fn compile_access(
        &self,
        config: &ResolvedConfig,
        secrets: &BTreeMap<SecretRef, String>,
    ) -> Result<CompiledAccess, Vec<ConfigIssue>> {
        let public_url = self.public_url.clone();
        let now = sso::system_time(self.now());
        CompiledAccess::compile(config, &self.server_sign_in, |provider| {
            sso::tenant_identity(provider, &public_url, secrets, now)
        })
    }

    /// A cached configuration's access rules, compiled once per configuration
    /// and server provider (part 01 §4).
    pub async fn cached_access(
        &self,
        cached: &CachedConfig,
    ) -> Result<Arc<CompiledAccess>, Vec<ConfigIssue>> {
        let now = self.now();
        cached
            .access(&self.server_sign_in.identity, now, || {
                self.compile_access_until(&cached.config, &cached.secrets)
            })
            .await
    }

    /// Compiles a tenant's access rules, with the earliest `validUntil` of the
    /// inline SAML metadata whose identity they use.
    fn compile_access_until(
        &self,
        config: &ResolvedConfig,
        secrets: &BTreeMap<SecretRef, String>,
    ) -> crate::config_cache::CompileOutcome {
        let public_url = self.public_url.clone();
        let now = sso::system_time(self.now());
        let until = std::cell::Cell::new(None::<Timestamp>);
        let access = CompiledAccess::compile(config, &self.server_sign_in, |provider| {
            let (identity, valid_until) =
                sso::tenant_identity_until(provider, &public_url, secrets, now)?;
            if let Some(valid_until) = valid_until.and_then(sso::timestamp) {
                until.set(Some(match until.get() {
                    Some(earlier) if earlier < valid_until => earlier,
                    _ => valid_until,
                }));
            }
            Ok(identity)
        })?;
        Ok((access, until.get()))
    }

    /// The server as configuration validation sees it.
    pub fn server_validation(&self) -> mttx_config_schema::ServerProvider {
        mttx_config_schema::ServerProvider::Known {
            kind: self.server_sign_in.kind.clone(),
            public_url: self.public_url.clone(),
        }
    }

    /// The access rules of a tenant with no active deployment: nobody has access.
    pub fn no_access(&self) -> CompiledAccess {
        CompiledAccess::empty(&self.server_sign_in)
    }

    /// Whether an identity satisfies `MATTRAX_LOGIN_CLAIM`. Cloud mode has no
    /// claim: Cloud Services gates tenant creation.
    pub fn login_allows(&self, identity: &Identity) -> bool {
        identity.via_server
            && match &self.server_sign_in.login_claim {
                Some(claim) => claim.matches(identity),
                None => true,
            }
    }

    /// Whether a session may create tenants (part 02, `TenantCreator`).
    pub fn can_create_tenants(&self, who: &Who) -> bool {
        who.session.is_some() && self.login_allows(&who.identity)
    }

    /// Whether this server uses Mattrax Cloud Services (`MATTRAX_SERVICES_URL` is not `off`).
    pub fn services_enabled(&self) -> bool {
        self.services_url != "off"
    }

    /// How this server uses Mattrax Cloud Services: off, self-hosted, or as Mattrax Cloud.
    pub fn services_mode(&self) -> mttx_api::ServicesMode {
        if !self.services_enabled() {
            mttx_api::ServicesMode::Off
        } else if self.cloud.is_some() {
            mttx_api::ServicesMode::Cloud
        } else {
            mttx_api::ServicesMode::SelfHosted
        }
    }

    /// The configuration a deployment version resolves to, with its secrets.
    pub async fn active_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Arc<CachedConfig>>, String> {
        self.configs.resolved(self, tenant, version).await
    }

    /// The active configuration of a tenant, with its secrets, and its deployment.
    pub async fn active_config_and_version(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<(Arc<CachedConfig>, DeploymentVersion)>, String> {
        let Some(record) = self
            .depot
            .tenant_get_any(tenant)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let Some(version) = record.active_deployment else {
            return Ok(None);
        };
        let Some(config) = self.configs.resolved(self, tenant, version).await? else {
            return Ok(None);
        };
        Ok(Some((config, version)))
    }
}

/// Storage key for a resolved config blob.
pub fn config_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/configs/sha256/{}.json", sha.as_hex())
}

/// Storage key for an uploaded file.
pub fn file_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/files/sha256/{}", sha.as_hex())
}
