use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use services_api::*;
use services_backend::*;

#[derive(Clone)]
struct TestClock {
    now: Arc<AtomicI64>,
}

impl TestClock {
    fn new(now: i64) -> Self {
        Self {
            now: Arc::new(AtomicI64::new(now)),
        }
    }

    fn advance(&self, seconds: i64) {
        self.now.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SentEmail {
    to: String,
    code: String,
    tenant_name: String,
    verification_url: String,
}

#[derive(Clone)]
struct TestEmail {
    inner: Arc<TestEmailInner>,
}

struct TestEmailInner {
    sent: Mutex<Vec<SentEmail>>,
    fail: AtomicBool,
}

impl TestEmail {
    fn new() -> Self {
        Self {
            inner: Arc::new(TestEmailInner {
                sent: Mutex::new(Vec::new()),
                fail: AtomicBool::new(false),
            }),
        }
    }

    fn set_fail(&self, fail: bool) {
        self.inner.fail.store(fail, Ordering::SeqCst);
    }

    fn sent(&self) -> Vec<SentEmail> {
        self.inner.sent.lock().expect("email lock").clone()
    }

    fn latest(&self) -> Option<SentEmail> {
        self.inner.sent.lock().expect("email lock").last().cloned()
    }
}

#[async_trait(?Send)]
impl EmailSender for TestEmail {
    async fn send_code(
        &self,
        to: &str,
        code: &str,
        tenant_name: &str,
        verification_url: &str,
    ) -> Result<(), String> {
        if self.inner.fail.load(Ordering::SeqCst) {
            return Err("email failed".into());
        }
        self.inner.sent.lock().expect("email lock").push(SentEmail {
            to: to.to_string(),
            code: code.to_string(),
            tenant_name: tenant_name.to_string(),
            verification_url: verification_url.to_string(),
        });
        Ok(())
    }
}

#[derive(Clone)]
struct TestTurnstile {
    allow: Arc<AtomicBool>,
    fail: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

impl TestTurnstile {
    fn new() -> Self {
        Self {
            allow: Arc::new(AtomicBool::new(true)),
            fail: Arc::new(AtomicBool::new(false)),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn set_allow(&self, allow: bool) {
        self.allow.store(allow, Ordering::SeqCst);
    }

    fn set_fail(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait(?Send)]
impl Turnstile for TestTurnstile {
    async fn verify(&self, _token: &str, _remote_ip: Option<&str>) -> Result<bool, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err("turnstile unavailable".into());
        }
        Ok(self.allow.load(Ordering::SeqCst))
    }
}

#[derive(Clone)]
struct TestSigner {
    inner: Arc<TestSignerInner>,
}

struct TestSignerInner {
    calls: AtomicUsize,
    fail: AtomicBool,
    chain: String,
    signature: Vec<u8>,
}

impl TestSigner {
    fn new() -> Self {
        Self::with_chain(
            "-----BEGIN CERTIFICATE-----\nVkVORE9S\n-----END CERTIFICATE-----".to_string(),
        )
    }

    fn with_chain(chain: String) -> Self {
        Self {
            inner: Arc::new(TestSignerInner {
                calls: AtomicUsize::new(0),
                fail: AtomicBool::new(false),
                chain,
                signature: vec![1, 2, 3, 4, 5],
            }),
        }
    }

    fn calls(&self) -> usize {
        self.inner.calls.load(Ordering::SeqCst)
    }

    fn set_fail(&self, fail: bool) {
        self.inner.fail.store(fail, Ordering::SeqCst);
    }

    fn chain(&self) -> &str {
        &self.inner.chain
    }

    fn signature(&self) -> &[u8] {
        &self.inner.signature
    }
}

impl VendorSigner for TestSigner {
    fn chain_pem(&self) -> Result<String, String> {
        if self.inner.fail.load(Ordering::SeqCst) {
            return Err("chain unavailable".into());
        }
        Ok(self.inner.chain.clone())
    }

    fn sign_csr(&self, _csr_der: &[u8]) -> Result<Vec<u8>, String> {
        self.inner.calls.fetch_add(1, Ordering::SeqCst);
        if self.inner.fail.load(Ordering::SeqCst) {
            return Err("signing failed".into());
        }
        Ok(self.inner.signature.clone())
    }
}

#[derive(Default)]
struct FakeState {
    links: std::collections::HashMap<String, LinkRecord>,
    codes: Vec<CodeRecord>,
    sessions: std::collections::HashMap<String, SessionRecord>,
    rate: std::collections::HashMap<String, Vec<i64>>,
}

#[derive(Clone)]
struct TestStore {
    state: Arc<Mutex<FakeState>>,
}

impl TestStore {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState::default())),
        }
    }

