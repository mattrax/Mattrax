use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use http::Method;
use mttx_api::Registration;
use mttx_api_backend::crypto::{SecretCrypto, TokenPrefix, format_token, hash_secret};
use mttx_api_backend::mail::{MailError, Mailer};
use mttx_api_backend::state::ApiState;
use mttx_api_backend::{apple_device, auth_ui, enrollment, oauth, sso};
use mttx_depot::{Depot, NewSession, NewTenant};
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::{Email, SessionId, SessionKind, SessionPrincipal, TenantId, Timestamp, TokenId};
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;

use crate::request::TestRequest;
use crate::util::{TestDir, all_scopes};

pub const PUBLIC_URL: &str = "http://mattrax.test";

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
}

/// Configures a [`TestServer`].
pub struct TestServerBuilder {
    admin_token: Option<String>,
    registration: Registration,
    mail: bool,
    services_url: String,
    apns_url: String,
    crypto_key: [u8; 32],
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

    pub async fn build(self) -> TestServer {
        let dir = TestDir::new("server");
        let storage: Arc<dyn Storage> = Arc::new(
            FsStorage::from_url(&format!("fs://{}", dir.join("storage").display()))
                .expect("fs storage"),
        );
        let depot: Arc<dyn Depot> = Arc::new(
            SqliteDepot::connect("sqlite::memory:")
                .await
                .expect("sqlite depot"),
        );
        let mail = MailBox::default();
        let mailer: Option<Arc<dyn Mailer>> =
            self.mail.then(|| Arc::new(mail.clone()) as Arc<dyn Mailer>);
        let state = ApiState::new_with_urls(
            storage,
            depot,
            SecretCrypto::new(self.crypto_key),
            mailer,
            Some(PUBLIC_URL.to_owned()),
            self.admin_token,
            self.registration,
            self.services_url,
            self.apns_url,
        );
        let router = app_router(&state);
        TestServer {
            state,
            router,
            mail,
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
    _dir: TestDir,
}

/// A tenant with an owner account and an access token holding every scope.
#[derive(Clone, Debug)]
pub struct TestTenant {
    pub id: TenantId,
    pub owner: Email,
    pub token: String,
}

impl TestTenant {
    /// The API path under this tenant, such as `tenant.path("/devices")`.
    pub fn path(&self, suffix: impl std::fmt::Display) -> String {
        format!("/api/v1/tenants/{}{suffix}", self.id)
    }

    /// A GET to `server` authorised as this tenant's owner.
    pub fn get<'a>(&self, server: &'a TestServer, path: impl Into<String>) -> TestRequest<'a> {
        server.get(path).bearer(&self.token)
    }

    pub fn post<'a>(&self, server: &'a TestServer, path: impl Into<String>) -> TestRequest<'a> {
        server.post(path).bearer(&self.token)
    }

    pub fn put<'a>(&self, server: &'a TestServer, path: impl Into<String>) -> TestRequest<'a> {
        server.put(path).bearer(&self.token)
    }

    pub fn patch<'a>(&self, server: &'a TestServer, path: impl Into<String>) -> TestRequest<'a> {
        server.patch(path).bearer(&self.token)
    }

    pub fn delete<'a>(&self, server: &'a TestServer, path: impl Into<String>) -> TestRequest<'a> {
        server.delete(path).bearer(&self.token)
    }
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
        }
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
        let id = TenantId::generate();
        self.depot()
            .tenant_create(
                NewTenant {
                    id: id.clone(),
                    name: name.to_owned(),
                    created_at: Timestamp::now(),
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
        let token_id = TokenId::generate();
        let secret = format!("test-secret-{}", ulid::Ulid::generate());
        let now = Timestamp::now();
        let session = NewSession {
            scopes: scopes.to_owned(),
            access_id: Some(token_id.clone()),
            access_secret_sha256: Some(hash_secret(&secret)),
            ..basic_session(email, now)
        };
        self.depot()
            .session_create(session)
            .await
            .expect("create session");
        format_token(TokenPrefix::Access, &token_id, &secret)
    }
}

/// An OAuth account session with default client and lifetime fields.
pub fn basic_session(email: &Email, now: Timestamp) -> NewSession {
    NewSession {
        email: email.clone(),
        session_id: SessionId::generate(),
        kind: SessionKind::OAuth,
        principal: SessionPrincipal::Account,
        client_id: "mttx-cli".to_owned(),
        scopes: String::new(),
        idp: None,
        refresh_id: None,
        refresh_secret_sha256: None,
        access_id: None,
        access_secret_sha256: None,
        created_at: now,
        session_expires_at: now.add_days(1),
        access_expires_at: Some(now.add_minutes(60)),
    }
}

/// A unique email address on `example.test`.
pub fn unique_email(tag: &str) -> Email {
    Email::parse(format!(
        "{tag}-{}@example.test",
        ulid::Ulid::generate().to_string().to_lowercase()
    ))
    .expect("valid email")
}
