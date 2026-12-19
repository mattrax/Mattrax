//! Mattrax private PKI for Android device management.
//!
//! Root CA, per-tenant issuing CAs and the management listener's TLS
//! certificate are generated once and renewed before expiry. Private keys are
//! encrypted with the server master key and stored in blob storage while
//! metadata lives in the depot. A depot lease ensures only one replica
//! generates or rotates a key at a time.

use std::fmt;
use std::sync::Arc;

use base64::Engine as _;
use mttx_depot::{Depot, NewIssuedCertificate, PkiStateRecord};
use mttx_domain::{TenantId, Timestamp};
use mttx_storage::Storage;
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, DistinguishedName,
    DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    PKCS_ECDSA_P256_SHA256, SanType, SerialNumber,
};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256 as Sha256Digest};
use time::OffsetDateTime;
use x509_parser::prelude::FromDer;

use crate::crypto::SecretCrypto;

/// A PKI operation failed.
#[derive(Debug)]
pub struct PkiError(String);

impl PkiError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for PkiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PkiError {}

type PkiResult<T> = Result<T, PkiError>;

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn random_bytes<const N: usize>() -> [u8; N] {
    use rand::Rng as _;
    let mut bytes = [0u8; N];
    rand::rng().fill_bytes(&mut bytes);
    bytes
}

fn to_dt(ts: Timestamp) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(ts.unix_timestamp()).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

fn from_dt(dt: OffsetDateTime) -> Timestamp {
    Timestamp::from_unix_timestamp(dt.unix_timestamp()).unwrap_or(Timestamp::UNIX_EPOCH)
}

fn now_dt() -> OffsetDateTime {
    to_dt(Timestamp::now())
}

fn pem_to_der(pem: &str) -> PkiResult<Vec<u8>> {
    let body: String = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect::<Vec<_>>()
        .join("");
    base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .map_err(|error| PkiError::new(format!("invalid PEM: {error}")))
}

/// The DER of the first certificate in a PEM chain.
pub fn chain_leaf_der(chain_pem: &str) -> PkiResult<Vec<u8>> {
    let first = chain_pem
        .split_inclusive("-----END CERTIFICATE-----")
        .next()
        .ok_or_else(|| PkiError::new("certificate chain is empty"))?;
    pem_to_der(first)
}

fn cert_der_from_pem(pem: &str) -> PkiResult<CertificateDer<'static>> {
    Ok(CertificateDer::from(pem_to_der(pem)?))
}

/// Compute the unpadded base64url SHA-256 of a certificate's SPKI.
pub fn certificate_spki_pin(der: &[u8]) -> PkiResult<String> {
    let (_, cert) = x509_parser::parse_x509_certificate(der)
        .map_err(|error| PkiError::new(format!("invalid certificate: {error}")))?;
    Ok(b64url(&Sha256Digest::digest(cert.public_key().raw)))
}

/// Extract the issuer common name and serial from a DER certificate.
pub fn certificate_identity(der: &[u8]) -> PkiResult<CertificateIdentity> {
    let (_, cert) = x509_parser::parse_x509_certificate(der)
        .map_err(|error| PkiError::new(format!("invalid certificate: {error}")))?;
    let issuer = cert
        .issuer()
        .iter_common_name()
        .next()
        .and_then(|cn| cn.as_str().ok())
        .map(str::to_owned)
        .ok_or_else(|| PkiError::new("certificate issuer has no common name"))?;
    let serial = hex::encode(cert.raw_serial());
    Ok(CertificateIdentity {
        issuer_cn: issuer,
        serial,
        not_after: from_dt(cert.validity().not_after.to_datetime()),
        not_before: from_dt(cert.validity().not_before.to_datetime()),
    })
}

/// Identity fields extracted from an X.509 certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificateIdentity {
    pub issuer_cn: String,
    pub serial: String,
    pub not_before: Timestamp,
    pub not_after: Timestamp,
}

/// Compute the SPKI pin for a DER-encoded PKCS#10 CSR.
pub fn csr_spki_pin(csr_der: &[u8]) -> PkiResult<String> {
    let (_, csr) = x509_parser::certification_request::X509CertificationRequest::from_der(csr_der)
        .map_err(|error| PkiError::new(format!("invalid CSR: {error}")))?;
    Ok(b64url(&Sha256Digest::digest(
        csr.certification_request_info.subject_pki.raw,
    )))
}