    fn link(&self, id: &str) -> Option<LinkRecord> {
        self.state
            .lock()
            .expect("store lock")
            .links
            .get(id)
            .cloned()
    }

    fn codes(&self) -> Vec<CodeRecord> {
        self.state.lock().expect("store lock").codes.clone()
    }

    fn session_count(&self) -> usize {
        self.state.lock().expect("store lock").sessions.len()
    }
}

#[async_trait(?Send)]
impl ApnsLinkStore for TestStore {
    async fn link_create(&self, link: NewLink) -> StoreResult<()> {
        self.state.lock().expect("store lock").links.insert(
            link.id.clone(),
            LinkRecord {
                id: link.id,
                csr_der: link.csr_der,
                csr_sha256: link.csr_sha256,
                tenant_name: link.tenant_name,
                server_origin: link.server_origin,
                poll_token_hash: link.poll_token_hash,
                state: link.state,
                plist: None,
                verified_email: None,
                created_at: link.created_at,
                expires_at: link.expires_at,
                signed_at: None,
            },
        );
        Ok(())
    }

    async fn link_get(&self, id: &str) -> StoreResult<Option<LinkRecord>> {
        Ok(self.link(id))
    }

    async fn link_set_state(
        &self,
        id: &str,
        state: LinkState,
        plist: Option<&[u8]>,
        now: i64,
    ) -> StoreResult<()> {
        let mut state_guard = self.state.lock().expect("store lock");
        if let Some(link) = state_guard.links.get_mut(id) {
            link.state = state;
            if let Some(plist) = plist {
                link.plist = Some(plist.to_vec());
            }
            if state == LinkState::Signed {
                link.signed_at = Some(now);
            }
        }
        Ok(())
    }

    async fn link_set_verified_email(&self, id: &str, email: &str) -> StoreResult<()> {
        let mut state_guard = self.state.lock().expect("store lock");
        if let Some(link) = state_guard.links.get_mut(id) {
            link.verified_email = Some(email.to_string());
        }
        Ok(())
    }

    async fn code_create(&self, code: NewCode) -> StoreResult<()> {
        self.state
            .lock()
            .expect("store lock")
            .codes
            .push(CodeRecord {
                id: code.id,
                link_id: code.link_id,
                email: code.email,
                code_hash: code.code_hash,
                attempts: 0,
                created_at: code.created_at,
                expires_at: code.expires_at,
                consumed_at: None,
            });
        Ok(())
    }

    async fn code_invalidate(&self, link_id: &str, email: &str, now: i64) -> StoreResult<()> {
        for code in &mut self.state.lock().expect("store lock").codes {
            if code.link_id == link_id && code.email == email && code.consumed_at.is_none() {
                code.consumed_at = Some(now);
            }
        }
        Ok(())
    }

