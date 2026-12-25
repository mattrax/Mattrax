#![allow(dead_code)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use http::{HeaderMap, Request, Response, StatusCode};
use http_body_util::Full;
use mttx_api::Registration;
use mttx_api_backend::auth_ui;
use mttx_api_backend::crypto::{self, SecretCrypto, TokenPrefix};
use mttx_api_backend::enrollment;
use mttx_api_backend::install_tls_provider;
use mttx_api_backend::mail::{MailError, Mailer};
use mttx_api_backend::oauth;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::sso;
use mttx_api_backend::state::{ApiState, Seams, config_key};
use mttx_config_schema::{ResolvedConfig, TenantConfig};
use mttx_depot::{
    DeploymentApprove, DeploymentCreate, Depot, NewDeployment, NewSession, NewTenant,
};
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::{
    Actor, Clock, DeploymentVersion, Email, SecretRef, SessionId, SessionKind, SessionPrincipal,
    Sha256, TenantId, Timestamp, TokenId,
};
use mttx_egress::{Egress, ReqwestEgress};
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;
use ruse::{Body, Router};
use sha2::Digest as _;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn fixed_time() -> Timestamp {
    Timestamp::parse("2026-12-18T12:00:00Z").expect("parse fixed test time")
}

pub struct TestClock {
    now: Mutex<Timestamp>,
}

impl TestClock {
    pub fn new(now: Timestamp) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    pub fn set(&self, now: Timestamp) {
        *self.now.lock().unwrap_or_else(|error| error.into_inner()) = now;
    }

