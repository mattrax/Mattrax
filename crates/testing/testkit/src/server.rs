use mttx_depot::ObjectKind;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use http::{Method, StatusCode};
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::identity::sign_in::Origin;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::settings::origin::{
    OriginSettings, parse_location_headers, parse_trusted_proxies,
};
use mttx_api_backend::state::{ApiState, Seams};
use mttx_api_backend::{
    app_router,
    identity::{self, sessions},
    install_tls_provider, validate_app_access,
};
use mttx_authz::{
    CallerIdentity, DeploymentsApprove, DeploymentsWrite, Grant, Identity, Requirement,
    TenantsCreate, testing::mint,
};
use mttx_depot::Depot;
use mttx_domain::{Clock, Email, SystemClock, TenantId};
use mttx_egress::{Egress, ReqwestEgress};
use mttx_storage::{MemoryStorage, Storage};
use ruse::test::TestRequest;
use sha2::Digest as _;

use crate::fakes::oidc::OidcIssuer;
use crate::fakes::web::{DNS_URL, FakeWeb, WebEgress};
use crate::keys::Credential;
use crate::polls::PollGate;
use crate::util::{PUBLIC_URL, minimal_config};

/// A fresh email address on `example.test`.
pub fn unique_email(tag: &str) -> Email {
    Email::parse(format!(
        "{tag}-{}@example.test",
        crate::new_ulid().to_string().to_lowercase()
    ))
    .expect("valid email")
}

/// Configures a [`TestServer`].
pub struct TestServerBuilder {
    services_url: Option<String>,
    apns_url: String,
    crypto_key: [u8; 32],
    clock: Option<Arc<dyn Clock>>,
    cloud: Option<crate::FakeCloud>,
    tenant_creators: Option<String>,
    fake_oidc: bool,
    listen: bool,
    refused_puts: Option<&'static str>,
    management_url: Option<String>,
    trusted_domains: Vec<String>,
    origin: OriginSettings,
    local_identity_providers: bool,
    web: Arc<FakeWeb>,
}

impl TestServerBuilder {
    /// Set `MATTRAX_TRUSTED_PROXIES`, such as `127.0.0.1`: the peers whose forwarding
    /// headers are believed.
    pub fn trusted_proxies(mut self, value: &str) -> Self {
        self.origin.trusted_proxies = parse_trusted_proxies(value).expect("trusted proxies");
        self
    }

    /// Set `MATTRAX_CLIENT_LOCATION_HEADERS`, such as `country=CF-IPCountry`.
    pub fn client_location_headers(mut self, value: &str) -> Self {
        self.origin.location_headers = parse_location_headers(value).expect("location headers");
        self
    }

    /// Send tenant identity provider requests without the https and public-address checks, as a
    /// debug server does, so a tenant's OIDC provider can be the loopback fake issuer.
    pub fn local_identity_providers(mut self) -> Self {
        self.local_identity_providers = true;
        self
    }

    /// Refuse, once armed, every upload whose key contains `fragment`.
    pub fn refuse_puts_to(mut self, fragment: &'static str) -> Self {
        self.refused_puts = Some(fragment);
        self
    }

    /// Set `MATTRAX_MANAGEMENT_URL`, such as `https://{tenant}.manage.mattrax.test`.
    pub fn management_url(mut self, template: impl Into<String>) -> Self {
        self.management_url = Some(template.into());
        self
    }

    /// Set `MATTRAX_TRUSTED_DOMAINS`, so approving a deployment with these domains
    /// skips their DNS check.
    pub fn trusted_domains(mut self, domains: &[&str]) -> Self {
        self.trusted_domains = domains.iter().map(|domain| (*domain).to_owned()).collect();
        self
    }

    /// Point Cloud Services at `url`, such as a fake OIDC issuer's.
    pub fn services_url(mut self, url: impl Into<String>) -> Self {
        self.services_url = Some(url.into());
        self
    }

