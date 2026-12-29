//! Key material and the credentials built from it: the DPoP keys sessions are
//! bound to, the session credentials, setup secrets, the signing used for
//! creation grants, and the fake Apple CA.

use std::sync::OnceLock;

use mttx_domain::Timestamp;
use ruse::test::TestRequest;

use crate::dpop::DpopKey;
use crate::util::{now, test_rng};

/// A CA standing in for Apple's iPhone Device CA. Every [`TestServer`] trusts
/// it.
pub fn fake_apple_device_ca() -> &'static (apple_certs::Certificate, apple_certs::PrivateKey) {
    static CA: OnceLock<(apple_certs::Certificate, apple_certs::PrivateKey)> = OnceLock::new();
    CA.get_or_init(|| {
        let key =
            apple_certs::PrivateKey::generate_rsa_2048(&mut test_rng()).expect("fake Apple CA key");
        let now = now().unix_timestamp();
        let cert = apple_certs::Certificate::self_signed_ca(
            &mut test_rng(),
            &key,
            "Fake Apple iPhone Device CA",
            now - 60,
            now + 86_400,
        )
        .expect("fake Apple CA certificate");
        (cert, key)
    })
}

/// A session secret and the DPoP key it is bound to. Every request needs a
/// proof for its exact method and URL.
#[derive(Clone, Debug)]
pub struct Credential {
    pub secret: String,
    pub key: DpopKey,
}

impl Credential {
    /// Sign `request` as this session for `method` on `url`, with a proof issued at `now`.
    pub fn apply<'a>(
        &self,
        request: TestRequest<'a>,
        method: &str,
        url: &str,
        now: Timestamp,
    ) -> TestRequest<'a> {
        let proof = self.key.proof(method, url, Some(&self.secret), now);
        request
            .header("authorization", format!("DPoP {}", self.secret))
            .header("dpop", &proof)
    }
}
