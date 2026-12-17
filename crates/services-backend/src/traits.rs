//! Side-effecting dependencies of the APNs link service.

use async_trait::async_trait;

pub trait Clock: Send + Sync {
    /// Current Unix timestamp in seconds.
    fn now(&self) -> i64;
}

#[async_trait(?Send)]
pub trait EmailSender: Send + Sync {
    async fn send_code(
        &self,
        to: &str,
        code: &str,
        tenant_name: &str,
        verification_url: &str,
    ) -> Result<(), String>;
}

#[async_trait(?Send)]
pub trait Turnstile: Send + Sync {
    async fn verify(&self, token: &str, remote_ip: Option<&str>) -> Result<bool, String>;
}

pub trait VendorSigner: Send + Sync {
    /// Vendor certificate followed by the Apple intermediate and root.
    fn chain_pem(&self) -> Result<String, String>;
    /// Sign a validated CSR DER with the vendor key (PKCS#1 v1.5, SHA-256).
    fn sign_csr(&self, csr_der: &[u8]) -> Result<Vec<u8>, String>;
}