    async fn code_verify(
        &self,
        link_id: &str,
        email: &str,
        code_hash: &str,
        now: i64,
    ) -> StoreResult<VerifyOutcome> {
        let mut state_guard = self.state.lock().expect("store lock");
        let Some(index) = state_guard
            .codes
            .iter()
            .enumerate()
            .filter(|(_, code)| {
                code.link_id == link_id && code.email == email && code.consumed_at.is_none()
            })
            .max_by_key(|(_, code)| (code.created_at, code.id.clone()))
            .map(|(index, _)| index)
        else {
            return Ok(VerifyOutcome::Gone);
        };
        let code = &mut state_guard.codes[index];
        if now >= code.expires_at || code.attempts >= MAX_CODE_ATTEMPTS {
            return Ok(VerifyOutcome::Gone);
        }
        if constant_time_eq(code.code_hash.as_bytes(), code_hash.as_bytes()) {
            code.consumed_at = Some(now);
            Ok(VerifyOutcome::Ok)
        } else {
            code.attempts += 1;
            let attempts_left = MAX_CODE_ATTEMPTS.saturating_sub(code.attempts);
            Ok(VerifyOutcome::Wrong { attempts_left })
        }
    }

    async fn session_create(&self, session: NewSession) -> StoreResult<()> {
        self.state.lock().expect("store lock").sessions.insert(
            session.token_hash.clone(),
            SessionRecord {
                token_hash: session.token_hash,
                link_id: session.link_id,
                email: session.email,
                created_at: session.created_at,
                expires_at: session.expires_at,
            },
        );
        Ok(())
    }

    async fn session_get(&self, token_hash: &str) -> StoreResult<Option<SessionRecord>> {
        Ok(self
            .state
            .lock()
            .expect("store lock")
            .sessions
            .get(token_hash)
            .cloned())
    }

    async fn rate_limit_hit(
        &self,
        key: &str,
        limit: u32,
        window_seconds: i64,
        now: i64,
    ) -> StoreResult<bool> {
        let mut state_guard = self.state.lock().expect("store lock");
        let hits = state_guard.rate.entry(key.to_string()).or_default();
        let cutoff = now - window_seconds;
        hits.retain(|hit| *hit > cutoff);
        if hits.len() as u32 >= limit {
            Ok(false)
        } else {
            hits.push(now);
            Ok(true)
        }
    }
}

struct Harness {
    service: ApnsService<TestStore, TestClock, TestEmail, TestTurnstile, TestSigner>,
    store: TestStore,
    clock: TestClock,
    email: TestEmail,
    turnstile: TestTurnstile,
    signer: TestSigner,
}

const START_TIME: i64 = 1_800_000_000;
const TEST_IP: &str = "203.0.113.10";

fn harness() -> Harness {
    let store = TestStore::new();
    let clock = TestClock::new(START_TIME);
    let email = TestEmail::new();
    let turnstile = TestTurnstile::new();
    let signer = TestSigner::new();
    let service = ApnsService::new(
        store.clone(),
        clock.clone(),
        email.clone(),
        turnstile.clone(),
        signer.clone(),
        "https://services.example/",
    );
    Harness {
        service,
        store,
        clock,
        email,
        turnstile,
        signer,
    }
}

fn test_csr_der() -> &'static [u8] {
    static CSR: OnceLock<Vec<u8>> = OnceLock::new();
    CSR.get_or_init(|| {
        let key = apple_certs::PrivateKey::generate_rsa_2048().expect("generate key");
        apple_certs::generate_csr(&key, Some("Mattrax Test"), None).expect("generate csr")
    })
}

fn create_request() -> CreateLinkRequest {
    CreateLinkRequest {
        csr_der: STANDARD.encode(test_csr_der()),
        tenant_name: "Acme School".into(),
        server_origin: "https://mdm.acme.example".into(),
    }
}

async fn create_link(h: &Harness) -> CreateLinkResponse {
    h.service
        .create_link(&create_request(), Some(TEST_IP))
        .await
        .expect("create link")
}

async fn send_email(
    h: &Harness,
    link_id: &str,
    email: &str,
) -> Result<SendEmailResponse, ServiceError> {
    h.turnstile.set_allow(true);
    h.service
        .send_email(
            link_id,
            &SendEmailRequest {
                email: email.to_string(),
                turnstile_token: "turnstile-ok".into(),
            },
            Some(TEST_IP),
        )
        .await
}

