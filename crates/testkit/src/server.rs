use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use http::Method;
use mttx_api::Registration;
use mttx_api_backend::crypto::{SecretCrypto, TokenPrefix, format_token, hash_secret};
use mttx_api_backend::mail::{MailError, Mailer};
use mttx_api_backend::oidc::OidcVerifier;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::state::{ApiState, Seams};
use mttx_api_backend::{apple_device, auth_ui, enrollment, install_tls_provider, oauth, sso};
use mttx_depot::{Depot, NewSession, NewTenant};
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::{
    Clock, Email, SessionId, SessionKind, SessionPrincipal, SystemClock, TenantId, TokenId,
};
use mttx_egress::{Egress, ReqwestEgress};
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;

use ruse::test::TestRequest;

use crate::util::{TestDir, all_scopes};

pub const PUBLIC_URL: &str = "http://mattrax.test";
const TEST_ADMIN_TOKEN: &str = "test-admin-token";
const TEST_EMAIL_FROM: &str = "Mattrax <noreply@mattrax.test>";

/// One sign-in code sent by the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedMail {
    pub to: String,
    pub code: String,
}

/// Records every sign-in code instead of sending it.
#[derive(Clone, Default)]
pub struct MailBox(Arc<Mutex<Vec<CapturedMail>>>);

impl MailBox {
    pub fn all(&self) -> Vec<CapturedMail> {
        self.0.lock().expect("mailbox lock").clone()
    }

    /// The latest code sent to `to`.
    pub fn code_for(&self, to: &str) -> Option<String> {
        self.all()
            .into_iter()
            .rev()
            .find(|mail| mail.to.eq_ignore_ascii_case(to))
            .map(|mail| mail.code)
    }
}

#[async_trait]
impl Mailer for MailBox {
    async fn send_code(&self, to: &Email, code: &str) -> Result<(), MailError> {
        self.0.lock().expect("mailbox lock").push(CapturedMail {
            to: to.as_str().to_owned(),
            code: code.to_owned(),
        });
        Ok(())
    }

    async fn send_raw(&self, _to: &Email, _subject: &str, _body: &str) -> Result<(), MailError> {
        Ok(())
    }
}

/// Configures a [`TestServer`].
pub struct TestServerBuilder {
    admin_token: Option<String>,
    registration: Registration,
    mail: bool,
    services_url: String,
    apns_url: String,
    crypto_key: [u8; 32],
    clock: Option<Arc<dyn Clock>>,
    cloud_platform_key: Option<String>,
    ses_url: Option<String>,
    github_jwks_url: Option<String>,
    listen: bool,
}

impl TestServerBuilder {
    /// Set `MATTRAX_ADMIN_TOKEN`.
    pub fn admin_token(mut self, token: &str) -> Self {
        self.admin_token = Some(token.to_owned());
        self
    }

    pub fn registration(mut self, registration: Registration) -> Self {
        self.registration = registration;
        self
    }

    /// Run without a mailer, so email sign-in is unavailable.
    pub fn without_mail(mut self) -> Self {
        self.mail = false;
        self
    }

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

    /// Send tenant email through SES at `url`, usually a [`crate::FakeHttp`], as
    /// Mattrax Cloud does.
    pub fn ses_url(mut self, url: impl Into<String>) -> Self {
        self.ses_url = Some(url.into());
        self
    }

    /// Accept GitHub Actions OIDC tokens issued by `github`.
    pub fn github(mut self, github: &crate::GithubActions) -> Self {
        self.github_jwks_url = Some(github.jwks_url());
        self
    }

    /// Serve the router on `127.0.0.1` at a free port, and use that address
    /// as the public URL, so a CLI can reach the server over HTTP. The router
    /// stays usable in process as well.
    pub fn listening(mut self) -> Self {
        self.listen = true;
        self
    }

    pub async fn build(self) -> TestServer {
        install_tls_provider();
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
        let mail = MailBox::default();

        let mut settings = Settings::for_tests(&public_url);
        settings.admin_token = match (self.admin_token, &self.registration) {
            (None, Registration::Admin) => Some(TEST_ADMIN_TOKEN.to_owned()),
            (token, _) => token,
        };
        if matches!(self.registration, Registration::Open) {
            settings.smtp_url = Some("log:".to_owned());
            settings.email_from = Some(TEST_EMAIL_FROM.to_owned());
        }
        settings.aws_region = self
            .cloud_platform_key
            .as_ref()
            .map(|_| "us-east-1".to_owned());
        settings.registration = Some(
            match self.registration {
                Registration::Disabled => "disabled",
                Registration::Admin => "admin",
                Registration::Open => "open",
            }
            .to_owned(),
        );
        settings.services_url = self.services_url;
        settings.apns_url = self.apns_url;
        settings.cloud_platform_key = self.cloud_platform_key;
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

        let inner = Arc::get_mut(&mut state).expect("unshared state");
        inner.mailer = self.mail.then(|| Arc::new(mail.clone()) as Arc<dyn Mailer>);
        if let Some(url) = self.github_jwks_url {
            inner.oidc = OidcVerifier::with_jwks_url(clock, egress, url);
        }
        if let Some(url) = self.ses_url {
            let credentials = mttx_aws::CredentialsProvider::fixed(mttx_aws::Credentials {
                access_key_id: "AKIDTEST".to_owned(),
                secret_access_key: "test-secret".to_owned(),
                session_token: Some("test-token".to_owned()),
            });
            inner.ses = Some(
                mttx_aws::Ses::with_endpoint(
                    "us-east-1",
                    url::Url::parse(&url).expect("SES URL"),
                    credentials,
                )
                .expect("SES client"),
            );
        }
        ApiState::trust_apple_device_identity_ca(
            &mut state,
            crate::apple::fake_apple_device_ca().0.clone(),
        )
        .expect("trust the fake Apple device CA");

        let router = app_router(&state);
        let listening = listener.map(|listener| {
            let serve = ruse_hyper::serve(listener, app_router(&state));
            Listening {
                url: public_url,
                task: tokio::spawn(async move {
                    let _ = serve.await;
                }),
            }
        });
        TestServer {
            state,
            router,
            mail,
            listening,
            _dir: dir,
        }
    }
}

