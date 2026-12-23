//! The per-tenant RSA CA used for Apple device management.
//!
//! Each tenant gets its own RSA CA, separate from the Android ECDSA PKI. The
//! key is encrypted with the server master key and stored under
//! `tenants/{tenant}/apple/`. A depot lease stops replicas generating a CA at
//! the same time.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use mttx_depot::{
    AppleCaRecord, AppleCertificateBinding, AppleIssuedCertificateRecord, Depot, NewAppleCa,
    NewAppleIssuedCertificate,
};
use mttx_domain::{Clock, Entropy, EntropyRng, TenantId, Timestamp};
use mttx_storage::Storage;

use crate::crypto::SecretCrypto;
use crate::lease;

const CA_LIFETIME_DAYS: i64 = 5 * 365;
const CA_RENEW_AFTER_DAYS: i64 = 4 * 365;
const ISSUED_CERT_LIFETIME_DAYS: i64 = 365;

#[derive(Debug)]
pub struct ApplePkiError(String);

impl ApplePkiError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for ApplePkiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ApplePkiError {}

type Result<T> = std::result::Result<T, ApplePkiError>;

#[derive(Clone)]
pub struct ApplePki {
    storage: Arc<dyn Storage>,
    depot: Arc<dyn Depot>,
    crypto: SecretCrypto,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    device_identity_cas: Vec<apple_certs::Certificate>,
}

impl ApplePki {
    pub fn new(
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
    ) -> Self {
        let apple_device_ca =
            apple_certs::Certificate::from_pem(apple_certs::APPLE_IPHONE_DEVICE_CA)
                .expect("the embedded Apple iPhone Device CA is a valid certificate");
        Self {
            storage,
            depot,
            crypto,
            clock,
            entropy,
            device_identity_cas: vec![apple_device_ca],
        }
    }

    /// Also accept device identities issued by `ca`, so tests can stand in
    /// for Apple's device CA.
    pub fn trust_device_identity_ca(&mut self, ca: apple_certs::Certificate) {
        self.device_identity_cas.push(ca);
    }

    /// Verify attributes a device signed with its Apple device identity and
    /// return the signed content.
    pub fn verify_device_attributes(&self, signed: &[u8]) -> Result<Vec<u8>> {
        let verified = apple_certs::cms_verify_attached(signed)
            .map_err(|error| ApplePkiError::new(format!("invalid device signature: {error}")))?;
        verified
            .signer
            .verify_chain_signatures(&verified.certificates, &self.device_identity_cas)
            .map_err(|error| {
                ApplePkiError::new(format!("not signed by an Apple device identity: {error}"))
            })?;
        Ok(verified.content)
    }