    /// Turn Cloud Services off (`MATTRAX_SERVICES=off`).
    pub fn services_off(mut self) -> Self {
        self.services_url = None;
        self
    }

    /// Connect the server to `cloud`: its WebSockets reach the fake, and the
    /// connection runs in the background.
    pub fn cloud(mut self, cloud: &crate::FakeCloud) -> Self {
        self.cloud = Some(cloud.clone());
        self
    }

    /// Point the APNs client at `url`, usually a [`crate::FakeHttp`].
    pub fn apns_url(mut self, url: impl Into<String>) -> Self {
        self.apns_url = url.into();
        self
    }

    /// Use a controllable clock.
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = Some(clock);
        self
    }

    /// Set `MATTRAX_TENANT_CREATORS`, such as `"services"`, `"secret:<hash>"` or `"none"`.
    /// Unset, tests run with `none`.
    pub fn tenant_creators(mut self, creators: impl Into<String>) -> Self {
        self.tenant_creators = Some(creators.into());
        self
    }

    /// Serve the router on `127.0.0.1` at a free port, and use that address
    /// as the public URL, so a CLI can reach the server over HTTP. The router
    /// stays usable in process as well.
    pub fn listening(mut self) -> Self {
        self.listen = true;
        self
    }

    /// Make a fake OIDC issuer Mattrax SSO: Cloud Services' URL is its URL,
    /// so `mattrax` signs people in through it. Needed to confirm enrollments
    /// with [`TestServer::confirm_enrollment`].
    pub fn fake_oidc(mut self) -> Self {
        self.fake_oidc = true;
        self
    }

    pub async fn build(self) -> TestServer {
        install_tls_provider();
        let clock = self.clock.unwrap_or_else(|| Arc::new(SystemClock));
        let oidc = if self.fake_oidc {
            Some(OidcIssuer::start_with_clock(Arc::clone(&clock)).await)
        } else {
            None
        };
        let listener = if self.listen {
            Some(
                tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind test server"),
            )
        } else {
            None
        };
        let public_url = match &listener {
            Some(listener) => format!("http://{}", listener.local_addr().expect("local addr")),
            None => PUBLIC_URL.to_owned(),
        };
        let memory = Arc::new(match self.refused_puts {
            Some(fragment) => MemoryStorage::refusing(fragment),
            None => MemoryStorage::default(),
        });
        let refusing_puts = self.refused_puts.map(|_| Arc::clone(&memory));
        let storage: Arc<dyn Storage> = memory;
        let depot: Arc<Depot> = Arc::new(
            Depot::connect(
                "sqlite::memory:",
                Arc::clone(&clock),
                Arc::new(mttx_domain::SystemEntropy),
            )
            .await
            .expect("sqlite depot"),
        );

        let mut settings = Settings::for_tests(&public_url);
        settings.services_url = self.services_url;
        settings.apns_url = self.apns_url;
        settings.tenant_creators = Some(self.tenant_creators.unwrap_or_else(|| "none".to_owned()));
        if let Some(issuer) = &oidc {
            settings.services_url = Some(issuer.issuer().to_owned());
        }
        settings.management_url = self.management_url.as_deref().map(|template| {
            mttx_api_backend::settings::parse_management_template(template)
                .expect("a valid management URL template")
        });
        settings.trusted_domains = self.trusted_domains;
        settings.origin = self.origin;
        settings.dns_url = DNS_URL.to_owned();
        let inner: Arc<dyn Egress> = match (&self.cloud, self.local_identity_providers) {
            (Some(cloud), _) => Arc::new(cloud.clone()),
            (None, true) => Arc::new(ReqwestEgress::unrestricted("mattrax-test").expect("egress")),
            (None, false) => Arc::new(ReqwestEgress::new("mattrax-test").expect("egress")),
        };
        let egress: Arc<dyn Egress> = Arc::new(WebEgress {
            web: Arc::clone(&self.web),
            inner,
        });
        let (polls, sleeper) = PollGate::new();
        let (background, spawner) = crate::tasks::counted();
        let seams = Seams {
            clock: Arc::clone(&clock),
            sleeper: Arc::new(sleeper),
            spawner: Arc::new(spawner),
            ..Seams::production(Arc::clone(&egress))
        };
        let entropy = Arc::clone(&seams.entropy);
        let (mut state, authority) = ApiState::compose(
            &settings,
            storage,
            depot,
            SecretCrypto::new(self.crypto_key, entropy),
            seams,
        )
        .await
        .expect("api state");

        if settings.services_url.is_some() && self.cloud.is_none() {
            state
                .cloud
                .services
                .set_client_secret(crate::fakes::oidc::CLIENT_SECRET.to_owned());
        }
        ApiState::trust_apple_device_identity_ca(
            &mut state,
            crate::keys::fake_apple_device_ca().0.clone(),
        )
        .expect("trust the fake Apple device CA");

        let connection = self.cloud.is_some().then(|| {
            Background(tokio::spawn(mttx_api_backend::jobs::services::run(
                Arc::clone(&state),
            )))
        });
        validate_app_access(Arc::clone(&state), authority.clone())
            .expect("the app declares its access control");
        let router = Arc::new(app_router(Arc::clone(&state), authority.clone()));
        let listening = listener.map(|listener| {
            let serve =
                ruse_hyper::serve(listener, app_router(Arc::clone(&state), authority.clone()));
            Listening {
                url: public_url.clone(),
                task: tokio::spawn(async move {
                    let _ = serve.await;
                }),
            }
        });
        TestServer {
            state,
            authority,
            router,
            refusing_puts,
            public_url,
            listening,
            oidc,
            web: self.web,
            _connection: connection,
            staged: Mutex::new(BTreeMap::new()),
            polls,
            background,
        }
    }
}