async fn send_and_code(h: &Harness, link_id: &str, email: &str) -> String {
    send_email(h, link_id, email).await.expect("send email");
    h.email.latest().expect("sent email").code
}

async fn verify(
    h: &Harness,
    link_id: &str,
    email: &str,
    code: &str,
) -> Result<VerifyCodeResponse, ServiceError> {
    h.turnstile.set_allow(true);
    h.service
        .verify_code(
            link_id,
            &VerifyCodeRequest {
                email: email.to_string(),
                code: code.to_string(),
                turnstile_token: "turnstile-ok".into(),
            },
            Some(TEST_IP),
        )
        .await
}

#[tokio::test]
async fn create_link_validates_and_stores_only_token_hashes() {
    let h = harness();
    let response = create_link(&h).await;
    assert!(!response.link_id.is_empty());
    assert!(!response.poll_token.is_empty());
    assert_eq!(
        response.verification_url,
        format!("https://services.example/link/{}", response.link_id)
    );
    assert_eq!(response.expires_at, START_TIME + LINK_TTL_SECONDS);

    let link = h.store.link(&response.link_id).expect("stored link");
    assert_eq!(link.state, LinkState::Pending);
    assert_eq!(link.csr_der, test_csr_der());
    assert_eq!(link.csr_sha256, sha256_hex(test_csr_der()));
    assert_eq!(link.tenant_name, "Acme School");
    assert_eq!(link.server_origin, "https://mdm.acme.example");
    assert_eq!(link.poll_token_hash, hash_token(&response.poll_token));
    assert_ne!(link.poll_token_hash, response.poll_token);
    assert_eq!(link.created_at, START_TIME);
    assert_eq!(link.expires_at, START_TIME + LINK_TTL_SECONDS);
    assert!(link.plist.is_none());
    assert!(link.verified_email.is_none());

    let mut bad = create_request();
    bad.csr_der = "not base64!!!".into();
    let err = h
        .service
        .create_link(&bad, Some(TEST_IP))
        .await
        .expect_err("bad base64");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_csr");

    let mut bad = create_request();
    bad.csr_der = STANDARD.encode(b"not a csr");
    let err = h
        .service
        .create_link(&bad, Some(TEST_IP))
        .await
        .expect_err("bad csr");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_csr");

    let mut bad = create_request();
    bad.csr_der = STANDARD.encode(vec![0u8; MAX_CSR_DER_BYTES + 1]);
    let err = h
        .service
        .create_link(&bad, Some(TEST_IP))
        .await
        .expect_err("oversized csr");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_csr");

    let mut bad = create_request();
    bad.tenant_name = "   ".into();
    let err = h
        .service
        .create_link(&bad, Some(TEST_IP))
        .await
        .expect_err("empty tenant");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_request");

    let mut bad = create_request();
    bad.tenant_name = "a".repeat(201);
    let err = h
        .service
        .create_link(&bad, Some(TEST_IP))
        .await
        .expect_err("long tenant");
    assert_eq!(err.status, 400);

    for origin in [
        "ftp://example.com",
        "https://example.com/path",
        "https://example.com?x=1",
    ] {
        let mut bad = create_request();
        bad.server_origin = origin.into();
        let err = h
            .service
            .create_link(&bad, Some(TEST_IP))
            .await
            .expect_err("bad origin");
        assert_eq!(err.status, 400, "{origin}");
        assert_eq!(err.code, "invalid_request");
    }

    let mut good = create_request();
    good.server_origin = "https://example.com/".into();
    let response2 = h
        .service
        .create_link(&good, Some(TEST_IP))
        .await
        .expect("trailing slash origin");
    let link2 = h.store.link(&response2.link_id).expect("stored link");
    assert_eq!(link2.server_origin, "https://example.com");
}

