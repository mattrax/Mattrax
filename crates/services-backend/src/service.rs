//! APNs CSR signing link state machine.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use services_api::{
    ApproveRequest, ApproveResponse, CreateLinkRequest, CreateLinkResponse, ErrorResponse,
    LinkStatusResponse, SendEmailRequest, SendEmailResponse, VerifyCodeRequest,
    VerifyCodeResponse,
};

use crate::store::{
    ApnsLinkStore, LINK_STATE_DENIED, LINK_STATE_EXPIRED, LINK_STATE_PENDING, LINK_STATE_SIGNED,
    LinkRecord, MAX_CODE_ATTEMPTS, NewCode, NewLink, NewSession, VerifyOutcome,
};
use crate::traits::{Clock, EmailSender, Turnstile, VendorSigner};
use crate::util::{constant_time_eq, hash_code, hash_token, sha256_hex};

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

fn internal_error() -> ServiceError {
    ServiceError::new(500, "internal_error", "Something went wrong.")
}

fn not_found_error() -> ServiceError {
    ServiceError::new(404, "not_found", "Link not found.")
}

fn expired_error() -> ServiceError {
    ServiceError::new(410, "link_expired", "This request has expired.")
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

    /// Check that the vendor identity can produce a valid certificate chain.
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
        self.check_rate_limit(
            &format!("create:ip:{ip}"),
            CREATE_LIMIT_PER_HOUR,
            now,
        )
        .await?;

        let tenant_name = validate_tenant_name(&request.tenant_name)?;
        let server_origin = validate_server_origin(&request.server_origin)?;

        let csr_b64 = request.csr_der.trim();
        if csr_b64.is_empty() || csr_b64.len() > MAX_CSR_BASE64_CHARS {
            return Err(ServiceError::new(
                400,
                "invalid_csr",
                "The certificate request is missing or too large.",
            ));
        }
        let csr_der = STANDARD.decode(csr_b64).map_err(|_| {
            ServiceError::new(
                400,
                "invalid_csr",
                "The certificate request must be valid base64-encoded DER.",
            )
        })?;
        if csr_der.is_empty() || csr_der.len() > MAX_CSR_DER_BYTES {
            return Err(ServiceError::new(
                400,
                "invalid_csr",
                "The certificate request must be no larger than 16 KiB.",
            ));
        }
        apple_certs::validate_rsa_csr(&csr_der, MIN_RSA_BITS).map_err(|_| {
            ServiceError::new(
                400,
                "invalid_csr",
                "The certificate request must be a valid RSA-2048 or stronger PKCS#10 CSR.",
            )
        })?;

        let csr_sha256 = sha256_hex(&csr_der);
        let link_id = random_token(24)?;
        let poll_token = random_token(32)?;
        let poll_token_hash = hash_token(&poll_token);
        let expires_at = now + LINK_TTL_SECONDS;

        self.store
            .link_create(NewLink {
                id: link_id.clone(),
                csr_der,
                csr_sha256,
                tenant_name,
                server_origin,
                poll_token_hash,
                state: LINK_STATE_PENDING.to_string(),
                created_at: now,
                expires_at,
            })
            .await
            .map_err(|_| internal_error())?;

        let verification_url = format!("{}/link/{}", self.public_url, link_id);
        Ok(CreateLinkResponse {
            link_id,
            poll_token,
            verification_url,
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

        let ip = remote_ip_key(remote_ip);
        self.check_rate_limit(
            &format!("email:link:{}", link.id),
            EMAIL_LIMIT_PER_LINK_PER_HOUR,
            now,
        )
        .await?;
        self.check_rate_limit(
            &format!("email:addr:{email}"),
            EMAIL_LIMIT_PER_ADDRESS_PER_HOUR,
            now,
        )
        .await?;
        self.check_rate_limit(
            &format!("email:ip:{ip}"),
            EMAIL_LIMIT_PER_IP_PER_HOUR,
            now,
        )
        .await?;

        self.verify_turnstile(&request.turnstile_token, remote_ip)
            .await?;

        let code = generate_code()?;
        let code_hash = hash_code(&link.id, &email, &code);
        let code_id = random_token(16)?;
        let expires_at = now + CODE_TTL_SECONDS;

        self.store
            .code_invalidate(&link.id, &email, now)
            .await
            .map_err(|_| internal_error())?;
        self.store
            .code_create(NewCode {
                id: code_id,
                link_id: link.id.clone(),
                email: email.clone(),
                code_hash,
                created_at: now,
                expires_at,
            })
            .await
            .map_err(|_| internal_error())?;

        let verification_url = format!("{}/link/{}", self.public_url, link.id);
        if self
            .email
            .send_code(&email, &code, &link.tenant_name, &verification_url)
            .await
            .is_err()
        {
            let _ = self.store.code_invalidate(&link.id, &email, now).await;
            return Err(ServiceError::new(
                502,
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
            return Err(ServiceError::new(
                400,
                "invalid_code",
                "Enter the 6-digit code from your email.",
            ));
        }

        self.verify_turnstile(&request.turnstile_token, remote_ip)
            .await?;

        let code_hash = hash_code(&link.id, &email, code);
        match self
            .store
            .code_verify(&link.id, &email, &code_hash, now)
            .await
            .map_err(|_| internal_error())?
        {
            VerifyOutcome::Ok => {}
            VerifyOutcome::Wrong { attempts_left } => {
                if attempts_left == 0 {
                    return Err(ServiceError::new(
                        429,
                        "too_many_attempts",
                        "Too many incorrect attempts. Request a new code.",
                    ));
                }
                return Err(ServiceError::new(
                    400,
                    "invalid_code",
                    format!("Incorrect code. {attempts_left} attempts remaining."),
                ));
            }
            VerifyOutcome::Gone => {
                return Err(ServiceError::new(
                    400,
                    "invalid_code",
                    "The code is invalid or has expired. Request a new code.",
                ));
            }
        }

        let session_token = random_token(32)?;
        let token_hash = hash_token(&session_token);
        let expires_at = now + SESSION_TTL_SECONDS;
        self.store
            .session_create(NewSession {
                token_hash,
                link_id: link.id.clone(),
                email: email.clone(),
                created_at: now,
                expires_at,
            })
            .await
            .map_err(|_| internal_error())?;
        self.store
            .link_set_verified_email(&link.id, &email)
            .await
            .map_err(|_| internal_error())?;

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
            return Err(ServiceError::new(
                401,
                "unauthorized",
                "A verified session is required.",
            ));
        }
        let token_hash = hash_token(token);
        let session = self
            .store
            .session_get(&token_hash)
            .await
            .map_err(|_| internal_error())?
            .ok_or_else(|| {
                ServiceError::new(
                    401,
                    "unauthorized",
                    "The verification session is invalid or has expired.",
                )
            })?;
        if now >= session.expires_at {
            return Err(ServiceError::new(
                401,
                "session_expired",
                "The verification session has expired. Verify your email again.",
            ));
        }
        if session.link_id != link_id {
            return Err(ServiceError::new(
                401,
                "unauthorized",
                "The verification session does not belong to this link.",
            ));
        }

        let link = self
            .store
            .link_get(link_id)
            .await
            .map_err(|_| internal_error())?
            .ok_or_else(not_found_error)?;

        if link.state == LINK_STATE_SIGNED {
            return Ok(ApproveResponse {
                state: LINK_STATE_SIGNED.to_string(),
            });
        }
        match link.state.as_str() {
            LINK_STATE_PENDING => {
                if now >= link.expires_at {
                    let _ = self
                        .store
                        .link_set_state(&link.id, LINK_STATE_EXPIRED, None, now)
                        .await;
                    return Err(expired_error());
                }
            }
            LINK_STATE_EXPIRED => return Err(expired_error()),
            LINK_STATE_DENIED => {
                return Err(ServiceError::new(
                    409,
                    "link_not_pending",
                    "This request has been denied.",
                ));
            }
            _ => {
                return Err(ServiceError::new(
                    409,
                    "link_not_pending",
                    "This request can no longer be signed.",
                ));
            }
        }

        self.store
            .link_set_verified_email(&link.id, &session.email)
            .await
            .map_err(|_| internal_error())?;

        let chain = self.signer.chain_pem().map_err(|_| {
            ServiceError::new(
                502,
                "signing_failed",
                "Could not sign the certificate request. Try again later.",
            )
        })?;
        let signature = self.signer.sign_csr(&link.csr_der).map_err(|_| {
            ServiceError::new(
                502,
                "signing_failed",
                "Could not sign the certificate request. Try again later.",
            )
        })?;
        let plist =
            apple_certs::apple_push_csr_plist(&chain, &link.csr_der, &signature).map_err(|_| {
                ServiceError::new(
                    502,
                    "signing_failed",
                    "Could not build the signed certificate request. Try again later.",
                )
            })?;

        self.store
            .link_set_state(&link.id, LINK_STATE_SIGNED, Some(&plist), now)
            .await
            .map_err(|_| internal_error())?;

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
            .await
            .map_err(|_| internal_error())?
            .ok_or_else(not_found_error)?;

        let forbidden = || {
            ServiceError::new(
                403,
                "forbidden",
                "A valid poll token is required to view this request.",
            )
        };
        if poll_token.is_empty() {
            return Err(forbidden());
        }
        let provided_hash = hash_token(poll_token);
        if !constant_time_eq(
            provided_hash.as_bytes(),
            link.poll_token_hash.as_bytes(),
        ) {
            return Err(forbidden());
        }

        if link.state == LINK_STATE_PENDING && now >= link.expires_at {
            let _ = self
                .store
                .link_set_state(&link.id, LINK_STATE_EXPIRED, None, now)
                .await;
            link.state = LINK_STATE_EXPIRED.to_string();
        }

        let plist = link.plist.as_ref().map(|bytes| STANDARD.encode(bytes));
        Ok(LinkStatusResponse {
            id: link.id,
            state: link.state,
            tenant_name: link.tenant_name,
            server_origin: link.server_origin,
            csr_fingerprint: link.csr_sha256,
            verified_email: link.verified_email,
            expires_at: link.expires_at,
            plist,
        })
    }

    async fn pending_link(&self, link_id: &str, now: i64) -> Result<LinkRecord, ServiceError> {
        let link = self
            .store
            .link_get(link_id)
            .await
            .map_err(|_| internal_error())?
            .ok_or_else(not_found_error)?;
        match link.state.as_str() {
            LINK_STATE_PENDING => {
                if now >= link.expires_at {
                    let _ = self
                        .store
                        .link_set_state(&link.id, LINK_STATE_EXPIRED, None, now)
                        .await;
                    Err(expired_error())
                } else {
                    Ok(link)
                }
            }
            LINK_STATE_SIGNED => Err(ServiceError::new(
                409,
                "link_not_pending",
                "This request has already been signed.",
            )),
            LINK_STATE_DENIED => Err(ServiceError::new(
                409,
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
            return Err(ServiceError::new(
                403,
                "turnstile_failed",
                "Complete the Turnstile challenge and try again.",
            ));
        }
        match self.turnstile.verify(token, remote_ip).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(ServiceError::new(
                403,
                "turnstile_failed",
                "Turnstile verification failed. Try again.",
            )),
            Err(_) => Err(ServiceError::new(
                502,
                "turnstile_unavailable",
                "Could not verify the challenge. Try again later.",
            )),
        }
    }

    async fn check_rate_limit(
        &self,
        key: &str,
        limit: u32,
        now: i64,
    ) -> Result<(), ServiceError> {
        let allowed = self
            .store
            .rate_limit_hit(key, limit, RATE_LIMIT_WINDOW_SECONDS, now)
            .await
            .map_err(|_| internal_error())?;
        if allowed {
            Ok(())
        } else {
            Err(ServiceError::new(
                429,
                "rate_limited",
                "Too many requests. Try again later.",
            ))
        }
    }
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
        return Err(ServiceError::new(
            400,
            "invalid_request",
            "tenant_name must be between 1 and 200 characters.",
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(ServiceError::new(
            400,
            "invalid_request",
            "tenant_name contains invalid characters.",
        ));
    }
    Ok(name.to_string())
}

fn validate_server_origin(raw: &str) -> Result<String, ServiceError> {
    let invalid = || {
        ServiceError::new(
            400,
            "invalid_request",
            "server_origin must be an http or https origin.",
        )
    };
    let origin = raw.trim();
    if origin.is_empty() || origin.chars().count() > MAX_SERVER_ORIGIN_CHARS {
        return Err(invalid());
    }
    if origin
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
        || origin.contains('?')
        || origin.contains('#')
        || origin.contains('@')
    {
        return Err(invalid());
    }
    let (scheme, rest) = if let Some(rest) = origin.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = origin.strip_prefix("http://") {
        ("http", rest)
    } else {
        return Err(invalid());
    };
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.is_empty() || authority.contains('/') {
        return Err(invalid());
    }

    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let Some((ipv6, remainder)) = inner.split_once(']') else {
            return Err(invalid());
        };
        if ipv6.is_empty()
            || !ipv6
                .chars()
                .all(|ch| ch.is_ascii_hexdigit() || ch == ':' || ch == '.')
        {
            return Err(invalid());
        }
        let port = if remainder.is_empty() {
            None
        } else if let Some(port) = remainder.strip_prefix(':') {
            Some(port)
        } else {
            return Err(invalid());
        };
        (format!("[{ipv6}]"), port)
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if host.is_empty()
            || host.len() > 253
            || host.starts_with('.')
            || host.ends_with('.')
            || host.starts_with('-')
            || host.ends_with('-')
            || host.contains("..")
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
    let invalid = || {
        ServiceError::new(
            400,
            "invalid_email",
            "Enter a valid email address.",
        )
    };
    let email = raw.trim();
    if email.is_empty() || email.len() > 254 || !email.is_ascii() {
        return Err(invalid());
    }
    if email
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '<' || ch == '>' || ch == ',')
    {
        return Err(invalid());
    }
    let Some((local, domain)) = email.split_once('@') else {
        return Err(invalid());
    };
    if local.is_empty()
        || local.len() > 64
        || domain.is_empty()
        || domain.len() > 253
        || domain.contains('@')
    {
        return Err(invalid());
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return Err(invalid());
    }
    if !local.chars().all(|ch| {
        ch.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(ch)
    }) {
        return Err(invalid());
    }
    if !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return Err(invalid());
    }
    if !domain.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
    }) {
        return Err(invalid());
    }
    Ok(email.to_ascii_lowercase())
}

fn random_bytes<const N: usize>() -> Result<[u8; N], ServiceError> {
    let mut out = [0u8; N];
    getrandom::getrandom(&mut out).map_err(|_| internal_error())?;
    Ok(out)
}

fn random_token(len: usize) -> Result<String, ServiceError> {
    let mut bytes = vec![0u8; len];
    getrandom::getrandom(&mut bytes).map_err(|_| internal_error())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn generate_code() -> Result<String, ServiceError> {
    let random = u32::from_le_bytes(random_bytes::<4>()?);
    let value = ((u64::from(random) * 1_000_000) >> 32) as u32;
    Ok(format!("{value:06}"))
}

/// Expose attempt limit for tests and store implementations.
pub const fn max_code_attempts() -> u32 {
    MAX_CODE_ATTEMPTS
}