    pub fn advance_seconds(&self, seconds: i64) {
        let mut now = self.now.lock().unwrap_or_else(|error| error.into_inner());
        *now = now.add_seconds(seconds);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        *self.now.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[derive(Clone)]
pub struct CaptureMailer {
    sent: Arc<Mutex<Vec<(String, String)>>>,
}

impl CaptureMailer {
    fn new() -> Self {
        Self {
            sent: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn len(&self) -> usize {
        self.sent
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }

    pub async fn wait_code(&self, index: usize) -> String {
        for _ in 0..500 {
            if let Some((_, code)) = self
                .sent
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(index)
                .cloned()
            {
                return code;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("sign-in email {index} was not sent");
    }
}

#[async_trait]
impl Mailer for CaptureMailer {
    async fn send_code(&self, to: &Email, code: &str) -> Result<(), MailError> {
        self.sent
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push((to.as_str().to_owned(), code.to_owned()));
        Ok(())
    }

    async fn send_raw(&self, _to: &Email, _subject: &str, _body: &str) -> Result<(), MailError> {
        Ok(())
    }
}

pub struct TempDir {
    path: std::path::PathBuf,
}

impl TempDir {
    fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn new(tag: &str) -> Self {
        let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "mattrax-api-{tag}-{}-{counter}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub struct TestApp {
    pub state: Arc<ApiState>,
    pub router: Router,
    pub clock: Arc<TestClock>,
    pub mailer: CaptureMailer,
    _dir: TempDir,
}

impl TestApp {
    /// Filesystem directory backing the app's temp storage.
    pub fn path(&self) -> &std::path::Path {
        self._dir.path()
    }
}

pub async fn setup(
    registration: Registration,
    admin_token: Option<&str>,
    mailer: bool,
    initial_time: Timestamp,
) -> TestApp {
    setup_with_urls(
        registration,
        admin_token,
        mailer,
        initial_time,
        "https://mattrax.app".to_owned(),
        "https://api.push.apple.com".to_owned(),
    )
    .await
}

pub async fn setup_with_urls(
    registration: Registration,
    admin_token: Option<&str>,
    mailer: bool,
    initial_time: Timestamp,
    services_url: String,
    apns_url: String,
) -> TestApp {
    install_tls_provider();
    let dir = TempDir::new("test");
    let storage: Arc<dyn Storage> = Arc::new(
        FsStorage::from_url(&format!("fs://{}", dir.path.join("storage").display()))
            .expect("filesystem storage"),
    );
    let clock = Arc::new(TestClock::new(initial_time));
    let depot: Arc<dyn Depot> = Arc::new(
        SqliteDepot::connect("sqlite::memory:", clock.clone())
            .await
            .expect("sqlite depot"),
    );
    let capture = CaptureMailer::new();
    let mut settings = Settings::for_tests("http://mattrax.test");
    settings.admin_token = admin_token.map(str::to_owned);
    if matches!(registration, Registration::Open) {
        settings.smtp_url = Some("log:".to_owned());
        settings.email_from = Some("Mattrax <noreply@mattrax.test>".to_owned());
    }
    settings.registration = Some(
        match registration {
            Registration::Disabled => "disabled",
            Registration::Admin => "admin",
            Registration::Open => "open",
        }
        .to_owned(),
    );
    settings.services_url = services_url;
    settings.apns_url = apns_url;
    let egress: Arc<dyn Egress> = Arc::new(ReqwestEgress::new("mattrax-test").expect("egress"));
    let seams = Seams {
        clock: clock.clone(),
        ..Seams::production(egress)
    };
    let mut state = ApiState::new(
        &settings,
        storage,
        depot,
        SecretCrypto::new([3u8; 32], Arc::new(mttx_domain::SystemEntropy)),
        seams,
    )
    .expect("api state");
    Arc::get_mut(&mut state).expect("unshared state").mailer =
        mailer.then(|| Arc::new(capture.clone()) as Arc<dyn Mailer>);
    let mut router = Router::new()
        .group(auth_ui::auth_ui(Arc::clone(&state)))
        .group(enrollment::enrollment(Arc::clone(&state)))
        .group(sso::sso(Arc::clone(&state)))
        .group(oauth::oauth(Arc::clone(&state)))
        .nest("/api/v1", mttx_api_backend::router(Arc::clone(&state)));
    for endpoint in mttx_api_backend::apple_device::routes(Arc::clone(&state)) {
        router = router.with(endpoint);
    }
    TestApp {
        state,
        router,
        clock,
        mailer: capture,
        _dir: dir,
    }
}

pub async fn send_raw(
    app: &TestApp,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("http://mattrax.test{path}"));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Full::new(Bytes::from(body.unwrap_or_default())))
        .expect("request");
    let response: Response<Body> = app.router.handle(request).await;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("collect response body");
    (status, headers, body.to_vec())
}

pub async fn send(
    app: &TestApp,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<String>,
) -> (StatusCode, HeaderMap, String) {
    let (status, headers, body) = send_raw(
        app,
        method,
        path,
        headers,
        body.map(|body| body.into_bytes()),
    )
    .await;
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

pub async fn get(app: &TestApp, path: &str) -> (StatusCode, HeaderMap, String) {
    send(app, "GET", path, &[], None).await
}

pub async fn get_headers(
    app: &TestApp,
    path: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, String) {
    send(app, "GET", path, headers, None).await
}

pub async fn post_json(
    app: &TestApp,
    path: &str,
    headers: &[(&str, &str)],
    body: serde_json::Value,
) -> (StatusCode, HeaderMap, String) {
    let mut all = vec![("content-type", "application/json")];
    all.extend_from_slice(headers);
    send(app, "POST", path, &all, Some(body.to_string())).await
}

pub fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

pub fn tenant_path(tenant: &str, path: &str) -> String {
    format!("/api/v1/tenants/{tenant}{path}")
}

pub async fn get_auth(app: &TestApp, path: &str, token: &str) -> (StatusCode, HeaderMap, String) {
    let auth = bearer(token);
    get_headers(app, path, &[("authorization", auth.as_str())]).await
}

pub async fn send_auth_json(
    app: &TestApp,
    method: &str,
    path: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, HeaderMap, String) {
    let auth = bearer(token);
    let mut headers = vec![("authorization", auth.as_str())];
    let body = body.map(|body| body.to_string());
    if body.is_some() {
        headers.push(("content-type", "application/json"));
    }
    send(app, method, path, &headers, body).await
}

pub async fn post_auth_json(
    app: &TestApp,
    path: &str,
    token: &str,
    body: serde_json::Value,
) -> (StatusCode, HeaderMap, String) {
    send_auth_json(app, "POST", path, token, Some(body)).await
}

pub async fn put_auth_json(
    app: &TestApp,
    path: &str,
    token: &str,
    body: serde_json::Value,
) -> (StatusCode, HeaderMap, String) {
    send_auth_json(app, "PUT", path, token, Some(body)).await
}

pub async fn delete_auth(
    app: &TestApp,
    path: &str,
    token: &str,
) -> (StatusCode, HeaderMap, String) {
    send_auth_json(app, "DELETE", path, token, None).await
}

pub async fn form(
    app: &TestApp,
    path: &str,
    body: impl Into<String>,
) -> (StatusCode, HeaderMap, String) {
    send(
        app,
        "POST",
        path,
        &[("content-type", "application/x-www-form-urlencoded")],
        Some(body.into()),
    )
    .await
}

pub fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

pub fn cookie_pair(set_cookie: &str) -> Option<String> {
    set_cookie
        .split(';')
        .next()
        .map(str::trim)
        .filter(|pair| pair.contains('='))
        .map(str::to_owned)
}

pub fn set_cookie_pair(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(http::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with(&format!("{name}=")))
        .and_then(cookie_pair)
}

pub fn cookie_value(pair: &str) -> String {
    pair.split_once('=')
        .map(|(_, value)| value.to_owned())
        .unwrap_or_default()
}

pub fn body_text(body: &[u8]) -> String {
    String::from_utf8_lossy(body).into_owned()
}

pub fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|error| panic!("invalid JSON {body:?}: {error}"))
}

pub fn pkce(verifier: &str) -> String {
    let digest = sha2::Sha256::digest(verifier.as_bytes());
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, digest)
}

pub fn session_csrf_headers<'a>(cookie: &'a str, csrf: &'a str) -> [(&'static str, &'a str); 2] {
    [("cookie", cookie), ("x-csrf-token", csrf)]
}

pub async fn csrf_headers(app: &TestApp) -> (String, String) {
    let (status, headers, body) = get(app, "/auth/session").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let csrf_pair = set_cookie_pair(&headers, "mttx_csrf").expect("csrf cookie");
    let token = cookie_value(&csrf_pair);
    assert_eq!(json(&body)["csrf_token"], token);
    (csrf_pair, token)
}

pub async fn sign_in_email(app: &TestApp, email: &str) -> (String, String) {
    let (csrf_pair, csrf) = csrf_headers(app).await;
    let before = app.mailer.len();
    let (status, _, body) = post_json(
        app,
        "/auth/email/start",
        &[("cookie", &csrf_pair), ("x-csrf-token", &csrf)],
        serde_json::json!({ "email": email }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let login_id = json(&body)["login_id"]
        .as_str()
        .expect("login_id")
        .to_owned();
    let code = app.mailer.wait_code(before).await;
    let (status, headers, body) = post_json(
        app,
        "/auth/email/verify",
        &[("cookie", &csrf_pair), ("x-csrf-token", &csrf)],
        serde_json::json!({ "login_id": login_id, "code": code }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let session_pair = set_cookie_pair(&headers, "mttx_session").expect("session cookie");
    (format!("{csrf_pair}; {session_pair}"), csrf)
}

pub async fn insert_access_token(app: &TestApp, email: &str, scopes: &str) -> String {
    let email = Email::parse(email).expect("test email");
    let now = app.state.now();
    let session_id = mttx_testkit::new_id::<SessionId>();
    let access_id = mttx_testkit::new_id::<TokenId>();
    let secret = crypto::generate_secret(&mttx_domain::SystemEntropy);
    let hash = crypto::hash_secret(&secret);
    app.state
        .depot
        .session_create(NewSession {
            email,
            session_id,
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: scopes.to_owned(),
            idp: None,
            refresh_id: None,
            refresh_secret_sha256: None,
            access_id: Some(access_id.clone()),
            access_secret_sha256: Some(hash),
            created_at: now,
            session_expires_at: now.add_days(30),
            access_expires_at: Some(now.add_minutes(15)),
        })
        .await
        .expect("create oauth session");
    crypto::format_token(TokenPrefix::Access, &access_id, &secret)
}

pub fn tenant_config(id: &TenantId, name: &str) -> TenantConfig {
    TenantConfig {
        id: Some(id.clone()),
        server: Some("http://mattrax.test".to_owned()),
        name: name.to_owned(),
        icon: None,
        domain: None,
        support: None,
        ci: None,
        sso: None,
        android: None,
        apple: None,
    }
}

pub fn resolved_config(id: &TenantId, name: &str) -> ResolvedConfig {
    ResolvedConfig {
        tenant: tenant_config(id, name),
        accounts: Vec::new(),
        policies: Vec::new(),
    }
}

pub async fn deploy_config(
    app: &TestApp,
    id: &TenantId,
    owner: &Email,
    config: &ResolvedConfig,
    message: &str,
    secrets: Vec<SecretRef>,
    accounts: Vec<Email>,
) -> DeploymentVersion {
    let config_bytes = serde_json::to_vec(config).expect("serialize config");
    let sha = Sha256::from_bytes(&config_bytes);
    app.state
        .storage
        .put(&config_key(id, &sha), &config_bytes)
        .await
        .expect("store config");
    let actor = Actor::Account {
        email: owner.clone(),
    };
    let created = app
        .state
        .depot
        .deployment_create(
            id,
            NewDeployment {
                config: sha,
                message: Some(message.to_owned()),
                secrets,
                files: Vec::new(),
                accounts,
                warnings: Vec::new(),
            },
            &actor,
        )
        .await
        .expect("create deployment");
    let version = match created {
        DeploymentCreate::Created(deployment) => deployment.version,
        other => panic!("unexpected deployment outcome: {other:?}"),
    };
    match app
        .state
        .depot
        .deployment_approve(id, version, true, &actor)
        .await
        .expect("approve deployment")
    {
        DeploymentApprove::Approved(_) => {}
        other => panic!("unexpected deployment approval: {other:?}"),
    }
    sso::sync_sso_domains(&app.state, id, config)
        .await
        .expect("sync SSO domains");
    version
}

pub async fn create_tenant_with_config(
    app: &TestApp,
    id: &TenantId,
    name: &str,
    owner: &Email,
    config: &ResolvedConfig,
) -> DeploymentVersion {
    app.state
        .depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: name.to_owned(),
                created_at: app.state.now(),
            },
            owner,
        )
        .await
        .expect("create tenant");
    let accounts = config
        .accounts
        .iter()
        .filter_map(|account| account.email.as_plain())
        .map(|email| Email::parse(email).expect("config account email"))
        .collect();
    deploy_config(app, id, owner, config, "test config", Vec::new(), accounts).await
}

pub async fn create_tenant_with_token(app: &TestApp, token: &str, name: &str) -> String {
    let (status, _, body) = post_auth_json(
        app,
        "/api/v1/tenants",
        token,
        serde_json::json!({ "name": name, "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    json(&body)["tenant"]["id"]
        .as_str()
        .expect("tenant id")
        .to_owned()
}