#[tokio::test]
async fn create_link_is_rate_limited_per_ip() {
    let h = harness();
    for _ in 0..CREATE_LIMIT_PER_HOUR {
        create_link(&h).await;
    }
    let err = h
        .service
        .create_link(&create_request(), Some(TEST_IP))
        .await
        .expect_err("rate limited");
    assert_eq!(err.status, 429);
    assert_eq!(err.code, "rate_limited");

    let other = h
        .service
        .create_link(&create_request(), Some("203.0.113.11"))
        .await
        .expect("other ip allowed");
    assert!(!other.link_id.is_empty());
}

#[tokio::test]
async fn send_email_validates_input_turnstile_and_hashes_code() {
    let h = harness();
    let link = create_link(&h).await;

    let err = send_email(&h, &link.link_id, "not-an-email")
        .await
        .expect_err("bad email");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_email");
    assert_eq!(h.turnstile.calls(), 0);
    assert!(h.email.sent().is_empty());

    h.turnstile.set_allow(false);
    let err = h
        .service
        .send_email(
            &link.link_id,
            &SendEmailRequest {
                email: "admin@example.com".into(),
                turnstile_token: "bad".into(),
            },
            Some(TEST_IP),
        )
        .await
        .expect_err("turnstile false");
    assert_eq!(err.status, 403);
    assert_eq!(err.code, "turnstile_failed");
    assert!(h.email.sent().is_empty());
    assert!(h.store.codes().is_empty());

    h.turnstile.set_allow(true);
    let calls_before = h.turnstile.calls();
    let err = h
        .service
        .send_email(
            &link.link_id,
            &SendEmailRequest {
                email: "admin@example.com".into(),
                turnstile_token: "   ".into(),
            },
            Some(TEST_IP),
        )
        .await
        .expect_err("empty turnstile");
    assert_eq!(err.status, 403);
    assert_eq!(h.turnstile.calls(), calls_before);
    assert!(h.email.sent().is_empty());

    h.turnstile.set_fail(true);
    let err = send_email(&h, &link.link_id, "admin@example.com")
        .await
        .expect_err("turnstile error");
    assert_eq!(err.status, 502);
    assert_eq!(err.code, "turnstile_unavailable");
    assert!(h.email.sent().is_empty());
    h.turnstile.set_fail(false);

    let response = send_email(&h, &link.link_id, " Admin@Example.COM ")
        .await
        .expect("send email");
    assert!(response.ok);
    assert_eq!(response.expires_at, START_TIME + CODE_TTL_SECONDS);

    let sent = h.email.latest().expect("email sent");
    assert_eq!(sent.to, "admin@example.com");
    assert_eq!(sent.code.len(), 6);
    assert!(sent.code.bytes().all(|byte| byte.is_ascii_digit()));
    assert_eq!(sent.tenant_name, "Acme School");
    assert_eq!(
        sent.verification_url,
        format!("https://services.example/link/{}", link.link_id)
    );

    let codes = h.store.codes();
    assert_eq!(codes.len(), 1);
    assert_eq!(codes[0].email, "admin@example.com");
    assert_eq!(codes[0].attempts, 0);
    assert_eq!(codes[0].expires_at, START_TIME + CODE_TTL_SECONDS);
    assert!(codes[0].consumed_at.is_none());
    assert_ne!(codes[0].code_hash, sent.code);
    assert_eq!(
        codes[0].code_hash,
        hash_code(&link.link_id, "admin@example.com", &sent.code)
    );

    h.email.set_fail(true);
    let err = send_email(&h, &link.link_id, "other@example.com")
        .await
        .expect_err("email failure");
    assert_eq!(err.status, 502);
    assert_eq!(err.code, "email_failed");
    assert!(
        h.store
            .codes()
            .iter()
            .filter(|code| code.email == "other@example.com")
            .all(|code| code.consumed_at.is_some())
    );
}

