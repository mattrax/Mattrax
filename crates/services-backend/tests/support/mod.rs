//! Fakes and a harness for driving [`ApnsService`] in tests.

#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use services_api::*;
use services_backend::*;

#[derive(Clone)]
pub struct TestClock {
    now: Arc<AtomicI64>,
}

impl TestClock {
    pub fn new(now: i64) -> Self {
        Self {
            now: Arc::new(AtomicI64::new(now)),
        }
    }

    pub fn advance(&self, seconds: i64) {
        self.now.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentEmail {
    pub to: String,
    pub code: String,
    pub tenant_name: String,
    pub verification_url: String,
}

#[derive(Clone)]
pub struct TestEmail {
    inner: Arc<TestEmailInner>,
}

struct TestEmailInner {
    sent: Mutex<Vec<SentEmail>>,
    fail: AtomicBool,
}

impl TestEmail {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(TestEmailInner {
                sent: Mutex::new(Vec::new()),
                fail: AtomicBool::new(false),
            }),
        }
    }

    pub fn set_fail(&self, fail: bool) {
        self.inner.fail.store(fail, Ordering::SeqCst);
    }

    pub fn sent(&self) -> Vec<SentEmail> {
        self.inner.sent.lock().expect("email lock").clone()
    }

    pub fn latest(&self) -> Option<SentEmail> {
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
pub struct TestTurnstile {
    allow: Arc<AtomicBool>,
    fail: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

impl TestTurnstile {
    pub fn new() -> Self {
        Self {
            allow: Arc::new(AtomicBool::new(true)),
            fail: Arc::new(AtomicBool::new(false)),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn set_allow(&self, allow: bool) {
        self.allow.store(allow, Ordering::SeqCst);
    }

    pub fn set_fail(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }

    pub fn calls(&self) -> usize {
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
pub struct TestSigner {
    inner: Arc<TestSignerInner>,
}

struct TestSignerInner {
    calls: AtomicUsize,
    fail: AtomicBool,
    chain: String,
    signature: Vec<u8>,
}

impl TestSigner {
    pub fn new() -> Self {
        Self::with_chain(
            "-----BEGIN CERTIFICATE-----\nVkVORE9S\n-----END CERTIFICATE-----".to_string(),
        )
    }

    pub fn with_chain(chain: String) -> Self {
        Self {
            inner: Arc::new(TestSignerInner {
                calls: AtomicUsize::new(0),
                fail: AtomicBool::new(false),
                chain,
                signature: vec![1, 2, 3, 4, 5],
            }),
        }
    }

    pub fn calls(&self) -> usize {
        self.inner.calls.load(Ordering::SeqCst)
    }

    pub fn set_fail(&self, fail: bool) {
        self.inner.fail.store(fail, Ordering::SeqCst);
    }

    pub fn chain(&self) -> &str {
        &self.inner.chain
    }

    pub fn signature(&self) -> &[u8] {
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
pub struct TestStore {
    state: Arc<Mutex<FakeState>>,
}

impl TestStore {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState::default())),
        }
    }

    pub fn link(&self, id: &str) -> Option<LinkRecord> {
        self.state
            .lock()
            .expect("store lock")
            .links
            .get(id)
            .cloned()
    }

    pub fn codes(&self) -> Vec<CodeRecord> {
        self.state.lock().expect("store lock").codes.clone()
    }

    pub fn session_count(&self) -> usize {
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
        state: &str,
        plist: Option<&[u8]>,
        now: i64,
    ) -> StoreResult<()> {
        let mut state_guard = self.state.lock().expect("store lock");
        if let Some(link) = state_guard.links.get_mut(id) {
            link.state = state.to_string();
            if let Some(plist) = plist {
                link.plist = Some(plist.to_vec());
            }
            if state == LINK_STATE_SIGNED {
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

pub struct Harness {
    pub service: ApnsService<TestStore, TestClock, TestEmail, TestTurnstile, TestSigner>,
    pub store: TestStore,
    pub clock: TestClock,
    pub email: TestEmail,
    pub turnstile: TestTurnstile,
    pub signer: TestSigner,
}

pub const START_TIME: i64 = 1_800_000_000;
pub const TEST_IP: &str = "203.0.113.10";

pub fn harness() -> Harness {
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

pub fn test_csr_der() -> &'static [u8] {
    static CSR: OnceLock<Vec<u8>> = OnceLock::new();
    CSR.get_or_init(|| {
        let key = apple_certs::PrivateKey::generate_rsa_2048().expect("generate key");
        apple_certs::generate_csr(&key, Some("Mattrax Test"), None).expect("generate csr")
    })
}

pub fn create_request() -> CreateLinkRequest {
    CreateLinkRequest {
        csr_der: STANDARD.encode(test_csr_der()),
        tenant_name: "Acme School".into(),
        server_origin: "https://mdm.acme.example".into(),
    }
}

pub async fn create_link(h: &Harness) -> CreateLinkResponse {
    h.service
        .create_link(&create_request(), Some(TEST_IP))
        .await
        .expect("create link")
}

pub async fn send_email(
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

pub async fn send_and_code(h: &Harness, link_id: &str, email: &str) -> String {
    send_email(h, link_id, email).await.expect("send email");
    h.email.latest().expect("sent email").code
}

pub async fn verify(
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

pub fn valid_vendor_chain() -> String {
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

/// The CSR DER as the base64 string a client sends.
pub fn test_csr_b64() -> String {
    STANDARD.encode(test_csr_der())
}

/// A 6-digit code guaranteed to differ from `code`.
pub fn wrong_code(code: &str) -> &'static str {
    if code == "000000" { "111111" } else { "000000" }
}

#[track_caller]
pub fn assert_error(err: &ServiceError, status: u16, code: &str) {
    assert_eq!(
        (err.status, err.code),
        (status, code),
        "unexpected error: {err}"
    );
}

impl Harness {
    pub async fn create_link_from(
        &self,
        request: &CreateLinkRequest,
        ip: Option<&str>,
    ) -> Result<CreateLinkResponse, ServiceError> {
        self.service.create_link(request, ip).await
    }

    pub async fn send_email_from(
        &self,
        link_id: &str,
        email: &str,
        ip: &str,
    ) -> Result<SendEmailResponse, ServiceError> {
        self.service
            .send_email(
                link_id,
                &SendEmailRequest {
                    email: email.to_string(),
                    turnstile_token: "turnstile-ok".into(),
                },
                Some(ip),
            )
            .await
    }

    pub async fn approve(
        &self,
        link_id: &str,
        session_token: &str,
    ) -> Result<ApproveResponse, ServiceError> {
        self.service
            .approve(
                link_id,
                &ApproveRequest {
                    session_token: session_token.to_string(),
                },
            )
            .await
    }

    /// Run the email and code steps and return the session token.
    pub async fn verified_session(&self, link_id: &str, email: &str) -> String {
        let code = send_and_code(self, link_id, email).await;
        verify(self, link_id, email, &code)
            .await
            .expect("verify code")
            .session_token
    }

    /// Create a link and approve it, returning the link.
    pub async fn signed_link(&self) -> CreateLinkResponse {
        let link = create_link(self).await;
        let session = self
            .verified_session(&link.link_id, "admin@example.com")
            .await;
        self.approve(&link.link_id, &session)
            .await
            .expect("approve");
        link
    }
}

/// A client IP not used by any other call, so per-IP create quotas never interfere.
pub fn unique_ip() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    format!("2001:db8::{n:x}")
}
