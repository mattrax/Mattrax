use std::sync::Arc;

use http::Method;
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::state::{ApiState, Seams};
use mttx_api_backend::{apple_device, install_tls_provider, sessions};
use mttx_depot::Depot;
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::{Clock, Email, SystemClock, TenantId};
use mttx_egress::{Egress, ReqwestEgress};
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;
use ruse::test::TestRequest;
use sha2::Digest as _;

use crate::auth::Credential;
use crate::oidc::OidcIssuer;
use crate::util::{TestDir, minimal_config};

pub const PUBLIC_URL: &str = "http://mattrax.test";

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
    services_url: String,
    apns_url: String,
    crypto_key: [u8; 32],
    clock: Option<Arc<dyn Clock>>,
    cloud_platform_key: Option<String>,
    sso_oidc_issuer: Option<String>,
    sso_oidc_client_id: Option<String>,
    sso_max_session_age: Option<String>,
    login_claim: Option<String>,
    fake_oidc: bool,
    listen: bool,
}

impl TestServerBuilder {
    /// Point the signing service client at `url`, usually a [`crate::FakeHttp`].
    pub fn services_url(mut self, url: impl Into<String>) -> Self {
        self.services_url = url.into();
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

    /// Set `MATTRAX_CLOUD_PLATFORM_KEY` to the base64 PKCS#8 key.
    pub fn cloud_platform_key(mut self, key_base64: impl Into<String>) -> Self {
        self.cloud_platform_key = Some(key_base64.into());
        self
    }

    /// Make the server's own sign-in an OIDC provider: `MATTRAX_SSO_OIDC_ISSUER`
    /// and `MATTRAX_SSO_OIDC_CLIENT_ID`.
    pub fn server_oidc(mut self, issuer: impl Into<String>, client_id: impl Into<String>) -> Self {
        self.sso_oidc_issuer = Some(issuer.into());
        self.sso_oidc_client_id = Some(client_id.into());
        self
    }

    /// Set `MATTRAX_SSO_MAX_SESSION_AGE`, such as `"1h"`.
    pub fn max_session_age(mut self, age: impl Into<String>) -> Self {
        self.sso_max_session_age = Some(age.into());
        self
    }

    /// Set `MATTRAX_LOGIN_CLAIM`, such as `"groups=mattrax-users"`.
    pub fn login_claim(mut self, claim: impl Into<String>) -> Self {
        self.login_claim = Some(claim.into());
        self
    }

    /// Serve the router on `127.0.0.1` at a free port, and use that address
    /// as the public URL, so a CLI can reach the server over HTTP. The router
    /// stays usable in process as well.
    pub fn listening(mut self) -> Self {
        self.listen = true;
        self
    }

    /// Sign people in through a fake OIDC issuer, as the server provider.
    /// Owners of test tenants sign in with `email_domain=example.test`. Needed
    /// to approve enrollments with [`TestServer::approve_enrollment`].
    pub fn fake_oidc(mut self) -> Self {
        self.fake_oidc = true;
        self
    }

    pub async fn build(self) -> TestServer {
        install_tls_provider();
        let oidc = if self.fake_oidc {
            Some(OidcIssuer::start().await)
        } else {
            None
        };
        let dir = TestDir::new("server");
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
        let clock = self.clock.unwrap_or_else(|| Arc::new(SystemClock));
        let storage: Arc<dyn Storage> = Arc::new(
            FsStorage::from_url(&format!("fs://{}", dir.join("storage").display()))
                .expect("fs storage"),
        );
        let depot: Arc<dyn Depot> = Arc::new(
            SqliteDepot::connect("sqlite::memory:", Arc::clone(&clock))
                .await
                .expect("sqlite depot"),
        );

        let mut settings = Settings::for_tests(&public_url);
        settings.services_url = self.services_url;
        settings.apns_url = self.apns_url;
        settings.cloud_platform_key = self.cloud_platform_key;
        match &oidc {
            Some(issuer) => {
                settings.sso_oidc_issuer = Some(issuer.issuer().to_owned());
                settings.sso_oidc_client_id = Some("client-123".to_owned());
                settings.login_claim = Some("email_domain=example.test".to_owned());
            }
            None => {
                settings.sso_oidc_issuer = self.sso_oidc_issuer;
                settings.sso_oidc_client_id = self.sso_oidc_client_id;
                settings.login_claim = self.login_claim;
            }
        }
        settings.sso_max_session_age = self.sso_max_session_age;
        let egress: Arc<dyn Egress> = Arc::new(ReqwestEgress::new().expect("egress"));
        let seams = Seams {
            clock: Arc::clone(&clock),
            ..Seams::production(Arc::clone(&egress))
        };
        let entropy = Arc::clone(&seams.entropy);
        let mut state = ApiState::new(
            &settings,
            storage,
            depot,
            SecretCrypto::new(self.crypto_key, entropy),
            seams,
        )
        .expect("api state");

        ApiState::trust_apple_device_identity_ca(
            &mut state,
            crate::apple::fake_apple_device_ca().0.clone(),
        )
        .expect("trust the fake Apple device CA");

        let router = app_router(&state);
        let listening = listener.map(|listener| {
            let serve = ruse_hyper::serve(listener, app_router(&state));
            Listening {
                url: public_url.clone(),
                task: tokio::spawn(async move {
                    let _ = serve.await;
                }),
            }
        });
        TestServer {
            state,
            router,
            public_url,
            listening,
            oidc,
            _dir: dir,
        }
    }
}

/// The routes `mattrax serve` mounts, without the OpenAPI, static asset and
/// tracing layers.
fn app_router(state: &Arc<ApiState>) -> ruse::Router {
    let mut router = ruse::Router::new()
        .nest("/api/v1", mttx_api_backend::router(Arc::clone(state)))
        .merge(mttx_api_backend::root_auth_router(Arc::clone(state)));
    for endpoint in apple_device::routes(Arc::clone(state)) {
        router = router.with(endpoint);
    }
    for endpoint in mttx_api_backend::handlers_services::callback_routes(Arc::clone(state)) {
        router = router.with(endpoint);
    }
    router
}

/// An in-process Mattrax server backed by in-memory SQLite and a temporary
/// file store.
pub struct TestServer {
    pub state: Arc<ApiState>,
    pub router: ruse::Router,
    public_url: String,
    listening: Option<Listening>,
    /// The fake OIDC issuer, if the server was built with [`TestServerBuilder::fake_oidc`].
    pub(crate) oidc: Option<OidcIssuer>,
    _dir: TestDir,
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
    pub async fn new() -> Self {
        Self::builder().build().await
    }