#[tokio::test]
async fn send_email_is_rate_limited_per_link_and_address() {
    let h = harness();
    let link = create_link(&h).await;
    for i in 0..EMAIL_LIMIT_PER_LINK_PER_HOUR {
        send_email(&h, &link.link_id, &format!("user{i}@example.com"))
            .await
            .expect("within link limit");
    }
    let err = send_email(&h, &link.link_id, "extra@example.com")
        .await
        .expect_err("link rate limit");
    assert_eq!(err.status, 429);
    assert_eq!(err.code, "rate_limited");

    let h = harness();
    let link1 = h
        .service
        .create_link(&create_request(), Some("203.0.113.20"))
        .await
        .expect("link1");
    let link2 = h
        .service
        .create_link(&create_request(), Some("203.0.113.21"))
        .await
        .expect("link2");
    for _ in 0..EMAIL_LIMIT_PER_ADDRESS_PER_HOUR {
        send_email(&h, &link1.link_id, "shared@example.com")
            .await
            .expect("within address limit");
    }
    let err = send_email(&h, &link2.link_id, "shared@example.com")
        .await
        .expect_err("address rate limit");
    assert_eq!(err.status, 429);
    assert_eq!(err.code, "rate_limited");
}

#[tokio::test]
async fn verify_code_counts_attempts_and_creates_hashed_session() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let wrong = if code == "000000" { "111111" } else { "000000" };

    h.turnstile.set_allow(false);
    let err = h
        .service
        .verify_code(
            &link.link_id,
            &VerifyCodeRequest {
                email: "admin@example.com".into(),
                code: code.clone(),
                turnstile_token: "bad".into(),
            },
            Some(TEST_IP),
        )
        .await
        .expect_err("turnstile false");
    assert_eq!(err.status, 403);
    assert_eq!(h.store.codes()[0].attempts, 0);

    h.turnstile.set_allow(true);
    let err = verify(&h, &link.link_id, "admin@example.com", "12")
        .await
        .expect_err("malformed code");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_code");
    assert_eq!(h.store.codes()[0].attempts, 0);

    let err = verify(&h, &link.link_id, "admin@example.com", wrong)
        .await
        .expect_err("wrong code");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_code");
    assert!(err.message.contains('4'));
    assert_eq!(h.store.codes()[0].attempts, 1);

    let err = verify(&h, &link.link_id, "admin@example.com", wrong)
        .await
        .expect_err("wrong code again");
    assert!(err.message.contains('3'));
    assert_eq!(h.store.codes()[0].attempts, 2);

    let session = verify(&h, &link.link_id, "ADMIN@Example.com", &code)
        .await
        .expect("correct code");
    assert!(!session.session_token.is_empty());
    assert_eq!(session.expires_at, START_TIME + SESSION_TTL_SECONDS);
    assert_eq!(h.store.session_count(), 1);

    let stored_link = h.store.link(&link.link_id).expect("link");
    assert_eq!(
        stored_link.verified_email.as_deref(),
        Some("admin@example.com")
    );
    assert_eq!(h.store.codes()[0].consumed_at, Some(START_TIME));
    assert_ne!(h.store.codes()[0].code_hash, session.session_token);

    let err = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect_err("reused code");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_code");
}

#[tokio::test]
async fn verify_code_locks_out_after_max_attempts() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let wrong = if code == "000000" { "111111" } else { "000000" };

    for expected_left in [4, 3, 2, 1] {
        let err = verify(&h, &link.link_id, "admin@example.com", wrong)
            .await
            .expect_err("wrong code");
        assert_eq!(err.status, 400);
        assert!(err.message.contains(&expected_left.to_string()));
    }
    let err = verify(&h, &link.link_id, "admin@example.com", wrong)
        .await
        .expect_err("last attempt");
    assert_eq!(err.status, 429);
    assert_eq!(err.code, "too_many_attempts");
    assert_eq!(h.store.codes()[0].attempts, MAX_CODE_ATTEMPTS);

    let err = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect_err("locked out");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_code");
    assert_eq!(h.store.session_count(), 0);
}