/// The routes `mattrax serve` mounts, without the OpenAPI, static asset and
/// tracing layers.
fn app_router(state: &Arc<ApiState>) -> ruse::Router {
    let mut router = ruse::Router::new()
        .group(auth_ui::auth_ui(Arc::clone(state)))
        .group(enrollment::enrollment(Arc::clone(state)))
        .group(sso::sso(Arc::clone(state)))
        .group(oauth::oauth(Arc::clone(state)))
        .nest("/api/v1", mttx_api_backend::router(Arc::clone(state)));
    for endpoint in apple_device::routes(Arc::clone(state)) {
        router = router.with(endpoint);
    }
    router
}

/// An in-process Mattrax server backed by in-memory SQLite and a temporary
/// file store.
pub struct TestServer {
    pub state: Arc<ApiState>,
    pub router: ruse::Router,
    /// Sign-in codes the server has sent.
    pub mail: MailBox,
    listening: Option<Listening>,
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

/// A tenant with an owner account and an access token holding every scope.
#[derive(Clone, Debug)]
pub struct TestTenant {
    pub id: TenantId,
    pub owner: Email,
    pub token: String,
}

impl TestServer {
    pub async fn new() -> Self {
        Self::builder().build().await
    }

    pub fn builder() -> TestServerBuilder {
        TestServerBuilder {
            admin_token: None,
            registration: Registration::Disabled,
            mail: true,
            services_url: "http://services.invalid".to_owned(),
            apns_url: "http://apns.invalid".to_owned(),
            crypto_key: [7u8; 32],
            clock: None,
            cloud_platform_key: None,
            ses_url: None,
            github_jwks_url: None,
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

    /// Create a tenant named "Acme" owned by a fresh account, plus an access
    /// token for that account with every scope.
    pub async fn tenant(&self) -> TestTenant {
        self.tenant_named("Acme").await
    }

    pub async fn tenant_named(&self, name: &str) -> TestTenant {
        let owner = unique_email("owner");
        let id = crate::new_id::<TenantId>();
        self.depot()
            .tenant_create(
                NewTenant {
                    id: id.clone(),
                    name: name.to_owned(),
                    created_at: crate::now(),
                },
                &owner,
            )
            .await
            .expect("create tenant");
        let token = self.token_for(&owner, &all_scopes()).await;
        TestTenant { id, owner, token }
    }

    /// Issue an OAuth access token for `email` with the space separated
    /// `scopes`. The account does not need access to any tenant.
    pub async fn token_for(&self, email: &Email, scopes: &str) -> String {
        self.issue_token(email, scopes, None).await
    }

    /// Issue an access token like `token_for`, from a session that the SSO
    /// provider `idp` signed in.
    pub async fn sso_token_for(&self, email: &Email, scopes: &str, idp: &str) -> String {
        self.issue_token(email, scopes, Some(idp)).await
    }

    async fn issue_token(&self, email: &Email, scopes: &str, idp: Option<&str>) -> String {
        let token_id = crate::new_id::<TokenId>();
        let secret = format!("test-secret-{}", crate::new_ulid());
        let now = crate::now();
        self.depot()
            .session_create(NewSession {
                email: email.clone(),
                session_id: crate::new_id::<SessionId>(),
                kind: SessionKind::OAuth,
                principal: SessionPrincipal::Account,
                client_id: "mttx-cli".to_owned(),
                scopes: scopes.to_owned(),
                idp: idp.map(str::to_owned),
                refresh_id: None,
                refresh_secret_sha256: None,
                access_id: Some(token_id.clone()),
                access_secret_sha256: Some(hash_secret(&secret)),
                created_at: now,
                session_expires_at: now.add_days(1),
                access_expires_at: Some(now.add_minutes(60)),
            })
            .await
            .expect("create session");
        format_token(TokenPrefix::Access, &token_id, &secret)
    }
}

/// A unique email address on `example.test`.
pub fn unique_email(tag: &str) -> Email {
    Email::parse(format!(
        "{tag}-{}@example.test",
        crate::new_ulid().to_string().to_lowercase()
    ))
    .expect("valid email")
}