struct Background(tokio::task::JoinHandle<()>);

impl Drop for Background {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// An in-process Mattrax server backed by in-memory SQLite and in-memory
/// file storage.
pub struct TestServer {
    pub state: Arc<ApiState>,
    authority: mttx_authz::Authority,
    pub router: Arc<ruse::Router>,
    /// The storage gate, if the server was built with [`TestServerBuilder::refuse_puts_to`].
    pub refusing_puts: Option<Arc<MemoryStorage>>,
    public_url: String,
    listening: Option<Listening>,
    /// The fake OIDC issuer, if the server was built with [`TestServerBuilder::fake_oidc`].
    pub(crate) oidc: Option<OidcIssuer>,
    /// The DNS answers and web pages the server reaches, which a test can change at any time.
    pub web: Arc<FakeWeb>,
    _connection: Option<Background>,
    /// The bytes of files a test has staged for a tenant, uploaded with the deployment that references them.
    pub(crate) staged: Mutex<BTreeMap<(TenantId, mttx_domain::Sha256), Vec<u8>>>,
    /// Releases the polls of the server's audit streams, one at a time.
    pub polls: PollGate,
    /// The background work the server's requests started.
    pub background: crate::tasks::Tasks,
}

struct Listening {
    url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A tenant with an owner, whose genesis deployment makes the owner an
/// administrator, and the owner's credential.
#[derive(Clone, Debug)]
pub struct TestTenant {
    pub id: TenantId,
    pub owner: Email,
    pub token: Credential,
}

impl TestServer {
    /// The composition's authority, for test code that drives the jobs and handlers directly.
    /// Grants still come only from the `testing` minter.
    pub fn authority(&self) -> mttx_authz::Authority {
        self.authority.clone()
    }

    pub async fn new() -> Self {
        Self::builder().build().await
    }

    pub fn builder() -> TestServerBuilder {
        TestServerBuilder {
            services_url: Some("http://services.invalid".to_owned()),
            apns_url: "http://apns.invalid".to_owned(),
            crypto_key: [7u8; 32],
            clock: None,
            cloud: None,
            tenant_creators: None,
            fake_oidc: false,
            listen: false,
            refused_puts: None,
            management_url: None,
            trusted_domains: Vec::new(),
            origin: OriginSettings::default(),
            local_identity_providers: false,
            web: Arc::new(FakeWeb::default()),
        }
    }