/// Persisted root CA metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RootState {
    pub generation: u32,
    pub key_id: String,
    pub cert_pem: String,
    pub spki_pin: String,
    pub created_at: Timestamp,
    pub not_after: Timestamp,
}

/// Persisted per-tenant issuing CA state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IssuerState {
    pub tenant_id: TenantId,
    pub issuer_id: String,
    pub generation: u32,
    pub cert_pem: String,
    pub key_id: String,
    pub key_storage_key: String,
    pub created_at: Timestamp,
    pub not_after: Timestamp,
    pub retired_at: Option<Timestamp>,
}

/// Current and previous tenant issuers. Previous issuers stay trusted until
/// the last leaf they signed expires.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TenantIssuerState {
    pub current: IssuerState,
    pub history: Vec<IssuerState>,
}

/// Persisted management listener TLS certificate metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerCertificateState {
    pub generation: u32,
    pub key_id: String,
    pub cert_pem: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
}

const ROOT_STATE_KEY: &str = "pki:root";
const SERVER_STATE_KEY: &str = "pki:server";
const ROOT_LIFETIME_DAYS: i64 = 3650;
const ISSUER_LIFETIME_DAYS: i64 = 365;
const ISSUER_RENEW_FRACTION_DAYS: i64 = 243; // two thirds of a year
const SERVER_LIFETIME_DAYS: i64 = 90;
const SERVER_RENEW_AFTER_DAYS: i64 = 60;
pub const DEVICE_LIFETIME_DAYS: i64 = 90;
pub const DEVICE_RENEW_AFTER_DAYS: i64 = 60;
pub const EXPIRED_GRACE_DAYS: i64 = 90;

fn issuer_state_key(tenant: &TenantId) -> String {
    format!("pki:issuer:{tenant}")
}

/// The PKI signing and issuance service.
#[derive(Clone)]
pub struct Pki {
    storage: Arc<dyn Storage>,
    depot: Arc<dyn Depot>,
    crypto: SecretCrypto,
    hostnames: Vec<String>,
}

impl Pki {
    pub fn new(
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
        hostnames: Vec<String>,
    ) -> Self {
        let hostnames = if hostnames.is_empty() {
            vec!["localhost".to_owned()]
        } else {
            hostnames
        };
        Self {
            storage,
            depot,
            crypto,
            hostnames,
        }
    }

    /// Build from the process environment, reading `MATTRAX_MDM_HOSTNAME` and
    /// `MATTRAX_MDM_SANS`.
    pub fn from_env(
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
    ) -> Self {
        let mut hostnames = Vec::new();
        if let Ok(host) = std::env::var("MATTRAX_MDM_HOSTNAME")
            && !host.trim().is_empty()
        {
            hostnames.push(host.trim().to_owned());
        }
        if let Ok(list) = std::env::var("MATTRAX_MDM_SANS") {
            for entry in list.split(',') {
                let entry = entry.trim();
                if !entry.is_empty() && !hostnames.iter().any(|existing| existing == entry) {
                    hostnames.push(entry.to_owned());
                }
            }
        }
        if hostnames.is_empty() {
            hostnames.push("localhost".to_owned());
        }
        Self::new(storage, depot, crypto, hostnames)
    }

    async fn state_get(&self, key: &str) -> PkiResult<Option<String>> {
        Ok(self
            .depot
            .pki_state_get(key)
            .await
            .map_err(|error| PkiError::new(error.to_string()))?
            .map(|record: PkiStateRecord| record.value))
    }

    async fn state_put(&self, key: &str, value: &str) -> PkiResult<()> {
        self.depot
            .pki_state_put(key, value, Timestamp::now())
            .await
            .map_err(|error| PkiError::new(error.to_string()))
    }

    async fn try_lease(&self, name: &str, duration_seconds: i64) -> PkiResult<Option<LeaseGuard>> {
        let holder = format!("srv-{}", ulid::Ulid::generate());
        let now = Timestamp::now();
        let expires_at = now.add_seconds(duration_seconds);
        let acquired = self
            .depot
            .lease_acquire(name, &holder, now, expires_at)
            .await
            .map_err(|error| PkiError::new(error.to_string()))?;
        if acquired {
            Ok(Some(LeaseGuard {
                depot: Arc::clone(&self.depot),
                name: name.to_owned(),
                holder,
            }))
        } else {
            Ok(None)
        }
    }