    pub fn builder() -> TestServerBuilder {
        TestServerBuilder {
            services_url: "http://services.invalid".to_owned(),
            apns_url: "http://apns.invalid".to_owned(),
            crypto_key: [7u8; 32],
            clock: None,
            cloud_platform_key: None,
            sso_oidc_issuer: None,
            sso_oidc_client_id: None,
            sso_max_session_age: None,
            login_claim: Some("groups=mattrax-users".to_owned()),
            fake_oidc: false,
            listen: false,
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

    pub fn depot(&self) -> &dyn Depot {
        self.state.depot.as_ref()
    }

    /// An unauthenticated request.
    pub fn request(&self, method: Method, path: impl Into<String>) -> TestRequest<'_> {
        TestRequest::new(&self.router, method, path.into())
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
    /// session's DPoP token and a proof for this exact request.
    pub fn request_as(
        &self,
        method: Method,
        path: impl Into<String>,
        credential: &Credential,
    ) -> TestRequest<'_> {
        let path = path.into();
        let url = format!("{}{}", self.public_url, path);
        let request = self.request(method.clone(), path);
        credential.apply(request, method.as_str(), &url)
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
    /// `administrator` role on the server provider, and return the owner's
    /// credential.
    pub async fn tenant_named(&self, name: &str) -> TestTenant {
        let owner = unique_email("owner");
        let id = crate::new_id::<TenantId>();
        let mut config = minimal_config(&id, &owner);
        config.tenant.name = name.to_owned();
        let access = self
            .state
            .compile_access(&config, &Default::default())
            .expect("compile access");
        let sha = self.store_config(&id, &config).await;
        let created = self
            .depot()
            .tenant_create(
                mttx_depot::NewTenant {
                    id: id.clone(),
                    name: name.to_owned(),
                    enrollment_token: format!("enrollment-{}", crate::new_ulid()),
                    created_at: crate::now(),
                },
                mttx_depot::NewDeployment {
                    config: sha,
                    message: Some("genesis".to_owned()),
                    secrets: Vec::new(),
                    files: Vec::new(),
                    warnings: Vec::new(),
                },
                &genesis_actor(),
                &access.index_rows(),
                None,
            )
            .await
            .expect("create tenant");
        assert!(
            matches!(created, mttx_depot::TenantCreate::Created(_)),
            "tenant was not created"
        );
        let token = self.session_for(&owner).await;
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
        let access = self
            .state
            .compile_access(config, &Default::default())
            .expect("compile access");
        let created = self
            .depot()
            .deployment_create(
                tenant,
                mttx_depot::NewDeployment {
                    config: sha,
                    message: Some("test deployment".to_owned()),
                    secrets: Vec::new(),
                    files: Vec::new(),
                    warnings: Vec::new(),
                },
                &genesis_actor(),
            )
            .await
            .expect("create deployment");
        let mttx_depot::DeploymentCreate::Created(deployment) = created else {
            panic!("deployment was not created");
        };
        self.depot()
            .deployment_approve(
                tenant,
                deployment.version,
                &genesis_actor(),
                mttx_depot::ActivationPlan {
                    force: true,
                    grants: access.index_rows(),
                    domain: None,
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
            .storage
            .put(&mttx_api_backend::state::config_key(tenant, &sha), &bytes)
            .await
            .expect("store config");
        sha
    }

    /// A credential for `email` signed in through the server's provider. The
    /// session is bound to a fresh DPoP key.
    pub async fn session_for(&self, email: &Email) -> Credential {
        let key = crate::dpop::DpopKey::generate();
        let claims = serde_json::json!({ "sub": email.as_str(), "email": email.as_str(), "email_verified": true });
        let identity = sessions::identity_from_claims(
            &self.state.server_provider.identity,
            email.as_str(),
            &claims,
            true,
        );
        let secret = sessions::create(
            &self.state,
            &identity,
            "server",
            Some(key.thumbprint()),
            None,
        )
        .await
        .expect("create session");
        Credential { secret, key }
    }
}

/// The actor that records the genesis deployment.
fn genesis_actor() -> mttx_domain::Actor {
    mttx_domain::Actor {
        provider: "test".to_owned(),
        subject: "test".to_owned(),
        email: None,
    }
}