    /// The address a listening server answers on, such as `http://127.0.0.1:9123`.
    /// Panics unless the server was built with [`TestServerBuilder::listening`].
    pub fn base_url(&self) -> &str {
        &self
            .listening
            .as_ref()
            .expect("server is not listening")
            .url
    }

    pub fn depot(&self) -> &Depot {
        self.state.store.depot.as_ref()
    }

    /// An unauthenticated request.
    pub fn request(&self, method: Method, path: impl Into<String>) -> TestRequest<'_> {
        TestRequest::new(&*self.router, method, path.into())
    }

    pub fn get(&self, path: impl Into<String>) -> TestRequest<'_> {
        self.request(Method::GET, path)
    }

    pub fn post(&self, path: impl Into<String>) -> TestRequest<'_> {
        self.request(Method::POST, path)
    }

    pub fn put(&self, path: impl Into<String>) -> TestRequest<'_> {
        self.request(Method::PUT, path)
    }

    pub fn patch(&self, path: impl Into<String>) -> TestRequest<'_> {
        self.request(Method::PATCH, path)
    }

    pub fn delete(&self, path: impl Into<String>) -> TestRequest<'_> {
        self.request(Method::DELETE, path)
    }

    /// A request with `method` and `path`, signed as `credential`: the
    /// session's DPoP token and a proof for this exact request, issued at the
    /// server's clock so the server accepts it at any time the clock reads.
    pub fn request_as(
        &self,
        method: Method,
        path: impl Into<String>,
        credential: &Credential,
    ) -> TestRequest<'_> {
        let path = path.into();
        let url = format!("{}{}", self.public_url, path);
        let request = self.request(method.clone(), path);
        credential.apply(request, method.as_str(), &url, self.state.now())
    }

    pub fn get_as(&self, path: impl Into<String>, credential: &Credential) -> TestRequest<'_> {
        self.request_as(Method::GET, path, credential)
    }

    pub fn post_as(&self, path: impl Into<String>, credential: &Credential) -> TestRequest<'_> {
        self.request_as(Method::POST, path, credential)
    }

    pub fn put_as(&self, path: impl Into<String>, credential: &Credential) -> TestRequest<'_> {
        self.request_as(Method::PUT, path, credential)
    }

    pub fn patch_as(&self, path: impl Into<String>, credential: &Credential) -> TestRequest<'_> {
        self.request_as(Method::PATCH, path, credential)
    }

    pub fn delete_as(&self, path: impl Into<String>, credential: &Credential) -> TestRequest<'_> {
        self.request_as(Method::DELETE, path, credential)
    }

    /// Create a tenant named "Acme" owned by a fresh account.
    pub async fn tenant(&self) -> TestTenant {
        self.tenant_named("Acme").await
    }

    /// Create a tenant whose genesis deployment grants a fresh owner the
    /// `administrator` role through `mattrax`, and return the owner's
    /// credential. With Cloud Services off, the owner is granted through a
    /// tenant OIDC provider, `test-idp`, instead.
    pub async fn tenant_named(&self, name: &str) -> TestTenant {
        let owner = unique_email("owner");
        let id = crate::new_id::<TenantId>();
        let mut config = match self.state.cloud.mattrax {
            Some(_) => minimal_config(&id, &owner),
            None => offline_config(&id, &owner),
        };
        config.tenant.name = name.to_owned();
        self.state
            .compile_access(&config, &Default::default())
            .expect("compile access");
        let sha = self.store_config(&id, &config).await;
        let created = self
            .depot()
            .tenant_create(
                &tenant_grant::<TenantsCreate>(&id),
                mttx_depot::NewTenant {
                    id: id.clone(),
                    name: name.to_owned(),
                    created_at: crate::now(),
                    audit_retention_days: mttx_config_schema::DEFAULT_AUDIT_RETENTION_DAYS,
                },
                mttx_depot::NewDeployment {
                    message: Some("genesis".to_owned()),
                    ..mttx_depot::NewDeployment::of(
                        crate::new_id::<mttx_domain::DeploymentId>(),
                        sha,
                    )
                },
            )
            .await
            .expect("create tenant");
        assert!(
            matches!(created, mttx_depot::TenantCreate::Created(_)),
            "tenant was not created"
        );
        let token = match self.state.cloud.mattrax {
            Some(_) => self.session_for(&owner).await,
            None => {
                self.session_through(
                    &Origin::Tenant(id.clone(), TEST_IDP.to_owned()),
                    &mttx_config_schema::oidc_identity(TEST_IDP_ISSUER, TEST_IDP_CLIENT),
                    &owner,
                )
                .await
            }
        };
        TestTenant { id, owner, token }
    }

    /// Store `config` as a new deployment of the tenant and approve it, without
    /// going through the API.
    pub async fn activate_config(
        &self,
        tenant: &TenantId,
        config: &mttx_config_schema::ResolvedConfig,
    ) {
        let sha = self.store_config(tenant, config).await;
        self.state
            .compile_access(config, &Default::default())
            .expect("compile access");
        let created = self
            .depot()
            .deployment_create(
                &tenant_grant::<DeploymentsWrite>(tenant),
                mttx_depot::NewDeployment {
                    message: Some("test deployment".to_owned()),
                    ..mttx_depot::NewDeployment::of(
                        crate::new_id::<mttx_domain::DeploymentId>(),
                        sha,
                    )
                },
            )
            .await
            .expect("create deployment");
        let mttx_depot::DeploymentCreate::Created(deployment) = created else {
            panic!("deployment was not created");
        };
        self.depot()
            .deployment_approve(
                &tenant_grant::<DeploymentsApprove>(tenant),
                deployment.id,
                mttx_depot::ActivationPlan {
                    force: true,
                    domain: None,
                    management_host: None,
                    warnings: Vec::new(),
                    audit_retention_days: mttx_config_schema::DEFAULT_AUDIT_RETENTION_DAYS,
                    verified_domain: false,
                },
            )
            .await
            .expect("approve deployment");
    }

    async fn store_config(
        &self,
        tenant: &TenantId,
        config: &mttx_config_schema::ResolvedConfig,
    ) -> mttx_domain::Sha256 {
        let bytes = serde_json::to_vec(config).expect("serialize config");
        let hex: String = sha2::Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let sha = mttx_domain::Sha256::from_hex(hex).expect("sha256");
        self.state
            .store
            .storage
            .put(
                &mttx_api_backend::deploy::keys::object_key(tenant, ObjectKind::Config, &sha),
                &bytes,
            )
            .await
            .expect("store config");
        sha
    }

    /// The identity key of the `mattrax` provider. Panics when Cloud Services is off.
    pub fn mattrax_identity(&self) -> String {
        self.state
            .mattrax_identity()
            .expect("Mattrax SSO needs Cloud Services on")
    }

    /// The fake issuer that is Mattrax SSO. Panics unless the server was built
    /// with [`TestServerBuilder::fake_oidc`].
    pub fn mattrax_idp(&self) -> &OidcIssuer {
        self.oidc
            .as_ref()
            .expect("build the server with fake_oidc() to use Mattrax SSO")
    }

    /// The server key's ID. Panics when Cloud Services is off.
    pub async fn server_key_id(&self) -> String {
        mttx_api_backend::jobs::services::key_id(&self.state)
            .await
            .expect("read the server key")
            .expect("the server key needs Cloud Services on")
    }

    /// The server's public origin.
    pub fn public_url(&self) -> &str {
        &self.public_url
    }

    /// Advances `clock` by `seconds`, checking `credential`'s session after each step. A sign-in
    /// that goes twelve hours without a check lapses, so the clock moves in steps of at most six
    /// hours, as a client that keeps using its sign-in would.
    pub async fn advance_clock(
        &self,
        clock: &crate::TestClock,
        credential: &Credential,
        seconds: i64,
    ) {
        let mut remaining = seconds;
        while remaining > 0 {
            let step = remaining.min(6 * 60 * 60);
            clock.advance(step);
            remaining -= step;
            self.get_as("/api/v1/auth/session", credential)
                .send()
                .await
                .assert_status(StatusCode::OK);
        }
    }

    /// A credential for `email` signed in through `mattrax`. The session is
    /// bound to a fresh DPoP key.
    pub async fn session_for(&self, email: &Email) -> Credential {
        self.session_through(&Origin::Mattrax, &self.mattrax_identity(), email)
            .await
    }

    /// A credential for `email` signed in through the provider with identity
    /// key `provider`, from `origin`.
    pub async fn session_through(
        &self,
        origin: &Origin,
        provider: &str,
        email: &Email,
    ) -> Credential {
        let key = crate::keys::DpopKey::generate();
        let claims = serde_json::json!({ "sub": email.as_str(), "email": email.as_str(), "email_verified": true });
        let identity = identity::sign_in::identity_from_claims(provider, email.as_str(), &claims);
        let idp_refresh_token = match (origin, &self.oidc) {
            (Origin::Mattrax, Some(idp)) => {
                let refresh = format!("refresh-{}", crate::new_ulid());
                idp.grant(
                    &refresh,
                    serde_json::json!({
                        "aud": self.server_key_id().await,
                        "sub": email.as_str(),
                        "email": email.as_str(),
                        "email_verified": true,
                    }),
                );
                Some(
                    self.state
                        .secrets
                        .crypto
                        .encrypt_string(identity::sign_in::SECRET_PURPOSE, &refresh)
                        .expect("seal the refresh token"),
                )
            }
            _ => None,
        };
        let sign_in = identity::sign_in::SignIn {
            identity,
            origin: origin.clone(),
            idp_refresh_token,
        };
        let secret = sessions::create(&self.state.env(), &sign_in, Some(key.thumbprint()))
            .await
            .expect("create session");
        Credential { secret, key }
    }
}