    async fn fresh_ca(&self, tenant: &TenantId) -> Result<Option<AppleCaRecord>> {
        let Some(current) = self
            .depot
            .apple_ca_current(tenant)
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))?
        else {
            return Ok(None);
        };
        let renew_at = current.created_at.add_days(CA_RENEW_AFTER_DAYS);
        let now = self.clock.now();
        Ok((now < renew_at && now < current.not_after).then_some(current))
    }

    fn ca_purpose(tenant: &TenantId, issuer_id: &str) -> String {
        format!("mattrax apple ca {tenant} {issuer_id}")
    }

    async fn store_key(
        &self,
        tenant: &TenantId,
        issuer_id: &str,
        key: &apple_certs::PrivateKey,
    ) -> Result<String> {
        let storage_key = format!("tenants/{tenant}/apple/ca/{issuer_id}.key.enc");
        let purpose = Self::ca_purpose(tenant, issuer_id);
        let encrypted = self
            .crypto
            .encrypt_string(
                &purpose,
                &key.to_pkcs8_pem()
                    .map_err(|error| ApplePkiError::new(error.to_string()))?,
            )
            .map_err(|error| ApplePkiError::new(error.to_string()))?;
        self.storage
            .put(&storage_key, encrypted.as_bytes())
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))?;
        Ok(storage_key)
    }

    async fn load_key(
        &self,
        tenant: &TenantId,
        record: &AppleCaRecord,
    ) -> Result<apple_certs::PrivateKey> {
        let Some(bytes) = self
            .storage
            .get(&record.key_storage_key)
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))?
        else {
            return Err(ApplePkiError::new(format!(
                "Apple CA key blob '{}' is missing",
                record.key_storage_key
            )));
        };
        let encoded = String::from_utf8(bytes)
            .map_err(|_| ApplePkiError::new("Apple CA key blob is not UTF-8"))?;
        let purpose = Self::ca_purpose(tenant, &record.issuer_id);
        let pem = self
            .crypto
            .decrypt_bytes(&purpose, &encoded)
            .map_err(|error| ApplePkiError::new(error.to_string()))?;
        let pem =
            String::from_utf8(pem).map_err(|_| ApplePkiError::new("Apple CA key is not UTF-8"))?;
        apple_certs::PrivateKey::from_pkcs8_pem(&pem)
            .map_err(|error| ApplePkiError::new(format!("invalid Apple CA key: {error}")))
    }

    /// Ensure the tenant has a current Apple CA, rotating it after four years.
    pub async fn ensure_ca(&self, tenant: &TenantId) -> Result<AppleCaRecord> {
        if let Some(current) = self.fresh_ca(tenant).await? {
            return Ok(current);
        }
        let lease_name = format!("apple:pki:{tenant}");
        let acquired = lease::try_acquire(
            self.depot.as_ref(),
            self.clock.as_ref(),
            self.entropy.as_ref(),
            "apple",
            &lease_name,
            60,
        )
        .await
        .map_err(|error| ApplePkiError::new(error.to_string()))?;
        if !acquired {
            return lease::poll_until(Duration::from_secs(60), || self.fresh_ca(tenant))
                .await?
                .ok_or_else(|| {
                    ApplePkiError::new(
                        "timed out waiting for another request to generate the Apple tenant CA",
                    )
                });
        }
        if let Some(current) = self.fresh_ca(tenant).await? {
            return Ok(current);
        }
        let history = self
            .depot
            .apple_ca_history(tenant)
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))?;
        let generation = history
            .iter()
            .map(|record| record.generation)
            .max()
            .unwrap_or(0)
            + 1;
        let issuer_id = format!(
            "aiss_{}",
            mttx_domain::new_ulid(self.clock.as_ref(), self.entropy.as_ref())
        );
        let key =
            apple_certs::PrivateKey::generate_rsa_2048(&mut EntropyRng::new(self.entropy.as_ref()))
                .map_err(|error| ApplePkiError::new(format!("generate Apple CA key: {error}")))?;
        let now = self.clock.now();
        let not_before = now.add_seconds(-300).unix_timestamp();
        let not_after = now.add_days(CA_LIFETIME_DAYS);
        let cert = apple_certs::Certificate::self_signed_ca(
            &mut EntropyRng::new(self.entropy.as_ref()),
            &key,
            &format!("Mattrax Apple MDM CA {tenant}"),
            not_before,
            not_after.unix_timestamp(),
        )
        .map_err(|error| ApplePkiError::new(format!("create Apple CA certificate: {error}")))?;
        let cert_pem = cert.to_pem();
        let key_storage_key = self.store_key(tenant, &issuer_id, &key).await?;
        self.depot
            .apple_ca_add(NewAppleCa {
                tenant_id: tenant.clone(),
                issuer_id,
                generation,
                cert_pem,
                key_storage_key,
                created_at: now,
                not_after,
            })
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))
    }

    /// Load the current CA certificate and key for signing SCEP responses.
    pub async fn current_ca(
        &self,
        tenant: &TenantId,
    ) -> Result<(
        AppleCaRecord,
        apple_certs::Certificate,
        apple_certs::PrivateKey,
    )> {
        let record = self.ensure_ca(tenant).await?;
        let cert = apple_certs::Certificate::from_pem(&record.cert_pem).map_err(|error| {
            ApplePkiError::new(format!("invalid Apple CA certificate: {error}"))
        })?;
        let key = self.load_key(tenant, &record).await?;
        Ok((record, cert, key))
    }

    /// Issue a device identity certificate from a SCEP CSR for the device in
    /// `binding`.
    pub async fn issue_certificate(
        &self,
        tenant: &TenantId,
        csr_der: &[u8],
        binding: AppleCertificateBinding,
    ) -> Result<AppleIssuedCertificateRecord> {
        apple_certs::validate_rsa_csr(csr_der, 2048)
            .map_err(|error| ApplePkiError::new(format!("invalid CSR: {error}")))?;
        let (ca_record, ca_cert, ca_key) = self.current_ca(tenant).await?;
        let now = self.clock.now();
        let not_before = now.add_seconds(-300).unix_timestamp();
        let not_after = now.add_days(ISSUED_CERT_LIFETIME_DAYS);
        let cert = apple_certs::Certificate::sign_csr(
            &mut EntropyRng::new(self.entropy.as_ref()),
            csr_der,
            &ca_cert,
            &ca_key,
            None,
            Some(tenant.as_str()),
            not_before,
            not_after.unix_timestamp(),
        )
        .map_err(|error| ApplePkiError::new(format!("sign device certificate: {error}")))?;
        let serial = cert.serial();
        let mut chain_pem = cert.to_pem();
        if !chain_pem.ends_with('\n') {
            chain_pem.push('\n');
        }
        chain_pem.push_str(&ca_record.cert_pem);
        let record = NewAppleIssuedCertificate {
            id: format!(
                "aic_{}",
                mttx_domain::new_ulid(self.clock.as_ref(), self.entropy.as_ref())
            ),
            tenant_id: tenant.clone(),
            device_id: None,
            serial,
            issuer_id: ca_record.issuer_id,
            certificate_chain_pem: chain_pem,
            issued_at: now,
            expires_at: not_after,
            binding,
        };
        self.depot
            .apple_certificate_create(record)
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))
    }

    /// Verify that a certificate is a live issued identity for the tenant.
    pub async fn verify_issued_certificate(
        &self,
        tenant: &TenantId,
        cert_der: &[u8],
        now: Timestamp,
    ) -> Result<AppleIssuedCertificateRecord> {
        let cert = apple_certs::Certificate::from_der(cert_der)
            .map_err(|error| ApplePkiError::new(format!("invalid device certificate: {error}")))?;
        let record = self
            .depot
            .apple_certificate_find_by_serial(&cert.serial())
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))?
            .ok_or_else(|| ApplePkiError::new("certificate has no issuance record"))?;
        if record.tenant_id != *tenant {
            return Err(ApplePkiError::new("certificate belongs to another tenant"));
        }
        if record.revoked_at.is_some() {
            return Err(ApplePkiError::new("certificate has been revoked"));
        }
        if record.expires_at <= now {
            return Err(ApplePkiError::new("certificate has expired"));
        }
        if cert.not_before() > now.unix_timestamp() || cert.not_after() <= now.unix_timestamp() {
            return Err(ApplePkiError::new(
                "certificate is outside its validity period",
            ));
        }
        let history = self
            .depot
            .apple_ca_history(tenant)
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))?;
        let ca = history
            .iter()
            .find(|ca| ca.issuer_id == record.issuer_id)
            .ok_or_else(|| ApplePkiError::new("issuer CA is missing"))?;
        let ca_cert = apple_certs::Certificate::from_pem(&ca.cert_pem)
            .map_err(|error| ApplePkiError::new(format!("invalid issuer CA: {error}")))?;
        cert.verify_signed_by(&ca_cert)
            .map_err(|error| ApplePkiError::new(format!("certificate chain invalid: {error}")))?;
        Ok(record)
    }
}