#[tokio::test]
async fn new_code_invalidates_previous_code() {
    let h = harness();
    let link = create_link(&h).await;
    let first = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let second = send_and_code(&h, &link.link_id, "admin@example.com").await;
    if first != second {
        let err = verify(&h, &link.link_id, "admin@example.com", &first)
            .await
            .expect_err("old code rejected");
        assert_eq!(err.status, 400);
    }
    verify(&h, &link.link_id, "admin@example.com", &second)
        .await
        .expect("new code works");
    let codes = h.store.codes();
    assert_eq!(codes.len(), 2);
    assert_eq!(codes[0].consumed_at, Some(START_TIME));
    assert_eq!(codes[1].consumed_at, Some(START_TIME));
}

#[tokio::test]
async fn approve_signs_once_and_status_requires_poll_token() {
    let h = harness();
    let link = create_link(&h).await;
    let pending = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .expect("pending status");
    assert_eq!(pending.state.as_str(), LinkState::Pending.as_str());
    assert!(pending.plist.is_none());
    assert!(pending.verified_email.is_none());

    let err = h
        .service
        .get_status(&link.link_id, "wrong-token")
        .await
        .expect_err("wrong poll token");
    assert_eq!(err.status, 403);
    assert_eq!(err.code, "forbidden");
    let err = h
        .service
        .get_status(&link.link_id, "")
        .await
        .expect_err("missing poll token");
    assert_eq!(err.status, 403);

    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let session = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("verified");
    assert_eq!(h.signer.calls(), 0);

    let err = h
        .service
        .approve(
            &link.link_id,
            &ApproveRequest {
                session_token: String::new(),
            },
        )
        .await
        .expect_err("missing session");
    assert_eq!(err.status, 401);
    let err = h
        .service
        .approve(
            &link.link_id,
            &ApproveRequest {
                session_token: "not-a-session".into(),
            },
        )
        .await
        .expect_err("bad session");
    assert_eq!(err.status, 401);
    assert_eq!(h.signer.calls(), 0);

    let approved = h
        .service
        .approve(
            &link.link_id,
            &ApproveRequest {
                session_token: session.session_token.clone(),
            },
        )
        .await
        .expect("approve");
    assert_eq!(approved.state.as_str(), LinkState::Signed.as_str());
    assert_eq!(h.signer.calls(), 1);

    let stored = h.store.link(&link.link_id).expect("link");
    assert_eq!(stored.state, LinkState::Signed);
    assert_eq!(stored.signed_at, Some(START_TIME));
    assert_eq!(stored.verified_email.as_deref(), Some("admin@example.com"));
    let expected_plist =
        apple_certs::apple_push_csr_plist(h.signer.chain(), test_csr_der(), h.signer.signature())
            .expect("expected plist");
    assert_eq!(stored.plist.as_deref(), Some(expected_plist.as_slice()));

    let again = h
        .service
        .approve(
            &link.link_id,
            &ApproveRequest {
                session_token: session.session_token.clone(),
            },
        )
        .await
        .expect("approve idempotent");
    assert_eq!(again.state.as_str(), LinkState::Signed.as_str());
    assert_eq!(h.signer.calls(), 1);
    assert_eq!(
        h.store.link(&link.link_id).expect("link").plist,
        stored.plist
    );

    let status = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .expect("signed status");
    assert_eq!(status.id, link.link_id);
    assert_eq!(status.state.as_str(), LinkState::Signed.as_str());
    assert_eq!(status.tenant_name, "Acme School");
    assert_eq!(status.server_origin, "https://mdm.acme.example");
    assert_eq!(status.csr_fingerprint, sha256_hex(test_csr_der()));
    assert_eq!(status.verified_email.as_deref(), Some("admin@example.com"));
    assert_eq!(status.expires_at, link.expires_at);
    assert_eq!(status.plist, Some(STANDARD.encode(&expected_plist)));
}

