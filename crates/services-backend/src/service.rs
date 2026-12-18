use crate::store::{
    ApnsLinkStore, LINK_STATE_DENIED, LINK_STATE_EXPIRED, LINK_STATE_PENDING, LINK_STATE_SIGNED,
    LinkRecord, MAX_CODE_ATTEMPTS, NewCode, NewLink, NewSession, VerifyOutcome,
};
use crate::traits::{Clock, EmailSender, Turnstile, VendorSigner};
use crate::util::{constant_time_eq, hash_code, hash_token, sha256_hex};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use services_api::{
    ApproveRequest, ApproveResponse, CreateLinkRequest, CreateLinkResponse, ErrorResponse,
    LinkStatusResponse, SendEmailRequest, SendEmailResponse, VerifyCodeRequest, VerifyCodeResponse,
};
use std::fmt;
pub const LINK_TTL_SECONDS: i64 = 30 * 60;
pub const CODE_TTL_SECONDS: i64 = 10 * 60;
pub const SESSION_TTL_SECONDS: i64 = 15 * 60;
pub const RATE_LIMIT_WINDOW_SECONDS: i64 = 60 * 60;
pub const CREATE_LIMIT_PER_HOUR: u32 = 20;
pub const EMAIL_LIMIT_PER_LINK_PER_HOUR: u32 = 5;
pub const EMAIL_LIMIT_PER_ADDRESS_PER_HOUR: u32 = 5;
pub const EMAIL_LIMIT_PER_IP_PER_HOUR: u32 = 20;
pub const MAX_CSR_DER_BYTES: usize = 16 * 1024;
const MAX_CSR_BASE64_CHARS: usize = 24 * 1024;
pub const MAX_TENANT_NAME_CHARS: usize = 200;
pub const MAX_SERVER_ORIGIN_CHARS: usize = 500;
const MIN_RSA_BITS: usize = 2048;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}
impl ServiceError {
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    pub fn error_response(&self) -> ErrorResponse {
        ErrorResponse::new(self.code, self.message.clone())
    }
}
impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ServiceError {}
impl From<crate::store::StoreError> for ServiceError {
    fn from(_: crate::store::StoreError) -> Self {
        internal_error()
    }
}
impl From<getrandom::Error> for ServiceError {
    fn from(_: getrandom::Error) -> Self {
        internal_error()
    }
}
macro_rules! status_errors {
    ($(($name:ident, $status:literal)),* $(,)?) => {
        $(fn $name(code: &'static str, message: impl Into<String>) -> ServiceError {
            ServiceError::new($status, code, message)
        })*
    };
}
status_errors!(
    (bad, 400),
    (unauth, 401),
    (forbidden, 403),
    (not_found_h, 404),
    (conflict, 409),
    (expired, 410),
    (limited, 429),
    (internal, 500),
    (upstream, 502),
);
fn internal_error() -> ServiceError {
    internal("internal_error", "Something went wrong.")
}
fn not_found_error() -> ServiceError {
    not_found_h("not_found", "Link not found.")
}
fn expired_error() -> ServiceError {
    expired("link_expired", "This request has expired.")
}
pub struct ApnsService<S, C, E, T, V> {
    store: S,
    clock: C,
    email: E,
    turnstile: T,
    signer: V,
    public_url: String,
}
impl<S, C, E, T, V> ApnsService<S, C, E, T, V>
where
    S: ApnsLinkStore,
    C: Clock,
    E: EmailSender,
    T: Turnstile,
    V: VendorSigner,
{
    pub fn new(
        store: S,
        clock: C,
        email: E,
        turnstile: T,
        signer: V,
        public_url: impl Into<String>,
    ) -> Self {
        let public_url = public_url.into();
        let public_url = public_url.trim();
        let public_url = if public_url.is_empty() {
            "https://services.mattrax.app"
        } else {
            public_url
        };
        Self {
            store,
            clock,
            email,
            turnstile,
            signer,
            public_url: public_url.trim_end_matches('/').to_string(),
        }
    }
    pub fn health(&self) -> Result<(), String> {
        let chain = self.signer.chain_pem()?;
        if chain.trim().is_empty() {
            return Err("vendor certificate chain is empty".into());
        }
        apple_certs::Certificate::parse_pem_chain(&chain)
            .map_err(|err| format!("invalid vendor certificate chain: {err}"))?;
        Ok(())
    }
    pub async fn create_link(
        &self,
        request: &CreateLinkRequest,
        remote_ip: Option<&str>,
    ) -> Result<CreateLinkResponse, ServiceError> {
        let now = self.clock.now();
        let ip = remote_ip_key(remote_ip);
        self.check_rate_limit(&format!("create:ip:{ip}"), CREATE_LIMIT_PER_HOUR, now)
            .await?;
        let tenant_name = validate_tenant_name(&request.tenant_name)?;
        let server_origin = validate_server_origin(&request.server_origin)?;
        let csr_der = decode_csr(&request.csr_der)?;
        let link_id = random_token(24)?;
        let poll_token = random_token(32)?;
        let expires_at = now + LINK_TTL_SECONDS;
        self.store
            .link_create(NewLink {
                id: link_id.clone(),
                csr_sha256: sha256_hex(&csr_der),
                csr_der,
                tenant_name,
                server_origin,
                poll_token_hash: hash_token(&poll_token),
                state: LINK_STATE_PENDING.to_string(),
                created_at: now,
                expires_at,
            })
            .await?;
        Ok(CreateLinkResponse {
            link_id: link_id.clone(),
            poll_token,
            verification_url: format!("{}/link/{link_id}", self.public_url),
            expires_at,
        })
    }
    pub async fn send_email(
        &self,
        link_id: &str,
        request: &SendEmailRequest,
        remote_ip: Option<&str>,
    ) -> Result<SendEmailResponse, ServiceError> {
        let now = self.clock.now();
        let link = self.pending_link(link_id, now).await?;
        let email = normalize_email(&request.email)?;
        self.verify_turnstile(&request.turnstile_token, remote_ip)
            .await?;
        let ip = remote_ip_key(remote_ip);
        for (key, limit) in [
            (
                format!("email:link:{}", link.id),
                EMAIL_LIMIT_PER_LINK_PER_HOUR,
            ),
            (
                format!("email:addr:{email}"),
                EMAIL_LIMIT_PER_ADDRESS_PER_HOUR,
            ),
            (format!("email:ip:{ip}"), EMAIL_LIMIT_PER_IP_PER_HOUR),
        ] {
            self.check_rate_limit(&key, limit, now).await?;
        }
        let code = generate_code()?;
        let expires_at = now + CODE_TTL_SECONDS;
        self.store.code_invalidate(&link.id, &email, now).await?;
        self.store
            .code_create(NewCode {
                id: random_token(16)?,
                code_hash: hash_code(&link.id, &email, &code),
                link_id: link.id.clone(),
                email: email.clone(),
                created_at: now,
                expires_at,
            })
            .await?;
        let verification_url = format!("{}/link/{}", self.public_url, link.id);
        if self
            .email
            .send_code(&email, &code, &link.tenant_name, &verification_url)
            .await
            .is_err()
        {
            let _ = self.store.code_invalidate(&link.id, &email, now).await;
            return Err(upstream(
                "email_failed",
                "Could not send the verification email. Try again later.",
            ));
        }
        Ok(SendEmailResponse {
            ok: true,
            expires_at,
        })
    }
    pub async fn verify_code(
        &self,
        link_id: &str,
        request: &VerifyCodeRequest,
        remote_ip: Option<&str>,
    ) -> Result<VerifyCodeResponse, ServiceError> {
        let now = self.clock.now();
        let link = self.pending_link(link_id, now).await?;
        let email = normalize_email(&request.email)?;
        let code = request.code.trim();
        if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(bad(
                "invalid_code",
                "Enter the 6-digit code from your email.",
            ));
        }
        self.verify_turnstile(&request.turnstile_token, remote_ip)
            .await?;
        match self
            .store
            .code_verify(&link.id, &email, &hash_code(&link.id, &email, code), now)
            .await?
        {
            VerifyOutcome::Ok => {}
            VerifyOutcome::Wrong { attempts_left: 0 } => {
                return Err(limited(
                    "too_many_attempts",
                    "Too many incorrect attempts. Request a new code.",
                ));
            }
            VerifyOutcome::Wrong { attempts_left } => {
                return Err(bad(
                    "invalid_code",
                    format!("Incorrect code. {attempts_left} attempts remaining."),
                ));
            }
            VerifyOutcome::Gone => {
                return Err(bad(
                    "invalid_code",
                    "The code is invalid or has expired. Request a new code.",
                ));
            }
        }
        let session_token = random_token(32)?;
        let expires_at = now + SESSION_TTL_SECONDS;
        self.store
            .session_create(NewSession {
                token_hash: hash_token(&session_token),
                link_id: link.id.clone(),
                email: email.clone(),
                created_at: now,
                expires_at,
            })
            .await?;
        self.store.link_set_verified_email(&link.id, &email).await?;
        Ok(VerifyCodeResponse {
            session_token,
            expires_at,
        })
    }
    pub async fn approve(
        &self,
        link_id: &str,
        request: &ApproveRequest,
    ) -> Result<ApproveResponse, ServiceError> {
        let now = self.clock.now();
        let token = request.session_token.trim();
        if token.is_empty() {
            return Err(unauth("unauthorized", "A verified session is required."));
        }
        let session = self
            .store
            .session_get(&hash_token(token))
            .await?
            .ok_or_else(|| {
                unauth(
                    "unauthorized",
                    "The verification session is invalid or has expired.",
                )
            })?;
        if now >= session.expires_at {
            return Err(unauth(
                "session_expired",
                "The verification session has expired. Verify your email again.",
            ));
        }
        if session.link_id != link_id {
            return Err(unauth(
                "unauthorized",
                "The verification session does not belong to this link.",
            ));
        }
        let mut link = self
            .store
            .link_get(link_id)
            .await?
            .ok_or_else(not_found_error)?;
        if link.state == LINK_STATE_SIGNED {
            return Ok(ApproveResponse {
                state: LINK_STATE_SIGNED.to_string(),
            });
        }
        match link.state.as_str() {
            LINK_STATE_PENDING if now >= link.expires_at => {
                self.mark_expired(&mut link, now).await;
                return Err(expired_error());
            }
            LINK_STATE_PENDING => {}
            LINK_STATE_EXPIRED => return Err(expired_error()),
            LINK_STATE_DENIED => {
                return Err(conflict(
                    "link_not_pending",
                    "This request has been denied.",
                ));
            }
            _ => {
                return Err(conflict(
                    "link_not_pending",
                    "This request can no longer be signed.",
                ));
            }
        }
        self.store
            .link_set_verified_email(&link.id, &session.email)
            .await?;
        let signing_failed = || {
            upstream(
                "signing_failed",
                "Could not sign the certificate request. Try again later.",
            )
        };
        let chain = self.signer.chain_pem().map_err(|_| signing_failed())?;
        let signature = self
            .signer
            .sign_csr(&link.csr_der)
            .map_err(|_| signing_failed())?;
        let plist =
            apple_certs::apple_push_csr_plist(&chain, &link.csr_der, &signature).map_err(|_| {
                upstream(
                    "signing_failed",
                    "Could not build the signed certificate request. Try again later.",
                )
            })?;
        self.store
            .link_set_state(&link.id, LINK_STATE_SIGNED, Some(&plist), now)
            .await?;
        Ok(ApproveResponse {
            state: LINK_STATE_SIGNED.to_string(),
        })
    }
    pub async fn get_status(
        &self,
        link_id: &str,
        poll_token: &str,
    ) -> Result<LinkStatusResponse, ServiceError> {
        let now = self.clock.now();
        let mut link = self
            .store
            .link_get(link_id)
            .await?
            .ok_or_else(not_found_error)?;
        let forbidden = || {
            forbidden(
                "forbidden",
                "A valid poll token is required to view this request.",
            )
        };
        let provided = hash_token(poll_token);
        if poll_token.is_empty()
            || !constant_time_eq(provided.as_bytes(), link.poll_token_hash.as_bytes())
        {
            return Err(forbidden());
        }
        if link.state == LINK_STATE_PENDING && now >= link.expires_at {
            self.mark_expired(&mut link, now).await;
        }
        Ok(LinkStatusResponse {
            id: link.id,
            state: link.state,
            tenant_name: link.tenant_name,
            server_origin: link.server_origin,
            csr_fingerprint: link.csr_sha256,
            verified_email: link.verified_email,
            expires_at: link.expires_at,
            plist: link.plist.as_ref().map(|bytes| STANDARD.encode(bytes)),
        })
    }
    async fn mark_expired(&self, link: &mut LinkRecord, now: i64) {
        let _ = self
            .store
            .link_set_state(&link.id, LINK_STATE_EXPIRED, None, now)
            .await;
        link.state = LINK_STATE_EXPIRED.to_string();
    }
    async fn pending_link(&self, link_id: &str, now: i64) -> Result<LinkRecord, ServiceError> {
        let mut link = self
            .store
            .link_get(link_id)
            .await?
            .ok_or_else(not_found_error)?;
        match link.state.as_str() {
            LINK_STATE_PENDING if now >= link.expires_at => {
                self.mark_expired(&mut link, now).await;
                Err(expired_error())
            }
            LINK_STATE_PENDING => Ok(link),
            LINK_STATE_SIGNED => Err(conflict(
                "link_not_pending",
                "This request has already been signed.",
            )),
            LINK_STATE_DENIED => Err(conflict(
                "link_not_pending",
                "This request has been denied.",
            )),
            _ => Err(expired_error()),
        }
    }
    async fn verify_turnstile(
        &self,
        token: &str,
        remote_ip: Option<&str>,
    ) -> Result<(), ServiceError> {
        let token = token.trim();
        if token.is_empty() {
            return Err(forbidden(
                "turnstile_failed",
                "Complete the Turnstile challenge and try again.",
            ));
        }
        match self.turnstile.verify(token, remote_ip).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(forbidden(
                "turnstile_failed",
                "Turnstile verification failed. Try again.",
            )),
            Err(_) => Err(upstream(
                "turnstile_unavailable",
                "Could not verify the challenge. Try again later.",
            )),
        }
    }
    async fn check_rate_limit(&self, key: &str, limit: u32, now: i64) -> Result<(), ServiceError> {
        if self
            .store
            .rate_limit_hit(key, limit, RATE_LIMIT_WINDOW_SECONDS, now)
            .await?
        {
            Ok(())
        } else {
            Err(limited(
                "rate_limited",
                "Too many requests. Try again later.",
            ))
        }
    }
}
fn decode_csr(raw: &str) -> Result<Vec<u8>, ServiceError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_CSR_BASE64_CHARS {
        return Err(bad(
            "invalid_csr",
            "The certificate request is missing or too large.",
        ));
    }
    let der = STANDARD.decode(raw).map_err(|_| {
        bad(
            "invalid_csr",
            "The certificate request must be valid base64-encoded DER.",
        )
    })?;
    if der.is_empty() || der.len() > MAX_CSR_DER_BYTES {
        return Err(bad(
            "invalid_csr",
            "The certificate request must be no larger than 16 KiB.",
        ));
    }
    apple_certs::validate_rsa_csr(&der, MIN_RSA_BITS).map_err(|_| {
        bad(
            "invalid_csr",
            "The certificate request must be a valid RSA-2048 or stronger PKCS#10 CSR.",
        )
    })?;
    Ok(der)
}
fn remote_ip_key(remote_ip: Option<&str>) -> String {
    let ip = remote_ip
        .map(str::trim)
        .filter(|ip| !ip.is_empty())
        .unwrap_or("unknown");
    ip.chars().take(64).collect::<String>().to_ascii_lowercase()
}
fn validate_tenant_name(raw: &str) -> Result<String, ServiceError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_TENANT_NAME_CHARS {
        return Err(bad(
            "invalid_request",
            "tenant_name must be between 1 and 200 characters.",
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(bad(
            "invalid_request",
            "tenant_name contains invalid characters.",
        ));
    }
    Ok(name.to_string())
}
fn validate_server_origin(raw: &str) -> Result<String, ServiceError> {
    let invalid = || {
        bad(
            "invalid_request",
            "server_origin must be an http or https origin.",
        )
    };
    let origin = raw.trim();
    if origin.is_empty()
        || origin.chars().count() > MAX_SERVER_ORIGIN_CHARS
        || origin
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
        || origin.contains('?')
        || origin.contains('#')
        || origin.contains('@')
    {
        return Err(invalid());
    }
    let (scheme, rest) = origin
        .strip_prefix("https://")
        .map(|rest| ("https", rest))
        .or_else(|| origin.strip_prefix("http://").map(|rest| ("http", rest)))
        .ok_or_else(invalid)?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.is_empty() || authority.contains('/') {
        return Err(invalid());
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (ipv6, remainder) = inner.split_once(']').ok_or_else(invalid)?;
        if ipv6.is_empty()
            || !ipv6
                .chars()
                .all(|ch| ch.is_ascii_hexdigit() || ch == ':' || ch == '.')
        {
            return Err(invalid());
        }
        let port = if remainder.is_empty() {
            None
        } else {
            Some(remainder.strip_prefix(':').ok_or_else(invalid)?)
        };
        (format!("[{ipv6}]"), port)
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if host.is_empty()
            || host.len() > 253
            || host.contains("..")
            || host.starts_with('.')
            || host.ends_with('.')
            || host.starts_with('-')
            || host.ends_with('-')
            || !host
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')
        {
            return Err(invalid());
        }
        (host.to_string(), port)
    };
    if let Some(port) = port {
        if port.is_empty()
            || port.len() > 5
            || !port.bytes().all(|byte| byte.is_ascii_digit())
            || port.parse::<u16>().map(|value| value == 0).unwrap_or(true)
        {
            return Err(invalid());
        }
        Ok(format!("{scheme}://{host}:{port}"))
    } else {
        Ok(format!("{scheme}://{host}"))
    }
}
fn normalize_email(raw: &str) -> Result<String, ServiceError> {
    let invalid = || bad("invalid_email", "Enter a valid email address.");
    let email = raw.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return Err(invalid());
    };
    let local_ok = !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(ch));
    let domain_ok = !domain.is_empty()
        && domain.len() <= 253
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        });
    if email.is_empty()
        || email.len() > 254
        || !email.is_ascii()
        || email
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '<' | '>' | ','))
        || !local_ok
        || !domain_ok
    {
        return Err(invalid());
    }
    Ok(email.to_ascii_lowercase())
}
fn random_bytes<const N: usize>() -> Result<[u8; N], ServiceError> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out)?;
    Ok(out)
}
fn random_token(len: usize) -> Result<String, ServiceError> {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn generate_code() -> Result<String, ServiceError> {
    let random = u32::from_le_bytes(random_bytes::<4>()?);
    let value = ((u64::from(random) * 1_000_000) >> 32) as u32;
    Ok(format!("{value:06}"))
}
pub const fn max_code_attempts() -> u32 {
    MAX_CODE_ATTEMPTS
}