const TEST_IDP: &str = "test-idp";
const TEST_IDP_ISSUER: &str = "https://test-idp.example.test";
const TEST_IDP_CLIENT: &str = "mattrax";

/// A tenant's configuration for a server with Cloud Services off: the owner
/// is an administrator through the tenant's own OIDC provider, `test-idp`.
fn offline_config(tenant: &TenantId, owner: &Email) -> mttx_config_schema::ResolvedConfig {
    serde_json::from_value(serde_json::json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "providers": [{
                "id": TEST_IDP,
                "name": "Test IdP",
                "oidc": { "issuer": TEST_IDP_ISSUER, "client_id": TEST_IDP_CLIENT },
            }],
            "access": [{ "provider": TEST_IDP, "email": owner.as_str(), "role": "administrator" }],
        },
    }))
    .expect("offline config")
}

/// The actor that records the genesis deployment.
pub fn system_grant<C: mttx_authz::SystemCapability>(
    tenant: &TenantId,
) -> Grant<C, mttx_authz::Tenant, mttx_authz::System> {
    mint(
        mttx_authz::System { task: C::TASK },
        mttx_authz::Tenant { id: tenant.clone() },
    )
}

pub fn tenant_grant<R: Requirement>(tenant: &TenantId) -> Grant<R> {
    let identity = Identity::new(
        CallerIdentity {
            actor: genesis_actor(),
            claims: BTreeMap::new(),
        },
        mttx_domain::audit::Credential::Cookie,
        None,
        None,
        None,
    );
    mint(identity, mttx_authz::Tenant { id: tenant.clone() })
}

fn genesis_actor() -> mttx_domain::Actor {
    mttx_domain::Actor {
        provider: "test".to_owned(),
        subject: "test".to_owned(),
        email: None,
    }
}