#[tokio::test]
async fn approve_checks_session_link_and_expiry() {
    let h = harness();
    let link = create_link(&h).await;
    let other = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let session = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("verified");

    let err = h
        .service
        .approve(
            &other.link_id,
            &ApproveRequest {
                session_token: session.session_token.clone(),
            },
        )
        .await
        .expect_err("session for other link");
    assert_eq!(err.status, 401);
    assert_eq!(h.signer.calls(), 0);

    h.clock.advance(SESSION_TTL_SECONDS);
    let err = h
        .service
        .approve(
            &link.link_id,
            &ApproveRequest {
                session_token: session.session_token,
            },
        )
        .await
        .expect_err("expired session");
    assert_eq!(err.status, 401);
    assert_eq!(err.code, "session_expired");
    assert_eq!(h.signer.calls(), 0);
}

#[tokio::test]
async fn approve_rejects_expired_link_with_valid_session() {
    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS - 10);
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let session = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("verified");
    h.clock.advance(20);
    assert!(h.clock.now() >= link.expires_at);

    let err = h
        .service
        .approve(
            &link.link_id,
            &ApproveRequest {
                session_token: session.session_token,
            },
        )
        .await
        .expect_err("expired link");
    assert_eq!(err.status, 410);
    assert_eq!(err.code, "link_expired");
    assert_eq!(h.signer.calls(), 0);
    assert_eq!(
        h.store.link(&link.link_id).expect("link").state,
        LinkState::Expired
    );
}

#[tokio::test]
async fn expired_link_is_marked_expired_and_refuses_sending() {
    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS);

    let err = send_email(&h, &link.link_id, "admin@example.com")
        .await
        .expect_err("expired link");
    assert_eq!(err.status, 410);
    assert_eq!(err.code, "link_expired");
    assert_eq!(
        h.store.link(&link.link_id).expect("link").state,
        LinkState::Expired
    );
    assert!(h.email.sent().is_empty());

    let status = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .expect("expired status");
    assert_eq!(status.state.as_str(), LinkState::Expired.as_str());
    assert!(status.plist.is_none());

    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS);
    let status = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .expect("status marks expired");
    assert_eq!(status.state.as_str(), LinkState::Expired.as_str());
    assert_eq!(
        h.store.link(&link.link_id).expect("link").state,
        LinkState::Expired
    );
}

#[tokio::test]
async fn approve_propagates_signer_failure_without_signing() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let session = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("verified");
    h.signer.set_fail(true);
    let err = h
        .service
        .approve(
            &link.link_id,
            &ApproveRequest {
                session_token: session.session_token,
            },
        )
        .await
        .expect_err("signing failure");
    assert_eq!(err.status, 502);
    assert_eq!(err.code, "signing_failed");
    assert_eq!(
        h.store.link(&link.link_id).expect("link").state,
        LinkState::Pending
    );
}

fn valid_vendor_chain() -> String {
    static CHAIN: OnceLock<String> = OnceLock::new();
    CHAIN
        .get_or_init(|| {
            let key = apple_certs::PrivateKey::generate_rsa_2048().expect("generate key");
            let cert = apple_certs::Certificate::self_signed_ca(
                &key,
                "Mattrax Test Vendor",
                1_700_000_000,
                1_900_000_000,
            )
            .expect("self signed cert");
            apple_certs::apple_push_certificate_chain(&cert.to_pem()).expect("chain")
        })
        .clone()
}

#[tokio::test]
async fn health_checks_vendor_chain() {
    let h = harness();
    assert!(h.service.health().is_err());

    let failing = TestSigner::new();
    failing.set_fail(true);
    let service = ApnsService::new(
        h.store.clone(),
        h.clock.clone(),
        h.email.clone(),
        h.turnstile.clone(),
        failing,
        "https://services.example",
    );
    assert!(service.health().is_err());

    let service = ApnsService::new(
        h.store.clone(),
        h.clock.clone(),
        h.email.clone(),
        h.turnstile.clone(),
        TestSigner::with_chain(valid_vendor_chain()),
        "https://services.example",
    );
    service.health().expect("valid vendor chain");
}
