//! The per-tenant RSA CA used for Apple device management.

use std::fmt;
use std::sync::Arc;

use mttx_depot::{
    AppleCaRecord, AppleIssuedCertificateRecord, Depot, NewAppleCa, NewAppleIssuedCertificate,
};
use mttx_domain::{TenantId, Timestamp};
use mttx_storage::Storage;

use crate::crypto::{self, SecretCrypto};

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
}

impl ApplePki {
    pub fn new(storage: Arc<dyn Storage>, depot: Arc<dyn Depot>, crypto: SecretCrypto) -> Self {
        Self {
            storage,
            depot,
            crypto,
        }
    }

    async fn try_lease(&self, name: &str, seconds: i64) -> Result<bool> {
        let holder = format!("apple-{}", ulid::Ulid::generate());
        let now = Timestamp::now();
        self.depot
            .lease_acquire(name, &holder, now, now.add_seconds(seconds))
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))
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
        let pem = key
            .to_pkcs8_pem()
            .map_err(|error| ApplePkiError::new(error.to_string()))?;
        crypto::store_encrypted(
            self.storage.as_ref(),
            &self.crypto,
            &storage_key,
            &Self::ca_purpose(tenant, issuer_id),
            &pem,
        )
        .await
        .map_err(ApplePkiError::new)?;
        Ok(storage_key)
    }

    async fn load_key(
        &self,
        tenant: &TenantId,
        record: &AppleCaRecord,
    ) -> Result<apple_certs::PrivateKey> {
        let pem = crypto::load_encrypted(
            self.storage.as_ref(),
            &self.crypto,
            &record.key_storage_key,
            &Self::ca_purpose(tenant, &record.issuer_id),
            "Apple CA",
        )
        .await
        .map_err(ApplePkiError::new)?;
        apple_certs::PrivateKey::from_pkcs8_pem(&pem)
            .map_err(|error| ApplePkiError::new(format!("invalid Apple CA key: {error}")))
    }

    /// Ensure the tenant has a current Apple CA, rotating it after four years.
    pub async fn ensure_ca(&self, tenant: &TenantId) -> Result<AppleCaRecord> {
        if let Some(current) = self
            .depot
            .apple_ca_current(tenant)
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))?
        {
            let renew_at = current.created_at.add_days(CA_RENEW_AFTER_DAYS);
            if Timestamp::now() < renew_at && Timestamp::now() < current.not_after {
                return Ok(current);
            }
        }
        if !self.try_lease(&format!("apple:pki:{tenant}"), 60).await? {
            if let Some(current) = self
                .depot
                .apple_ca_current(tenant)
                .await
                .map_err(|error| ApplePkiError::new(error.to_string()))?
            {
                return Ok(current);
            }
            return Err(ApplePkiError::new(
                "another replica is generating the Apple tenant CA",
            ));
        }
        if let Some(current) = self
            .depot
            .apple_ca_current(tenant)
            .await
            .map_err(|error| ApplePkiError::new(error.to_string()))?
        {
            let renew_at = current.created_at.add_days(CA_RENEW_AFTER_DAYS);
            if Timestamp::now() < renew_at && Timestamp::now() < current.not_after {
                return Ok(current);
            }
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
        let issuer_id = format!("aiss_{}", ulid::Ulid::generate());
        let key = apple_certs::PrivateKey::generate_rsa_2048()
            .map_err(|error| ApplePkiError::new(format!("generate Apple CA key: {error}")))?;
        let now = Timestamp::now();
        let not_after = now.add_days(CA_LIFETIME_DAYS);
        let cert = apple_certs::Certificate::self_signed_ca(
            &key,
            &format!("Mattrax Apple MDM CA {tenant}"),
            now.add_seconds(-300).unix_timestamp(),
            not_after.unix_timestamp(),
        )
        .map_err(|error| ApplePkiError::new(format!("create Apple CA certificate: {error}")))?;
        let key_storage_key = self.store_key(tenant, &issuer_id, &key).await?;
        self.depot
            .apple_ca_add(NewAppleCa {
                tenant_id: tenant.clone(),
                issuer_id,
                generation,
                cert_pem: cert.to_pem(),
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

    /// Issue a device identity certificate from a SCEP CSR.
    pub async fn issue_certificate(
        &self,
        tenant: &TenantId,
        csr_der: &[u8],
    ) -> Result<AppleIssuedCertificateRecord> {
        apple_certs::validate_rsa_csr(csr_der, 2048)
            .map_err(|error| ApplePkiError::new(format!("invalid CSR: {error}")))?;
        let (ca_record, ca_cert, ca_key) = self.current_ca(tenant).await?;
        let now = Timestamp::now();
        let not_after = now.add_days(ISSUED_CERT_LIFETIME_DAYS);
        let cert = apple_certs::Certificate::sign_csr(
            csr_der,
            &ca_cert,
            &ca_key,
            None,
            Some(tenant.as_str()),
            now.add_seconds(-300).unix_timestamp(),
            not_after.unix_timestamp(),
        )
        .map_err(|error| ApplePkiError::new(format!("sign device certificate: {error}")))?;
        let serial = cert.serial();
        let mut chain_pem = cert.to_pem();
        if !chain_pem.ends_with('\n') {
            chain_pem.push('\n');
        }
        chain_pem.push_str(&ca_record.cert_pem);
        self.depot
            .apple_certificate_create(NewAppleIssuedCertificate {
                id: format!("aic_{}", ulid::Ulid::generate()),
                tenant_id: tenant.clone(),
                device_id: None,
                serial,
                issuer_id: ca_record.issuer_id,
                certificate_chain_pem: chain_pem,
                issued_at: now,
                expires_at: not_after,
            })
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