    async fn store_key(&self, key: &str, purpose: &str, key_pem: &str) -> PkiResult<()> {
        let encrypted = self
            .crypto
            .encrypt_bytes(purpose, key_pem.as_bytes())
            .map_err(|error| PkiError::new(error.to_string()))?;
        self.storage
            .put(key, encrypted.as_bytes())
            .await
            .map_err(|error| PkiError::new(error.to_string()))
    }

    async fn load_key(&self, key: &str, purpose: &str) -> PkiResult<KeyPair> {
        let Some(bytes) = self
            .storage
            .get(key)
            .await
            .map_err(|error| PkiError::new(error.to_string()))?
        else {
            return Err(PkiError::new(format!("PKI key blob '{key}' is missing")));
        };
        let encoded =
            String::from_utf8(bytes).map_err(|_| PkiError::new("PKI key blob is not UTF-8"))?;
        let pem = self
            .crypto
            .decrypt_bytes(purpose, &encoded)
            .map_err(|error| PkiError::new(error.to_string()))?;
        let pem = String::from_utf8(pem).map_err(|_| PkiError::new("PKI key is not UTF-8"))?;
        KeyPair::from_pem(&pem).map_err(|error| PkiError::new(format!("invalid PKI key: {error}")))
    }

    /// Ensure the root CA exists, generating it once under a depot lease.
    pub async fn ensure_root(&self) -> PkiResult<RootState> {
        if let Some(state) = self.root_state().await? {
            return Ok(state);
        }
        let Some(_lease) = self.try_lease("pki:root", 60).await? else {
            if let Some(state) = self.root_state().await? {
                return Ok(state);
            }
            return Err(PkiError::new("another replica is generating the root CA"));
        };
        if let Some(state) = self.root_state().await? {
            return Ok(state);
        }
        let key_id = format!("root-{}", ulid::Ulid::generate());
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|error| PkiError::new(format!("generate root key: {error}")))?;
        let now = now_dt();
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "Mattrax Root CA 1");
        params.distinguished_name = dn;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        params.serial_number = Some(SerialNumber::from_slice(&random_bytes::<16>()));
        params.not_before = now - time::Duration::minutes(5);
        params.not_after = now + time::Duration::days(ROOT_LIFETIME_DAYS);
        let cert = params
            .self_signed(&key)
            .map_err(|error| PkiError::new(format!("self-sign root: {error}")))?;
        let cert_pem = cert.pem();
        let der = cert.der();
        let spki_pin = certificate_spki_pin(der)?;
        let storage_key = format!("pki/root/{key_id}.key.enc");
        let purpose = format!("mattrax pki root {key_id}");
        self.store_key(&storage_key, &purpose, &key.serialize_pem())
            .await?;
        let state = RootState {
            generation: 1,
            key_id,
            cert_pem,
            spki_pin,
            created_at: from_dt(now),
            not_after: from_dt(params.not_after),
        };
        self.state_put(
            ROOT_STATE_KEY,
            &serde_json::to_string(&state).unwrap_or_default(),
        )
        .await?;
        Ok(state)
    }

    pub async fn root_state(&self) -> PkiResult<Option<RootState>> {
        match self.state_get(ROOT_STATE_KEY).await? {
            Some(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|error| PkiError::new(format!("invalid root PKI state: {error}"))),
            None => Ok(None),
        }
    }

    async fn root_issuer(&self) -> PkiResult<(RootState, Issuer<'static, KeyPair>)> {
        let root = self.ensure_root().await?;
        let purpose = format!("mattrax pki root {}", root.key_id);
        let key = self
            .load_key(&format!("pki/root/{}.key.enc", root.key_id), &purpose)
            .await?;
        let issuer = Issuer::from_ca_cert_pem(&root.cert_pem, key)
            .map_err(|error| PkiError::new(format!("load root issuer: {error}")))?;
        Ok((root, issuer))
    }

    /// Return the tenant's current issuing CA, generating or rotating it when
    /// missing or past two thirds of its life.
    pub async fn ensure_tenant_issuer(&self, tenant: &TenantId) -> PkiResult<IssuerState> {
        let state = self.tenant_issuer_state(tenant).await?;
        if let Some(state) = &state {
            let current = &state.current;
            let renew_at = current.created_at.add_days(ISSUER_RENEW_FRACTION_DAYS);
            if Timestamp::now() < renew_at && Timestamp::now() < current.not_after {
                return Ok(current.clone());
            }
        }
        let lease_name = format!("pki:issuer:{tenant}");
        let Some(_lease) = self.try_lease(&lease_name, 60).await? else {
            if let Some(state) = self.tenant_issuer_state(tenant).await? {
                return Ok(state.current);
            }
            return Err(PkiError::new(
                "another replica is generating the tenant issuer",
            ));
        };
        // Re-check after acquiring the lease.
        let existing = self.tenant_issuer_state(tenant).await?;
        if let Some(state) = &existing {
            let current = &state.current;
            let renew_at = current.created_at.add_days(ISSUER_RENEW_FRACTION_DAYS);
            if Timestamp::now() < renew_at && Timestamp::now() < current.not_after {
                return Ok(current.clone());
            }
        }

        let (root, root_issuer) = self.root_issuer().await?;
        let _ = root;
        let generation = existing
            .as_ref()
            .map(|state| state.current.generation + 1)
            .unwrap_or(1);
        let issuer_id = format!("iss_{}", ulid::Ulid::generate());
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|error| PkiError::new(format!("generate issuer key: {error}")))?;
        let now = now_dt();
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, &issuer_id);
        params.distinguished_name = dn;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        params.serial_number = Some(SerialNumber::from_slice(&random_bytes::<16>()));
        params.not_before = now - time::Duration::minutes(5);
        params.not_after = now + time::Duration::days(ISSUER_LIFETIME_DAYS);
        let cert = params
            .signed_by(&key, &root_issuer)
            .map_err(|error| PkiError::new(format!("sign issuer cert: {error}")))?;
        let cert_pem = cert.pem();
        let key_id = format!("{issuer_id}-key");
        let storage_key = format!("tenants/{tenant}/pki/issuers/{key_id}.key.enc");
        let purpose = format!("mattrax pki issuer {tenant} {key_id}");
        self.store_key(&storage_key, &purpose, &key.serialize_pem())
            .await?;
        let current = IssuerState {
            tenant_id: tenant.clone(),
            issuer_id,
            generation,
            cert_pem,
            key_id,
            key_storage_key: storage_key,
            created_at: from_dt(now),
            not_after: from_dt(params.not_after),
            retired_at: None,
        };
        let mut history = existing
            .as_ref()
            .map(|state| state.history.clone())
            .unwrap_or_default();
        if let Some(previous) = existing.as_ref().map(|state| &state.current) {
            let mut previous = previous.clone();
            previous.retired_at = Some(from_dt(now));
            history.push(previous);
        }
        let next = TenantIssuerState {
            current: current.clone(),
            history,
        };
        self.state_put(
            &issuer_state_key(tenant),
            &serde_json::to_string(&next).unwrap_or_default(),
        )
        .await?;
        Ok(current)
    }

    async fn tenant_issuer_state(&self, tenant: &TenantId) -> PkiResult<Option<TenantIssuerState>> {
        match self.state_get(&issuer_state_key(tenant)).await? {
            Some(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|error| PkiError::new(format!("invalid issuer PKI state: {error}"))),
            None => Ok(None),
        }
    }

    async fn tenant_issuer(
        &self,
        tenant: &TenantId,
    ) -> PkiResult<(IssuerState, Issuer<'static, KeyPair>)> {
        let issuer = self.ensure_tenant_issuer(tenant).await?;
        let purpose = format!("mattrax pki issuer {tenant} {}", issuer.key_id);
        let key = self.load_key(&issuer.key_storage_key, &purpose).await?;
        let signing = Issuer::from_ca_cert_pem(&issuer.cert_pem, key)
            .map_err(|error| PkiError::new(format!("load issuer signing key: {error}")))?;
        Ok((issuer, signing))
    }

    /// Ensure the management listener's server certificate exists and is
    /// rotated before 60 of its 90 days.
    pub async fn ensure_server_certificate(&self) -> PkiResult<ServerCertificateState> {
        if let Some(state) = self.server_certificate_state().await? {
            let renew_at = state.issued_at.add_days(SERVER_RENEW_AFTER_DAYS);
            if Timestamp::now() < renew_at && Timestamp::now() < state.expires_at {
                return Ok(state);
            }
        }
        let Some(_lease) = self.try_lease("pki:server", 60).await? else {
            if let Some(state) = self.server_certificate_state().await? {
                return Ok(state);
            }
            return Err(PkiError::new(
                "another replica is rotating the server certificate",
            ));
        };
        if let Some(state) = self.server_certificate_state().await? {
            let renew_at = state.issued_at.add_days(SERVER_RENEW_AFTER_DAYS);
            if Timestamp::now() < renew_at && Timestamp::now() < state.expires_at {
                return Ok(state);
            }
        }
        let (_, root_issuer) = self.root_issuer().await?;
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|error| PkiError::new(format!("generate server key: {error}")))?;
        let now = now_dt();
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(
            DnType::CommonName,
            self.hostnames
                .first()
                .map(String::as_str)
                .unwrap_or("localhost"),
        );
        params.distinguished_name = dn;
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.serial_number = Some(SerialNumber::from_slice(&random_bytes::<16>()));
        params.not_before = now - time::Duration::minutes(5);
        params.not_after = now + time::Duration::days(SERVER_LIFETIME_DAYS);
        let mut sans = Vec::new();
        for hostname in &self.hostnames {
            if let Ok(ip) = hostname.parse::<std::net::IpAddr>() {
                sans.push(SanType::IpAddress(ip));
            } else {
                sans.push(SanType::DnsName(hostname.clone().try_into().map_err(
                    |error| PkiError::new(format!("invalid server hostname: {error}")),
                )?));
            }
        }
        params.subject_alt_names = sans;
        let cert = params
            .signed_by(&key, &root_issuer)
            .map_err(|error| PkiError::new(format!("sign server cert: {error}")))?;
        let cert_pem = cert.pem();
        let key_id = format!("server-{}", ulid::Ulid::generate());
        let storage_key = format!("pki/server/{key_id}.key.enc");
        let purpose = format!("mattrax pki server {key_id}");
        self.store_key(&storage_key, &purpose, &key.serialize_pem())
            .await?;
        let generation = self
            .server_certificate_state()
            .await?
            .map(|state| state.generation + 1)
            .unwrap_or(1);
        let state = ServerCertificateState {
            generation,
            key_id,
            cert_pem,
            issued_at: from_dt(now),
            expires_at: from_dt(params.not_after),
        };
        self.state_put(
            SERVER_STATE_KEY,
            &serde_json::to_string(&state).unwrap_or_default(),
        )
        .await?;
        Ok(state)
    }

    pub async fn server_certificate_state(&self) -> PkiResult<Option<ServerCertificateState>> {
        match self.state_get(SERVER_STATE_KEY).await? {
            Some(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|error| PkiError::new(format!("invalid server PKI state: {error}"))),
            None => Ok(None),
        }
    }

    /// Issue a device certificate from a CSR signed via the device's Keystore.
    pub async fn issue_device_certificate(
        &self,
        tenant: &TenantId,
        device: &android_dm_protocol::DeviceId,
        csr_der: &[u8],
        pending: bool,
    ) -> PkiResult<NewIssuedCertificate> {
        let (issuer_state, issuer) = self.tenant_issuer(tenant).await?;
        let csr = CertificateSigningRequestParams::from_der(&csr_der.to_vec().into()).map_err(
            |error| PkiError::new(format!("invalid certificate signing request: {error}")),
        )?;
        let csr_pin = csr_spki_pin(csr_der)?;
        let now = now_dt();
        let serial_bytes = random_bytes::<16>();
        let mut params = csr.params;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, device.as_str());
        params.distinguished_name = dn;
        params.subject_alt_names = Vec::new();
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        params.serial_number = Some(SerialNumber::from_slice(&serial_bytes));
        params.not_before = now - time::Duration::minutes(5);
        params.not_after = now + time::Duration::days(DEVICE_LIFETIME_DAYS);
        let cert = params
            .signed_by(&csr.public_key, &issuer)
            .map_err(|error| PkiError::new(format!("sign device certificate: {error}")))?;
        let der = cert.der();
        let identity = certificate_identity(der)?;
        let mut chain_pem = cert.pem();
        if !chain_pem.ends_with('\n') {
            chain_pem.push('\n');
        }
        chain_pem.push_str(&issuer_state.cert_pem);
        let issued_at = from_dt(now);
        let expires_at = from_dt(params.not_after);
        Ok(NewIssuedCertificate {
            id: android_dm_protocol::CertificateId::generate(),
            tenant_id: tenant.clone(),
            device_id: Some(device.clone()),
            serial: identity.serial,
            issuer_id: issuer_state.issuer_id,
            kind: if pending {
                mttx_depot::CertificateKind::PendingDevice
            } else {
                mttx_depot::CertificateKind::Device
            },
            certificate_chain_pem: chain_pem,
            csr_public_key_sha256: Some(csr_pin),
            issued_at,
            expires_at,
            activated_at: (!pending).then_some(issued_at),
        })
    }

    /// Build rustls server configurations for the normal and renewal listeners.
    ///
    /// The normal listener validates client chains to the root and enforces
    /// certificate expiry. The renewal listener accepts an expired client
    /// certificate at the TLS layer so the application can check the issuance
    /// record and the 90-day grace window; every other route is rejected.
    #[allow(deprecated)]
    pub async fn server_tls_configs(
        &self,
    ) -> PkiResult<(Arc<rustls::ServerConfig>, Arc<rustls::ServerConfig>)> {
        let root = self.ensure_root().await?;
        let server = self.ensure_server_certificate().await?;
        let purpose = format!("mattrax pki server {}", server.key_id);
        let key_pem = self
            .load_key(&format!("pki/server/{}.key.enc", server.key_id), &purpose)
            .await?;
        let key_der_bytes = pem_to_der(&key_pem.serialize_pem())?;
        // The chain includes the root CA so a device enrolling with only a root
        // SPKI pin can validate the server chain and capture the root
        // certificate, as described by the bootstrap discovery flow.
        let cert_chain: Vec<CertificateDer<'static>> = vec![
            cert_der_from_pem(&server.cert_pem)?,
            cert_der_from_pem(&root.cert_pem)?,
        ];
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der_bytes));
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = RootCertStore::empty();
        roots
            .add(cert_der_from_pem(&root.cert_pem)?)
            .map_err(|error| PkiError::new(format!("load root trust anchor: {error}")))?;
        let roots = Arc::new(roots);

        let normal_verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::clone(&roots), Arc::clone(&provider))
                .allow_unauthenticated()
                .build()
                .map_err(|error| PkiError::new(format!("build client verifier: {error}")))?;
        let normal = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .map_err(|error| PkiError::new(format!("protocol versions: {error}")))?
            .with_client_cert_verifier(normal_verifier)
            .with_single_cert(cert_chain.clone(), key_der.clone_key())
            .map_err(|error| PkiError::new(format!("server TLS config: {error}")))?;

        let renewal_verifier = Arc::new(ExpiredClientVerifier {
            provider: Arc::clone(&provider),
        });
        let renewal = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| PkiError::new(format!("protocol versions: {error}")))?
            .with_client_cert_verifier(renewal_verifier)
            .with_single_cert(cert_chain, key_der)
            .map_err(|error| PkiError::new(format!("renewal TLS config: {error}")))?;

        Ok((Arc::new(normal), Arc::new(renewal)))
    }
}

struct LeaseGuard {
    depot: Arc<dyn Depot>,
    name: String,
    holder: String,
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        let depot = Arc::clone(&self.depot);
        let name = self.name.clone();
        let holder = self.holder.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = depot.lease_release(&name, &holder).await;
            });
        }
    }
}

/// A client certificate verifier used only on the renewal listener. It checks
/// the TLS handshake signature proves possession of the private key but leaves
/// chain and expiry enforcement to the application layer, which requires an
/// active or grace-window issuance record.
#[derive(Debug)]
struct ExpiredClientVerifier {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ClientCertVerifier for ExpiredClientVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
